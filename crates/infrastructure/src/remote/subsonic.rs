use application::ports::music_source_port::{MusicSourcePort, StreamBody};
use domain::entities::source::{
    RemoteAlbum, RemoteArtist, RemoteRef, RemoteTrack, SearchResults, Source, SourceId,
};
use domain::errors::SourceError;
use md5::{Digest, Md5};
use rand::Rng;
use serde::Deserialize;
use std::io::{Read, Write};
use std::time::Duration;

const API_VERSION: &str = "1.16.1";
const CLIENT_NAME: &str = "listeningUnicorns";
const CHUNK: usize = 64 * 1024;

/// `md5(password + salt)` en hexadécimal minuscule.
pub fn token(password: &str, salt: &str) -> String {
    let mut hasher = Md5::new();
    hasher.update(password.as_bytes());
    hasher.update(salt.as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn endpoint(base: &str, method: &str) -> String {
    format!("{}/rest/{method}.view", base.trim_end_matches('/'))
}

pub struct SubsonicClient {
    source: SourceId,
    base_url: String,
    user: String,
    password: String,
    /// Clé de qualité de streaming (`None` : origine, sinon `mp3-<débit>`).
    quality: Option<String>,
    agent: ureq::Agent,
}

// Implémentation manuelle : le mot de passe ne doit jamais être affiché.
impl std::fmt::Debug for SubsonicClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SubsonicClient")
            .field("source", &self.source)
            .field("host", &host_of(&self.base_url))
            .finish_non_exhaustive()
    }
}

/// Cause courte, en français, d'une erreur de transport (jamais l'URL).
pub(crate) fn transport_detail(kind: ureq::ErrorKind) -> &'static str {
    match kind {
        ureq::ErrorKind::Dns => "hôte introuvable",
        ureq::ErrorKind::ConnectionFailed => "connexion refusée",
        ureq::ErrorKind::Io => "délai dépassé",
        ureq::ErrorKind::InvalidUrl | ureq::ErrorKind::UnknownScheme => "adresse invalide",
        _ => "erreur réseau",
    }
}

/// Cause courte, en français, d'une lecture interrompue.
pub(crate) fn read_detail(kind: std::io::ErrorKind) -> &'static str {
    match kind {
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => "délai dépassé",
        _ => "lecture interrompue",
    }
}

/// Copie `reader` dans `out` par blocs de 64 Kio ; `progress` reçoit (octets copiés, total
/// connu) et, s'il renvoie `false`, la copie s'arrête avec `SourceError::Cancelled`.
pub(crate) fn copy_with_progress(
    mut reader: impl Read,
    out: &mut dyn Write,
    total: Option<u64>,
    progress: &mut dyn FnMut(u64, Option<u64>) -> bool,
) -> Result<(), SourceError> {
    let mut buf = vec![0u8; CHUNK];
    let mut done = 0u64;
    loop {
        // Remplit le tampon pour ne rapporter qu'un progrès par 64 Kio.
        let mut filled = 0;
        while filled < CHUNK {
            match reader.read(&mut buf[filled..]) {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(SourceError::Unreachable(read_detail(e.kind()).to_string())),
            }
        }
        if filled > 0 {
            out.write_all(&buf[..filled])
                .map_err(|e| SourceError::Io(e.to_string()))?;
            done += filled as u64;
        }
        let last = filled < CHUNK;
        if !progress(done, total) {
            return Err(SourceError::Cancelled);
        }
        if last {
            return Ok(());
        }
    }
}

pub(crate) fn host_of(base: &str) -> String {
    let rest = base.split_once("://").map_or(base, |(_, r)| r);
    let authority = rest.split('/').next().unwrap_or("");
    // retire d'éventuels identifiants intégrés à l'URL
    authority.rsplit('@').next().unwrap_or("").to_string()
}

