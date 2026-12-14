//! Source Jamendo : API v3.0 publique. L'identifiant client est le seul secret ; il ne sort
//! jamais dans une erreur, un journal ou un `Debug` (les URLs qui le portent restent ici).

use super::subsonic::{copy_with_progress, host_of, read_detail, transport_detail};
use application::ports::music_source_port::{MusicSourcePort, StreamBody};
use domain::entities::source::{
    RemoteAlbum, RemoteArtist, RemoteRef, RemoteTrack, SearchResults, Source, SourceId,
};
use domain::errors::SourceError;
use serde::Deserialize;
use std::io::{Read, Write};
use std::time::Duration;

const API: &str = "https://api.jamendo.com/v3.0";
const USERCONTENT: &str = "https://usercontent.jamendo.com";
const DEFAULT_FORMAT: &str = "mp32";
const REFUSED: &str = "Identifiant client Jamendo refusé";

/// (clé Jamendo, libellé, extension), `mp32` d'abord (défaut).
pub const FORMATS: [(&str, &str, &str); 3] = [
    ("mp32", "MP3", "mp3"),
    ("ogg", "Ogg Vorbis", "ogg"),
    ("flac", "FLAC", "flac"),
];

/// Extension d'un format de téléchargement ; `mp3` si la clé est inconnue.
pub fn format_ext(key: &str) -> &'static str {
    FORMATS
        .iter()
        .find(|(k, _, _)| *k == key)
        .map_or("mp3", |(_, _, ext)| ext)
}

pub struct JamendoClient {
    source: SourceId,
    client_id: String,
    api: String,
    usercontent: String,
    format: String,
    agent: ureq::Agent,
}

// Implémentation manuelle : l'identifiant client ne doit jamais être affiché.
impl std::fmt::Debug for JamendoClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JamendoClient")
            .field("source", &self.source)
            .finish_non_exhaustive()
    }
}

impl JamendoClient {
    pub fn new(source: &Source, client_id: String) -> Self {
        Self::with_bases(source, client_id, API, USERCONTENT)
    }

    /// Hôtes de l'API et des pochettes à choisir (les tests visent un faux serveur).
    pub fn with_bases(source: &Source, client_id: String, api: &str, storage: &str) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(Duration::from_secs(30))
            .user_agent("listeningUnicorns")
            .build();
        Self {
            source: source.id.clone(),
            client_id,
            api: api.trim_end_matches('/').to_string(),
            usercontent: storage.trim_end_matches('/').to_string(),
            format: source
                .format
                .clone()
                .unwrap_or_else(|| DEFAULT_FORMAT.to_string()),
            agent,
        }
    }

    /// Envoie la requête ; l'erreur n'affiche jamais l'URL (elle porte l'identifiant).
    fn send(&self, req: ureq::Request) -> Result<ureq::Response, SourceError> {
        let host = host_of(req.url());
        req.call().map_err(|e| match e {
            ureq::Error::Status(404, _) => SourceError::NotFound,
            ureq::Error::Status(code, _) => SourceError::Server(format!("HTTP {code}")),
            ureq::Error::Transport(t) => {
                SourceError::Unreachable(format!("{host} ({})", transport_detail(t.kind())))
            }
        })
    }

    fn api_call<T: for<'de> Deserialize<'de>>(
        &self,
        endpoint: &str,
        params: &[(&str, &str)],
    ) -> Result<Vec<T>, SourceError> {
        let mut req = self
            .agent
            .get(&format!("{}/{endpoint}/", self.api))
            .query("client_id", &self.client_id)
            .query("format", "json");
        for (k, v) in params {
            req = req.query(k, v);
        }
        let text = self
            .send(req)?
            .into_string()
            .map_err(|_| SourceError::Server("réponse illisible".into()))?;
        parse_results(&text, &self.client_id)
    }

    /// Titre d'après son id, avec les adresses de flux et de téléchargement.
    fn track_by_id(&self, id: &str) -> Result<TrackItem, SourceError> {
        self.api_call::<TrackItem>(
            "tracks",
            &[
                ("id", id),
                ("audioformat", DEFAULT_FORMAT),
                ("audiodlformat", &self.format),
            ],
        )?
        .into_iter()
        .next()
        .ok_or(SourceError::NotFound)
    }

    fn tracks_with(&self, params: &[(&str, &str)]) -> Result<Vec<RemoteTrack>, SourceError> {
        let mut all = vec![
            ("audioformat", DEFAULT_FORMAT),
            ("audiodlformat", self.format.as_str()),
        ];
        all.extend_from_slice(params);
        Ok(self
            .api_call::<TrackItem>("tracks", &all)?
            .into_iter()
            .map(|t| to_track(&self.source, &self.format, t))
            .collect())
    }

    fn albums_with(&self, params: &[(&str, &str)]) -> Result<Vec<RemoteAlbum>, SourceError> {
        Ok(self
            .api_call::<AlbumItem>("albums", params)?
            .into_iter()
            .map(|a| to_album(&self.source, a))
            .collect())
    }
}