impl SubsonicClient {
    pub fn new(source: &Source, password: String) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(Duration::from_secs(30))
            .build();
        Self {
            source: source.id.clone(),
            base_url: source.base_url.clone(),
            user: source.user.clone(),
            password,
            quality: source.format.clone(),
            agent,
        }
    }

    fn request(
        &self,
        method: &str,
        params: &[(&str, &str)],
    ) -> Result<ureq::Response, SourceError> {
        self.request_with(method, params, &[])
    }

    fn request_with(
        &self,
        method: &str,
        params: &[(&str, &str)],
        headers: &[(&str, &str)],
    ) -> Result<ureq::Response, SourceError> {
        let salt = format!(
            "{:012x}",
            rand::thread_rng().gen::<u64>() & 0xffff_ffff_ffff
        );
        let mut req = self
            .agent
            .get(&endpoint(&self.base_url, method))
            .query("u", &self.user)
            .query("t", &token(&self.password, &salt))
            .query("s", &salt)
            .query("v", API_VERSION)
            .query("c", CLIENT_NAME)
            .query("f", "json");
        for (k, v) in params {
            req = req.query(k, v);
        }
        for (k, v) in headers {
            req = req.set(k, v);
        }
        req.call().map_err(|e| match e {
            ureq::Error::Status(401 | 403, _) => SourceError::Auth,
            ureq::Error::Status(404, _) => SourceError::NotFound,
            ureq::Error::Status(code, _) => SourceError::Server(format!("HTTP {code}")),
            // Pas de Display de l'erreur : il contient l'URL complète (jeton, sel).
            ureq::Error::Transport(t) => SourceError::Unreachable(format!(
                "{} ({})",
                host_of(&self.base_url),
                transport_detail(t.kind())
            )),
        })
    }

    fn call_text(&self, method: &str, params: &[(&str, &str)]) -> Result<String, SourceError> {
        self.request(method, params)?
            .into_string()
            .map_err(|_| SourceError::Server("réponse illisible".into()))
    }
}

// ---- Analyse des réponses ----

#[derive(Deserialize)]
struct Envelope {
    #[serde(rename = "subsonic-response")]
    response: Body,
}

#[derive(Deserialize)]
struct Body {
    status: String,
    error: Option<ApiError>,
    artists: Option<ArtistsBody>,
    artist: Option<ArtistBody>,
    album: Option<AlbumBody>,
    #[serde(rename = "searchResult3")]
    search: Option<SearchBody>,
    #[serde(rename = "albumList2")]
    album_list: Option<AlbumListBody>,
}

#[derive(Deserialize, Default)]
struct AlbumListBody {
    #[serde(default)]
    album: Vec<AlbumItem>,
}

#[derive(Deserialize)]
struct ApiError {
    code: u32,
    #[serde(default)]
    message: String,
}

#[derive(Deserialize, Default)]
struct ArtistsBody {
    #[serde(default)]
    index: Vec<IndexBody>,
}

#[derive(Deserialize)]
struct IndexBody {
    #[serde(default)]
    artist: Vec<ArtistItem>,
}

#[derive(Deserialize)]
struct ArtistItem {
    id: String,
    name: String,
    #[serde(default, rename = "albumCount")]
    album_count: u32,
}

#[derive(Deserialize)]
struct ArtistBody {
    #[serde(default)]
    album: Vec<AlbumItem>,
}

#[derive(Deserialize)]
struct AlbumItem {
    id: String,
    #[serde(alias = "title")]
    name: String,
    #[serde(default)]
    artist: String,
    year: Option<u32>,
    #[serde(rename = "coverArt")]
    cover_art: Option<String>,
    #[serde(default, rename = "songCount")]
    song_count: u32,
}

#[derive(Deserialize)]
struct AlbumBody {
    #[serde(default)]
    song: Vec<SongItem>,
}

#[derive(Deserialize)]
struct SongItem {
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    artist: String,
    #[serde(default)]
    album: String,
    #[serde(rename = "albumId")]
    album_id: Option<String>,
    track: Option<u32>,
    duration: Option<u64>,
    size: Option<u64>,
    #[serde(default)]
    suffix: String,
    #[serde(rename = "coverArt")]
    cover_art: Option<String>,
}

#[derive(Deserialize, Default)]
struct SearchBody {
    #[serde(default)]
    artist: Vec<ArtistItem>,
    #[serde(default)]
    album: Vec<AlbumItem>,
    #[serde(default)]
    song: Vec<SongItem>,
}

fn parse_body(json: &str) -> Result<Body, SourceError> {
    let env: Envelope =
        serde_json::from_str(json).map_err(|_| SourceError::Server("réponse invalide".into()))?;
    let body = env.response;
    if body.status != "ok" {
        return Err(match body.error {
            Some(ApiError {
                code: 40 | 41 | 44 | 50,
                ..
            }) => SourceError::Auth,
            Some(ApiError { code: 70, .. }) => SourceError::NotFound,
            Some(ApiError { message, .. }) => SourceError::Server(message),
            None => SourceError::Server("échec sans détail".into()),
        });
    }
    Ok(body)
}

fn to_artist(source: &SourceId, a: ArtistItem) -> RemoteArtist {
    RemoteArtist {
        r#ref: RemoteRef {
            source: source.clone(),
            item: a.id,
        },
        name: a.name,
        album_count: a.album_count,
    }
}

fn to_album(source: &SourceId, a: AlbumItem) -> RemoteAlbum {
    RemoteAlbum {
        r#ref: RemoteRef {
            source: source.clone(),
            item: a.id,
        },
        title: a.name,
        artist: a.artist,
        year: a.year,
        cover: a.cover_art,
        track_count: a.song_count,
    }
}

fn to_track(source: &SourceId, s: SongItem) -> RemoteTrack {
    RemoteTrack {
        r#ref: RemoteRef {
            source: source.clone(),
            item: s.id,
        },
        title: s.title,
        artist: s.artist,
        album: s.album,
        album_id: s.album_id,
        track_number: s.track,
        duration: s.duration.map(Duration::from_secs),
        size: s.size,
        suffix: s.suffix,
        cover: s.cover_art,
    }
}

pub(crate) fn parse_ping(json: &str) -> Result<(), SourceError> {
    parse_body(json).map(|_| ())
}

pub(crate) fn parse_artists(
    json: &str,
    source: &SourceId,
) -> Result<Vec<RemoteArtist>, SourceError> {
    let body = parse_body(json)?;
    Ok(body
        .artists
        .unwrap_or_default()
        .index
        .into_iter()
        .flat_map(|i| i.artist)
        .map(|a| to_artist(source, a))
        .collect())
}

pub(crate) fn parse_artist_albums(
    json: &str,
    source: &SourceId,
) -> Result<Vec<RemoteAlbum>, SourceError> {
    let body = parse_body(json)?;
    Ok(body
        .artist
        .map(|a| a.album)
        .unwrap_or_default()
        .into_iter()
        .map(|a| to_album(source, a))
        .collect())
}

pub(crate) fn parse_album_tracks(
    json: &str,
    source: &SourceId,
) -> Result<Vec<RemoteTrack>, SourceError> {
    let body = parse_body(json)?;
    Ok(body
        .album
        .map(|a| a.song)
        .unwrap_or_default()
        .into_iter()
        .map(|s| to_track(source, s))
        .collect())
}

pub(crate) fn parse_search(json: &str, source: &SourceId) -> Result<SearchResults, SourceError> {
    let s = parse_body(json)?.search.unwrap_or_default();
    Ok(SearchResults {
        artists: s.artist.into_iter().map(|a| to_artist(source, a)).collect(),
        albums: s.album.into_iter().map(|a| to_album(source, a)).collect(),
        tracks: s.song.into_iter().map(|t| to_track(source, t)).collect(),
    })
}

/// Titres d'une page de `search3` (sans artistes ni albums).
fn parse_song_page(json: &str, source: &SourceId) -> Result<Vec<RemoteTrack>, SourceError> {
    Ok(parse_search(json, source)?.tracks)
}

fn parse_album_page(json: &str, source: &SourceId) -> Result<Vec<RemoteAlbum>, SourceError> {
    Ok(parse_body(json)?
        .album_list
        .unwrap_or_default()
        .album
        .into_iter()
        .map(|a| to_album(source, a))
        .collect())
}