// ---- Analyse des réponses ----

/// Nombre ou chaîne : Jamendo rend les identifiants en chaîne et les nombres en nombre,
/// mais pas toujours de façon constante.
#[derive(Deserialize, Clone)]
#[serde(untagged)]
enum Flex {
    N(u64),
    S(String),
}

impl Flex {
    fn text(&self) -> String {
        match self {
            Flex::N(n) => n.to_string(),
            Flex::S(s) => s.clone(),
        }
    }

    fn number(&self) -> Option<u64> {
        match self {
            Flex::N(n) => Some(*n),
            Flex::S(s) => s.trim().parse().ok(),
        }
    }
}

/// Chaîne qui tolère `null` (traité comme vide).
fn null_string<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(d)?.unwrap_or_default())
}

#[derive(Deserialize)]
struct Headers {
    status: String,
    code: Option<Flex>,
    #[serde(default, deserialize_with = "null_string")]
    error_message: String,
}

#[derive(Deserialize)]
struct Envelope<T> {
    headers: Headers,
    #[serde(default = "Vec::new")]
    results: Vec<T>,
}

fn parse_results<T: for<'de> Deserialize<'de>>(
    json: &str,
    client_id: &str,
) -> Result<Vec<T>, SourceError> {
    let env: Envelope<T> =
        serde_json::from_str(json).map_err(|_| SourceError::Server("réponse invalide".into()))?;
    if env.headers.status == "failed" {
        return Err(if env.headers.code.and_then(|c| c.number()) == Some(5) {
            SourceError::Plain(REFUSED.into())
        } else {
            SourceError::Server(redact(&env.headers.error_message, client_id))
        });
    }
    Ok(env.results)
}

/// Ôte l'identifiant client d'un message du serveur.
fn redact(message: &str, client_id: &str) -> String {
    if client_id.is_empty() {
        message.to_string()
    } else {
        message.replace(client_id, "…")
    }
}

#[derive(Deserialize)]
struct ArtistItem {
    id: Flex,
    #[serde(default, deserialize_with = "null_string")]
    name: String,
}

#[derive(Deserialize)]
struct AlbumItem {
    id: Flex,
    #[serde(default, deserialize_with = "null_string")]
    name: String,
    #[serde(default, deserialize_with = "null_string")]
    artist_name: String,
    #[serde(default, deserialize_with = "null_string")]
    releasedate: String,
}

#[derive(Deserialize)]
struct TrackItem {
    id: Flex,
    #[serde(default, deserialize_with = "null_string")]
    name: String,
    #[serde(default, deserialize_with = "null_string")]
    artist_name: String,
    #[serde(default, deserialize_with = "null_string")]
    album_name: String,
    album_id: Option<Flex>,
    position: Option<Flex>,
    duration: Option<Flex>,
    #[serde(default, deserialize_with = "null_string")]
    audio: String,
    #[serde(default, deserialize_with = "null_string")]
    audiodownload: String,
    #[serde(default)]
    audiodownload_allowed: bool,
}