/// Extension de fichier d'après le `Content-Type` d'un flux.
fn ext_for(content_type: &str) -> &'static str {
    match content_type {
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/ogg" => "ogg",
        "audio/mp4" => "m4a",
        _ => "mp3",
    }
}

/// Débit (kbit/s) d'une clé de qualité `mp3-<débit>` ; `None` pour l'origine.
fn bitrate_of(quality: Option<&str>) -> Option<&'static str> {
    match quality {
        Some("mp3-320") => Some("320"),
        Some("mp3-192") => Some("192"),
        Some("mp3-128") => Some("128"),
        _ => None,
    }
}

/// Taille du fichier entier d'après `Content-Range: bytes a-b/total`.
fn total_from_range(value: &str) -> Option<u64> {
    value.rsplit_once('/')?.1.trim().parse().ok()
}

const PAGE: usize = 500;

/// Exposé aux tests d'intégration uniquement.
#[doc(hidden)]
pub mod testing {
    use domain::entities::source::{
        RemoteAlbum, RemoteArtist, RemoteTrack, SearchResults, SourceId,
    };
    use domain::errors::SourceError;

    pub fn endpoint(base: &str, method: &str) -> String {
        super::endpoint(base, method)
    }

    pub fn transport_detail(kind: ureq::ErrorKind) -> &'static str {
        super::transport_detail(kind)
    }

    pub fn parse_ping(json: &str) -> Result<(), SourceError> {
        super::parse_ping(json)
    }

    pub fn parse_artists(json: &str, source: &SourceId) -> Result<Vec<RemoteArtist>, SourceError> {
        super::parse_artists(json, source)
    }

    pub fn parse_artist_albums(
        json: &str,
        source: &SourceId,
    ) -> Result<Vec<RemoteAlbum>, SourceError> {
        super::parse_artist_albums(json, source)
    }

    pub fn parse_album_tracks(
        json: &str,
        source: &SourceId,
    ) -> Result<Vec<RemoteTrack>, SourceError> {
        super::parse_album_tracks(json, source)
    }

    pub fn parse_search(json: &str, source: &SourceId) -> Result<SearchResults, SourceError> {
        super::parse_search(json, source)
    }
}

/// Un serveur peut répondre 200 avec une erreur JSON/XML au lieu du média.
fn is_api_error_content(resp: &ureq::Response) -> bool {
    let ct = resp.content_type();
    ct.contains("json") || ct.contains("xml")
}

fn error_from_body(resp: ureq::Response) -> SourceError {
    match resp.into_string() {
        Ok(text) => match parse_ping(&text) {
            Err(e) => e,
            Ok(()) => SourceError::Server("réponse inattendue".into()),
        },
        Err(_) => SourceError::Server("réponse illisible".into()),
    }
}