fn to_artist(source: &SourceId, a: ArtistItem) -> RemoteArtist {
    RemoteArtist {
        r#ref: RemoteRef {
            source: source.clone(),
            item: a.id.text(),
        },
        name: a.name,
        album_count: 0,
    }
}

fn to_album(source: &SourceId, a: AlbumItem) -> RemoteAlbum {
    let id = a.id.text();
    RemoteAlbum {
        r#ref: RemoteRef {
            source: source.clone(),
            item: id.clone(),
        },
        title: a.name,
        artist: a.artist_name,
        year: a
            .releasedate
            .get(..4)
            .and_then(|y| y.parse().ok())
            .filter(|y| *y > 0),
        cover: Some(id),
        track_count: 0,
    }
}

fn to_track(source: &SourceId, format: &str, t: TrackItem) -> RemoteTrack {
    let album_id = t.album_id.map(|a| a.text()).filter(|a| !a.is_empty());
    RemoteTrack {
        r#ref: RemoteRef {
            source: source.clone(),
            item: t.id.text(),
        },
        title: t.name,
        artist: t.artist_name,
        album: t.album_name,
        track_number: t.position.and_then(|p| p.number()).map(|p| p as u32),
        duration: t.duration.and_then(|d| d.number()).map(Duration::from_secs),
        size: None,
        suffix: format_ext(format).into(),
        cover: album_id.clone(),
        album_id,
    }
}

/// Taille du fichier entier d'après `Content-Range: bytes a-b/total`.
fn total_from_range(value: &str) -> Option<u64> {
    value.rsplit_once('/')?.1.trim().parse().ok()
}

impl MusicSourcePort for JamendoClient {
    fn ping(&self) -> Result<(), SourceError> {
        self.api_call::<AlbumItem>("albums", &[("limit", "1")])
            .map(|_| ())
    }

    /// Le catalogue entier est trop grand pour être listé.
    fn artists(&self) -> Result<Vec<RemoteArtist>, SourceError> {
        Ok(Vec::new())
    }

    fn featured(&self) -> Result<Vec<RemoteAlbum>, SourceError> {
        self.albums_with(&[("order", "popularity_week"), ("limit", "50")])
    }

    fn artist_albums(&self, artist: &RemoteRef) -> Result<Vec<RemoteAlbum>, SourceError> {
        self.albums_with(&[("artist_id", &artist.item), ("limit", "200")])
    }

    fn album_tracks(&self, album: &RemoteRef) -> Result<Vec<RemoteTrack>, SourceError> {
        self.tracks_with(&[
            ("album_id", &album.item),
            ("limit", "200"),
            ("order", "position"),
        ])
    }

    fn search(&self, q: &str) -> Result<SearchResults, SourceError> {
        let artists =
            self.api_call::<ArtistItem>("artists", &[("namesearch", q), ("limit", "20")])?;
        let albums = self.albums_with(&[("namesearch", q), ("limit", "30")])?;
        let tracks = self.tracks_with(&[("search", q), ("limit", "30")])?;
        Ok(SearchResults {
            artists: artists
                .into_iter()
                .map(|a| to_artist(&self.source, a))
                .collect(),
            albums,
            tracks,
        })
    }

    fn open_stream(&self, track: &RemoteRef, from: u64) -> Result<StreamBody, SourceError> {
        let item = self.track_by_id(&track.item)?;
        if item.audio.is_empty() {
            return Err(SourceError::NotFound);
        }
        let mut req = self.agent.get(&item.audio);
        if from > 0 {
            req = req.set("Range", &format!("bytes={from}-"));
        }
        let resp = self.send(req)?;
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
        Ok(StreamBody {
            reader: Box::new(resp.into_reader()),
            total,
            ext: "mp3".into(),
        })
    }