impl SubsonicClient {
    /// Repli quand `search3` ne rend rien : parcourt chaque album annoncé par le serveur.
    fn catalog_by_albums(
        &self,
        progress: &mut dyn FnMut(usize),
    ) -> Result<Vec<RemoteTrack>, SourceError> {
        let size = PAGE.to_string();
        let mut albums: Vec<RemoteAlbum> = Vec::new();
        loop {
            let offset = albums.len().to_string();
            let text = self.call_text(
                "getAlbumList2",
                &[
                    ("type", "alphabeticalByName"),
                    ("size", &size),
                    ("offset", &offset),
                ],
            )?;
            let page = parse_album_page(&text, &self.source)?;
            let short = page.len() < PAGE;
            albums.extend(page);
            if short {
                break;
            }
        }
        let mut all = Vec::new();
        for album in &albums {
            all.extend(self.album_tracks(&album.r#ref)?);
            progress(all.len());
        }
        Ok(all)
    }
}

impl MusicSourcePort for SubsonicClient {
    fn ping(&self) -> Result<(), SourceError> {
        parse_ping(&self.call_text("ping", &[])?)
    }

    fn artists(&self) -> Result<Vec<RemoteArtist>, SourceError> {
        parse_artists(&self.call_text("getArtists", &[])?, &self.source)
    }

    fn artist_albums(&self, artist: &RemoteRef) -> Result<Vec<RemoteAlbum>, SourceError> {
        parse_artist_albums(
            &self.call_text("getArtist", &[("id", &artist.item)])?,
            &self.source,
        )
    }

    fn album_tracks(&self, album: &RemoteRef) -> Result<Vec<RemoteTrack>, SourceError> {
        parse_album_tracks(
            &self.call_text("getAlbum", &[("id", &album.item)])?,
            &self.source,
        )
    }

    fn search(&self, q: &str) -> Result<SearchResults, SourceError> {
        let text = self.call_text(
            "search3",
            &[
                ("query", q),
                ("artistCount", "20"),
                ("albumCount", "20"),
                ("songCount", "50"),
            ],
        )?;
        parse_search(&text, &self.source)
    }

    fn catalog(&self, progress: &mut dyn FnMut(usize)) -> Result<Vec<RemoteTrack>, SourceError> {
        let page = PAGE.to_string();
        let mut all: Vec<RemoteTrack> = Vec::new();
        loop {
            let offset = all.len().to_string();
            let text = self.call_text(
                "search3",
                &[
                    ("query", ""),
                    ("artistCount", "0"),
                    ("albumCount", "0"),
                    ("songCount", &page),
                    ("songOffset", &offset),
                ],
            )?;
            let songs = parse_song_page(&text, &self.source)?;
            let short = songs.len() < PAGE;
            all.extend(songs);
            progress(all.len());
            if short {
                break;
            }
        }
        if all.is_empty() {
            all = self.catalog_by_albums(progress)?;
        }
        Ok(all)
    }

    fn open_stream(&self, track: &RemoteRef, from: u64) -> Result<StreamBody, SourceError> {
        let mut params = vec![("id", track.item.as_str())];
        match bitrate_of(self.quality.as_deref()) {
            Some(rate) => {
                params.push(("format", "mp3"));
                params.push(("maxBitRate", rate));
            }
            None => params.push(("format", "raw")),
        }
        let range = format!("bytes={from}-");
        let headers: &[(&str, &str)] = if from > 0 { &[("Range", &range)] } else { &[] };
        let resp = self.request_with("stream", &params, headers)?;
        if is_api_error_content(&resp) {
            return Err(error_from_body(resp));
        }
        if from > 0 && resp.status() != 206 {
            return Err(SourceError::Server("reprise refusée".into()));
        }
        let length = resp
            .header("Content-Length")
            .and_then(|v| v.trim().parse::<u64>().ok());
        let total = resp
            .header("Content-Range")
            .and_then(total_from_range)
            .or(length.map(|l| l + from));
        let ext = ext_for(resp.content_type()).to_string();
        Ok(StreamBody {
            reader: Box::new(resp.into_reader()),
            total,
            ext,
        })
    }

    fn cover(&self, cover: &str, size: u32) -> Result<Vec<u8>, SourceError> {
        let resp = self.request("getCoverArt", &[("id", cover), ("size", &size.to_string())])?;
        if is_api_error_content(&resp) {
            return Err(error_from_body(resp));
        }
        let mut bytes = Vec::new();
        resp.into_reader()
            .take(32 * 1024 * 1024)
            .read_to_end(&mut bytes)
            .map_err(|e| SourceError::Unreachable(read_detail(e.kind()).to_string()))?;
        Ok(bytes)
    }

    fn download(
        &self,
        track: &RemoteRef,
        out: &mut dyn Write,
        progress: &mut dyn FnMut(u64, Option<u64>) -> bool,
    ) -> Result<(), SourceError> {
        let resp = self.request("download", &[("id", &track.item)])?;
        if is_api_error_content(&resp) {
            return Err(error_from_body(resp));
        }
        let total = resp
            .header("Content-Length")
            .and_then(|v| v.trim().parse::<u64>().ok());
        copy_with_progress(resp.into_reader(), out, total, progress)
    }
}