    fn cover(&self, cover: &str, size: u32) -> Result<Vec<u8>, SourceError> {
        let req = self
            .agent
            .get(&format!("{}/", self.usercontent))
            .query("type", "album")
            .query("id", cover)
            .query("width", &size.to_string());
        let mut bytes = Vec::new();
        self.send(req)?
            .into_reader()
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
        let item = self.track_by_id(&track.item)?;
        if !item.audiodownload_allowed || item.audiodownload.is_empty() {
            return Err(SourceError::NotFound);
        }
        let resp = self.send(self.agent.get(&item.audiodownload))?;
        let total = resp
            .header("Content-Length")
            .and_then(|v| v.trim().parse::<u64>().ok());
        copy_with_progress(resp.into_reader(), out, total, progress)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::fake_http::{Fake, Reply};
    use domain::entities::source::{SourceId, SourceKind};

    const ID: &str = "SECRET123";

    fn source(format: Option<&str>) -> Source {
        Source {
            id: SourceId::new(),
            kind: SourceKind::Jamendo,
            name: "Jamendo".into(),
            base_url: String::new(),
            user: String::new(),
            format: format.map(String::from),
        }
    }

    fn client(fake: &Fake, format: Option<&str>) -> JamendoClient {
        JamendoClient::with_bases(&source(format), ID.into(), &fake.base, &fake.base)
    }

    fn ok(results: &str) -> Reply {
        Reply::json(format!(
            r#"{{"headers":{{"status":"success","code":0,"error_message":"","results_count":1}},"results":{results}}}"#
        ))
    }

    fn rref(c: &JamendoClient, item: &str) -> RemoteRef {
        RemoteRef {
            source: c.source.clone(),
            item: item.into(),
        }
    }

    #[test]
    fn featured_lists_popular_albums() {
        let fake = Fake::start();
        fake.route("GET", "/albums/", |_| {
            ok(r#"[
              {"id":"1","name":"Un","artist_name":"Aria","releasedate":"2019-05-01","image":"x"},
              {"id":"2","name":"Deux","artist_name":"Bo","releasedate":"2020-01-02","image":"y"}]"#)
        });
        let albums = client(&fake, None).featured().unwrap();
        assert!(fake.requests()[0].query.contains("order=popularity_week"));
        assert!(fake.requests()[0].query.contains("limit=50"));
        assert_eq!(albums.len(), 2);
        assert_eq!(albums[0].title, "Un");
        assert_eq!(albums[0].artist, "Aria");
        assert_eq!(albums[0].year, Some(2019));
        assert_eq!(albums[0].cover.as_deref(), Some("1"));
        assert_eq!(albums[0].r#ref.item, "1");
        assert_eq!(albums[1].year, Some(2020));
    }

    #[test]
    fn album_tracks_maps_fields() {
        let fake = Fake::start();
        fake.route("GET", "/tracks/", |_| {
            ok(
                r#"[{"id":"77","name":"Titre","duration":215,"artist_name":"Aria",
              "album_name":"Un","album_id":"1","position":3,
              "audio":"http://x/a","audiodownload":"http://x/d","audiodownload_allowed":true}]"#,
            )
        });
        let c = client(&fake, None);
        let tracks = c.album_tracks(&rref(&c, "1")).unwrap();
        let q = &fake.requests()[0].query;
        for p in [
            "album_id=1",
            "limit=200",
            "order=position",
            "audioformat=mp32",
            "audiodlformat=mp32",
        ] {
            assert!(q.contains(p), "{p} absent de {q}");
        }
        let t = &tracks[0];
        assert_eq!(t.r#ref.item, "77");
        assert_eq!(t.title, "Titre");
        assert_eq!(t.artist, "Aria");
        assert_eq!(t.album, "Un");
        assert_eq!(t.album_id.as_deref(), Some("1"));
        assert_eq!(t.track_number, Some(3));
        assert_eq!(t.duration, Some(Duration::from_secs(215)));
        assert_eq!(t.suffix, "mp3");
        assert_eq!(t.cover.as_deref(), Some("1"));
    }

    #[test]
    fn flac_format_gives_flac_suffix() {
        let fake = Fake::start();
        fake.route("GET", "/tracks/", |_| {
            ok(r#"[{"id":"77","name":"T","album_id":"1","audiodownload_allowed":true}]"#)
        });
        let c = client(&fake, Some("flac"));
        let t = &c.album_tracks(&rref(&c, "1")).unwrap()[0];
        assert_eq!(t.suffix, "flac");
    }

    #[test]
    fn failed_status_message_never_holds_client_id() {
        let fake = Fake::start();
        fake.route("GET", "/albums/", |_| {
            Reply::json(format!(
                r#"{{"headers":{{"status":"failed","code":7,"error_message":"bad {ID} here"}},"results":[]}}"#
            ))
        });
        let err = client(&fake, None).ping().unwrap_err();
        assert!(!err.to_string().contains(ID), "{err}");
        assert!(!format!("{err:?}").contains(ID));
    }

    #[test]
    fn null_strings_are_tolerated() {
        let fake = Fake::start();
        fake.route("GET", "/tracks/", |_| {
            ok(r#"[{"id":"7","name":"T","audio":null,"album_name":null,"album_id":"1"}]"#)
        });
        let c = client(&fake, None);
        let t = &c.album_tracks(&rref(&c, "1")).unwrap()[0];
        assert_eq!(t.album, "");
        assert_eq!(t.title, "T");
        let a = to_album(
            &c.source,
            AlbumItem {
                id: Flex::N(1),
                name: String::new(),
                artist_name: String::new(),
                releasedate: "0000-00-00".into(),
            },
        );
        assert_eq!(a.year, None);
    }

    #[test]
    fn search_queries_three_endpoints() {
        let fake = Fake::start();
        fake.route("GET", "/artists/", |_| ok(r#"[{"id":"9","name":"Aria"}]"#));
        fake.route("GET", "/albums/", |_| {
            ok(r#"[{"id":"1","name":"Un","artist_name":"Aria","releasedate":"","image":""}]"#)
        });
        fake.route("GET", "/tracks/", |_| {
            ok(r#"[{"id":"7","name":"T","duration":1,"artist_name":"Aria","album_name":"Un",
              "album_id":"1","position":1,"audio":"a","audiodownload":"d","audiodownload_allowed":true}]"#)
        });
        let r = client(&fake, None).search("aria").unwrap();
        assert_eq!((r.artists.len(), r.albums.len(), r.tracks.len()), (1, 1, 1));
        let reqs = fake.requests();
        let paths: Vec<_> = reqs.iter().map(|r| r.path.as_str()).collect();
        for p in ["/artists/", "/albums/", "/tracks/"] {
            assert!(paths.contains(&p), "{p} non appelé");
        }
        assert!(reqs.iter().any(|r| r.query.contains("namesearch=aria")));
        assert!(reqs.iter().any(|r| r.query.contains("search=aria")));
    }

    #[test]
    fn failed_status_hides_client_id() {
        let fake = Fake::start();
        fake.route("GET", "/albums/", |_| {
            Reply::json(
                r#"{"headers":{"status":"failed","code":5,"error_message":"Your credential is not authorized."},"results":[]}"#,
            )
        });
        let err = client(&fake, None).ping().unwrap_err();
        let text = err.to_string();
        assert!(text.contains("Identifiant client Jamendo refusé"), "{text}");
        assert!(!text.contains(ID));
        assert!(!format!("{err:?}").contains(ID));
    }

    #[test]
    fn other_failed_status_is_server_error_without_id() {
        let fake = Fake::start();
        fake.route("GET", "/albums/", |_| {
            Reply::json(
                r#"{"headers":{"status":"failed","code":7,"error_message":"Oups"},"results":[]}"#,
            )
        });
        let err = client(&fake, None).ping().unwrap_err();
        assert_eq!(err, SourceError::Server("Oups".into()));
    }

    #[test]
    fn unreachable_error_hides_client_id() {
        let c = JamendoClient::with_bases(
            &source(None),
            ID.into(),
            "http://127.0.0.1:1",
            "http://127.0.0.1:1",
        );
        let err = c.ping().unwrap_err();
        assert!(!format!("{err:?}").contains(ID));
    }

    #[test]
    fn debug_hides_client_id() {
        let fake = Fake::start();
        assert!(!format!("{:?}", client(&fake, None)).contains(ID));
    }

    #[test]
    fn artists_is_empty() {
        let fake = Fake::start();
        assert!(client(&fake, None).artists().unwrap().is_empty());
        assert_eq!(fake.hits(), 0);
    }

    fn track_fake(fake: &Fake, allowed: bool) {
        let base = fake.base.clone();
        fake.route("GET", "/tracks/", move |_| {
            ok(&format!(
                r#"[{{"id":"77","name":"T","duration":1,"artist_name":"A","album_name":"B",
                "album_id":"1","position":1,"audio":"{base}/audio","audiodownload":"{base}/dl",
                "audiodownload_allowed":{allowed}}}]"#
            ))
        });
    }

    #[test]
    fn open_stream_sends_range() {
        let fake = Fake::start();
        track_fake(&fake, true);
        fake.route("GET", "/audio", |_| {
            Reply::bytes("audio/mpeg", b"xyz".to_vec())
                .header("Content-Range", "bytes 100-102/103")
                .with_status(206)
        });
        let c = client(&fake, None);
        let mut s = c.open_stream(&rref(&c, "77"), 100).unwrap();
        let mut body = Vec::new();
        s.reader.read_to_end(&mut body).unwrap();
        assert_eq!(body, b"xyz");
        assert_eq!(s.total, Some(103));
        assert_eq!(s.ext, "mp3");
        let reqs = fake.requests();
        let audio = reqs.iter().find(|r| r.path == "/audio").unwrap();
        assert_eq!(audio.range.as_deref(), Some("bytes=100-"));
    }

    #[test]
    fn download_refused_when_not_allowed() {
        let fake = Fake::start();
        track_fake(&fake, false);
        let c = client(&fake, None);
        let mut out = Vec::new();
        let r = c.download(&rref(&c, "77"), &mut out, &mut |_, _| true);
        assert_eq!(r, Err(SourceError::NotFound));
        assert!(out.is_empty());
        assert!(fake.requests().iter().all(|r| r.path != "/dl"));
    }

    #[test]
    fn download_uses_chosen_format() {
        let fake = Fake::start();
        track_fake(&fake, true);
        fake.route("GET", "/dl", |_| {
            Reply::bytes("audio/flac", b"data".to_vec())
        });
        let c = client(&fake, Some("flac"));
        let mut out = Vec::new();
        c.download(&rref(&c, "77"), &mut out, &mut |_, _| true)
            .unwrap();
        assert_eq!(out, b"data");
        let reqs = fake.requests();
        assert!(reqs[0].query.contains("audiodlformat=flac"));
    }

    #[test]
    fn cover_fetches_usercontent() {
        let fake = Fake::start();
        fake.route("GET", "/", |_| Reply::bytes("image/jpeg", b"img".to_vec()));
        let c = client(&fake, None);
        assert_eq!(c.cover("1", 300).unwrap(), b"img");
        let q = &fake.requests()[0].query;
        assert!(q.contains("type=album") && q.contains("id=1") && q.contains("width=300"));
    }
}
