//! Source Bandcamp : collection d'un fan, via les points d'accès non documentés du site.
//! Le cookie `identity` est le seul secret ; il ne sort jamais dans une erreur, un journal
//! ou un `Debug`.

mod parse;

#[cfg(test)]
mod fake;

use application::ports::music_source_port::MusicSourcePort;
use domain::entities::source::{
    RemoteAlbum, RemoteArtist, RemoteRef, RemoteTrack, SearchResults, Source, SourceId,
};
use domain::errors::SourceError;
use parse::{Item, TrackInfo};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub use parse::parse_identity;

const SITE: &str = "https://bandcamp.com";
const ART: &str = "https://f4.bcbits.com";
const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0";
const MAX_REDIRECTS: usize = 5;
const PAGE_SIZE: u32 = 100;
const COLLECTION_TTL: Duration = Duration::from_secs(10 * 60);
/// Garde-fou contre une pagination qui ne finirait jamais.
const MAX_PAGES: usize = 500;

pub const CHALLENGE: &str = "Bandcamp a bloqué la connexion, réessaie plus tard";
pub const AUTH: &str = "Session Bandcamp expirée : reconnecte-toi";

/// (clé Bandcamp, libellé, extension), `flac` d'abord (défaut).
pub const FORMATS: [(&str, &str, &str); 8] = [
    ("flac", "FLAC", "flac"),
    ("mp3-320", "MP3 320", "mp3"),
    ("mp3-v0", "MP3 V0", "mp3"),
    ("aac-hi", "AAC", "m4a"),
    ("vorbis", "Ogg Vorbis", "ogg"),
    ("alac", "ALAC", "m4a"),
    ("wav", "WAV", "wav"),
    ("aiff-lossless", "AIFF", "aiff"),
];

/// Libellé d'un format ; la clé elle-même si elle est inconnue.
pub fn format_label(key: &str) -> &'static str {
    FORMATS
        .iter()
        .find(|(k, _, _)| *k == key)
        .map_or("FLAC", |(_, label, _)| label)
}

fn format_ext(key: &str) -> &'static str {
    FORMATS
        .iter()
        .find(|(k, _, _)| *k == key)
        .map_or("flac", |(_, _, ext)| ext)
}

#[derive(Default)]
struct Collection {
    items: Vec<Item>,
    tracks: HashMap<String, Vec<TrackInfo>>,
}

pub struct BandcampClient {
    source: SourceId,
    identity: String,
    site: String,
    art: String,
    format: String,
    agent: ureq::Agent,
    fan_id: Mutex<Option<u64>>,
    collection: Mutex<Option<(Instant, Collection)>>,
}

// Implémentation manuelle : le cookie ne doit jamais être affiché.
impl std::fmt::Debug for BandcampClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BandcampClient")
            .field("source", &self.source)
            .field("host", &host_of(&self.site))
            .finish_non_exhaustive()
    }
}

fn host_of(base: &str) -> String {
    let rest = base.split_once("://").map_or(base, |(_, r)| r);
    let authority = rest.split('/').next().unwrap_or("");
    authority.rsplit('@').next().unwrap_or("").to_string()
}

/// (schéma, autorité) d'une URL absolue.
fn origin_parts(url: &str) -> Option<(&str, &str)> {
    let (scheme, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    Some((scheme, authority))
}

/// Vrai si `url` a exactement le schéma, l'hôte et le port de `site` (jamais de `@`).
fn same_origin(site: &str, url: &str) -> bool {
    match (origin_parts(site), origin_parts(url)) {
        (Some((s1, a1)), Some((s2, a2))) => {
            !a2.contains('@') && s1.eq_ignore_ascii_case(s2) && a1.eq_ignore_ascii_case(a2)
        }
        _ => false,
    }
}

/// Résout l'en-tête `Location` d'une redirection par rapport à l'URL d'origine.
fn resolve(base: &str, location: &str) -> String {
    if location.contains("://") {
        return location.to_string();
    }
    let Some((scheme, authority)) = origin_parts(base) else {
        return location.to_string();
    };
    if location.starts_with('/') {
        format!("{scheme}://{authority}{location}")
    } else {
        let dir = base.rsplit_once('/').map_or(base, |(d, _)| d);
        format!("{dir}/{location}")
    }
}

/// Cause courte, en français, d'une erreur de transport (jamais l'URL).
fn transport_detail(kind: ureq::ErrorKind) -> &'static str {
    match kind {
        ureq::ErrorKind::Dns => "hôte introuvable",
        ureq::ErrorKind::ConnectionFailed => "connexion refusée",
        ureq::ErrorKind::Io => "délai dépassé",
        ureq::ErrorKind::InvalidUrl | ureq::ErrorKind::UnknownScheme => "adresse invalide",
        _ => "erreur réseau",
    }
}

fn read_detail(kind: std::io::ErrorKind) -> &'static str {
    match kind {
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => "délai dépassé",
        _ => "lecture interrompue",
    }
}

fn plain(msg: &str) -> SourceError {
    SourceError::Plain(msg.to_string())
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl BandcampClient {
    pub fn new(source: &Source, identity: String) -> Self {
        Self::with_bases(source, identity, SITE, ART)
    }

    /// Bases du site et des pochettes explicites (tests).
    pub fn with_bases(source: &Source, identity: String, site: &str, art: &str) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(Duration::from_secs(30))
            .redirects(0)
            .build();
        Self {
            source: source.id.clone(),
            identity,
            site: site.trim_end_matches('/').to_string(),
            art: art.trim_end_matches('/').to_string(),
            format: source.format.clone().unwrap_or_else(|| "flac".into()),
            agent,
            fan_id: Mutex::new(None),
            collection: Mutex::new(None),
        }
    }

    /// Le cookie n'est envoyé qu'à l'origine exacte du site (schéma, hôte, port).
    fn may_send_cookie(&self, url: &str) -> bool {
        same_origin(&self.site, url)
    }

    /// Envoie une requête en suivant les redirections à la main (5 sauts au plus) :
    /// le cookie est rattaché à chaque saut seulement si l'origine est celle du site.
    fn send(
        &self,
        method: &str,
        url: &str,
        body: Option<String>,
    ) -> Result<ureq::Response, SourceError> {
        let (mut method, mut url, mut body) = (method.to_string(), url.to_string(), body);
        let mut hops = 0;
        loop {
            let mut req = self
                .agent
                .request(&method, &url)
                .set("User-Agent", USER_AGENT);
            if self.may_send_cookie(&url) {
                req = req.set("Cookie", &format!("identity={}", self.identity));
            }
            let result = match &body {
                Some(b) => req.set("Content-Type", "application/json").send_string(b),
                None => req.call(),
            };
            let resp = match result {
                Ok(resp) => resp,
                Err(e) => return Err(self.map_error(e)),
            };
            if !matches!(resp.status(), 301 | 302 | 303 | 307 | 308) {
                return Ok(resp);
            }
            hops += 1;
            let next = resp.header("Location").map(|l| resolve(&url, l));
            let Some(next) = next.filter(|_| hops <= MAX_REDIRECTS) else {
                return Err(SourceError::Server("trop de redirections".into()));
            };
            if !matches!(resp.status(), 307 | 308) {
                method = "GET".into();
                body = None;
            }
            url = next;
        }
    }

    fn map_error(&self, e: ureq::Error) -> SourceError {
        match e {
            ureq::Error::Status(code, resp) => {
                let text = resp.into_string().unwrap_or_default();
                if parse::is_challenge(&text) {
                    plain(CHALLENGE)
                } else {
                    match code {
                        401 | 403 => plain(AUTH),
                        404 => SourceError::NotFound,
                        _ => SourceError::Server(format!("HTTP {code}")),
                    }
                }
            }
            // Pas de Display de l'erreur : il contient l'URL complète.
            ureq::Error::Transport(t) => SourceError::Unreachable(format!(
                "{} ({})",
                host_of(&self.site),
                transport_detail(t.kind())
            )),
        }
    }

    fn get_text(&self, url: &str) -> Result<String, SourceError> {
        let resp = self.send("GET", url, None)?;
        let text = resp
            .into_string()
            .map_err(|_| SourceError::Server("réponse illisible".into()))?;
        if parse::is_challenge(&text) {
            return Err(plain(CHALLENGE));
        }
        Ok(text)
    }

    fn fan_id(&self) -> Result<u64, SourceError> {
        if let Some(id) = *self.fan_id.lock().unwrap() {
            return Ok(id);
        }
        let html = self.get_text(&format!("{}/", self.site))?;
        let id = parse::fan_id(&html).ok_or_else(|| plain(AUTH))?;
        *self.fan_id.lock().unwrap() = Some(id);
        Ok(id)
    }

    fn fetch_collection(&self) -> Result<Collection, SourceError> {
        let fan_id = self.fan_id()?;
        let url = format!("{}/api/fancollection/1/collection_items", self.site);
        let mut token = format!("{}:0:a::", now_secs());
        let mut col = Collection::default();
        for _ in 0..MAX_PAGES {
            let body = serde_json::json!({
                "fan_id": fan_id,
                "count": PAGE_SIZE,
                "older_than_token": token,
            })
            .to_string();
            let resp = self.send("POST", &url, Some(body))?;
            let text = resp
                .into_string()
                .map_err(|_| SourceError::Server("réponse illisible".into()))?;
            if parse::is_challenge(&text) {
                return Err(plain(CHALLENGE));
            }
            let page = parse::parse_page(&text)
                .ok_or_else(|| SourceError::Server("réponse invalide".into()))?;
            col.items.extend(page.items);
            col.tracks.extend(page.tracklists);
            match page.last_token {
                Some(next) if page.raw_count > 0 && next != token => token = next,
                _ => break,
            }
        }
        Ok(col)
    }

    /// Exécute `f` sur la collection, chargée si besoin (cache de 10 minutes).
    fn with_collection<T>(&self, f: impl FnOnce(&mut Collection) -> T) -> Result<T, SourceError> {
        {
            let mut guard = self.collection.lock().unwrap();
            if let Some((at, col)) = guard.as_mut() {
                if at.elapsed() < COLLECTION_TTL {
                    return Ok(f(col));
                }
            }
        }
        let mut col = self.fetch_collection()?;
        let out = f(&mut col);
        *self.collection.lock().unwrap() = Some((Instant::now(), col));
        Ok(out)
    }

    fn rref(&self, item: String) -> RemoteRef {
        RemoteRef {
            source: self.source.clone(),
            item,
        }
    }

    fn album_of_item(&self, item: &Item, tracks: Option<&Vec<TrackInfo>>) -> RemoteAlbum {
        RemoteAlbum {
            r#ref: self.rref(item.key.clone()),
            title: item.title.clone(),
            artist: item.band.clone(),
            year: None,
            cover: item.art_id.map(|a| a.to_string()),
            track_count: if item.single {
                1
            } else {
                tracks.map_or(0, |t| t.len() as u32)
            },
        }
    }

    fn track_of(&self, item: &Item, info: &TrackInfo, single: bool) -> RemoteTrack {
        RemoteTrack {
            r#ref: self.rref(if single {
                item.key.clone()
            } else {
                format!("{}#{}", item.key, info.number)
            }),
            title: info.title.clone(),
            artist: item.band.clone(),
            album: item.title.clone(),
            track_number: Some(info.number),
            duration: info.duration.map(Duration::from_secs_f64),
            size: None,
            suffix: format_ext(&self.format).to_string(),
            cover: item.art_id.map(|a| a.to_string()),
        }
    }

    fn single_info(item: &Item) -> TrackInfo {
        TrackInfo {
            title: item.title.clone(),
            number: 1,
            duration: None,
        }
    }

    /// Titres d'un album : `tracklists` de la collection, sinon la page de l'album.
    fn tracks_of(&self, key: &str) -> Result<(Item, Vec<TrackInfo>), SourceError> {
        let found = self.with_collection(|c| {
            let item = c.items.iter().find(|i| i.key == key).cloned();
            let tracks = c.tracks.get(key).cloned();
            (item, tracks)
        })?;
        let Some(item) = found.0 else {
            return Err(SourceError::NotFound);
        };
        if item.single {
            return Ok((item.clone(), vec![Self::single_info(&item)]));
        }
        if let Some(t) = found.1 {
            return Ok((item, t));
        }
        let url = item.item_url.clone().ok_or(SourceError::NotFound)?;
        let html = self.get_text(&url)?;
        let tracks = parse::album_page_tracks(&html)
            .ok_or_else(|| SourceError::Server("page d'album illisible".into()))?;
        if let Some((_, col)) = self.collection.lock().unwrap().as_mut() {
            col.tracks.insert(key.to_string(), tracks.clone());
        }
        Ok((item, tracks))
    }
}

/// `a123#4` → (`a123`, Some(4)) ; `a123` → (`a123`, None).
fn split_item(item: &str) -> (&str, Option<u32>) {
    match item.split_once('#') {
        Some((key, n)) => (key, n.parse().ok()),
        None => (item, None),
    }
}

impl MusicSourcePort for BandcampClient {
    fn ping(&self) -> Result<(), SourceError> {
        self.fan_id().map(|_| ())
    }

    fn artists(&self) -> Result<Vec<RemoteArtist>, SourceError> {
        let mut counts: Vec<(String, u32)> = Vec::new();
        self.with_collection(|c| {
            for item in &c.items {
                match counts.iter_mut().find(|(b, _)| *b == item.band) {
                    Some((_, n)) => *n += 1,
                    None => counts.push((item.band.clone(), 1)),
                }
            }
        })?;
        counts.sort_by_key(|(name, _)| name.to_lowercase());
        Ok(counts
            .into_iter()
            .map(|(name, album_count)| RemoteArtist {
                r#ref: self.rref(format!("band:{name}")),
                name,
                album_count,
            })
            .collect())
    }

    fn artist_albums(&self, artist: &RemoteRef) -> Result<Vec<RemoteAlbum>, SourceError> {
        let band = artist
            .item
            .strip_prefix("band:")
            .ok_or(SourceError::NotFound)?;
        self.with_collection(|c| {
            c.items
                .iter()
                .filter(|i| i.band == band)
                .map(|i| self.album_of_item(i, c.tracks.get(&i.key)))
                .collect()
        })
    }

    fn album_tracks(&self, album: &RemoteRef) -> Result<Vec<RemoteTrack>, SourceError> {
        let (key, _) = split_item(&album.item);
        let (item, tracks) = self.tracks_of(key)?;
        Ok(tracks
            .iter()
            .map(|t| self.track_of(&item, t, item.single))
            .collect())
    }

    fn search(&self, q: &str) -> Result<SearchResults, SourceError> {
        let q = q.trim().to_lowercase();
        let hit = |s: &str| s.to_lowercase().contains(&q);
        let mut found_artists: Vec<(String, u32)> = Vec::new();
        let (albums, tracks) = self.with_collection(|c| {
            for item in c.items.iter().filter(|i| hit(&i.band)) {
                match found_artists.iter_mut().find(|(b, _)| *b == item.band) {
                    Some((_, n)) => *n += 1,
                    None => found_artists.push((item.band.clone(), 1)),
                }
            }
            let albums: Vec<RemoteAlbum> = c
                .items
                .iter()
                .filter(|i| hit(&i.title))
                .map(|i| self.album_of_item(i, c.tracks.get(&i.key)))
                .collect();
            let mut tracks = Vec::new();
            for item in c.items.iter().filter(|i| !i.single) {
                for info in c.tracks.get(&item.key).into_iter().flatten() {
                    if hit(&info.title) {
                        tracks.push(self.track_of(item, info, false));
                    }
                }
            }
            (albums, tracks)
        })?;
        Ok(SearchResults {
            artists: found_artists
                .into_iter()
                .map(|(name, album_count)| RemoteArtist {
                    r#ref: self.rref(format!("band:{name}")),
                    name,
                    album_count,
                })
                .collect(),
            albums,
            tracks,
        })
    }

    fn cover(&self, cover: &str, size: u32) -> Result<Vec<u8>, SourceError> {
        let code = if size <= 350 { 2 } else { 10 };
        let url = format!("{}/img/a{cover}_{code}.jpg", self.art);
        let resp = self.send("GET", &url, None)?;
        let mut bytes = Vec::new();
        resp.into_reader()
            .take(32 * 1024 * 1024)
            .read_to_end(&mut bytes)
            .map_err(|e| SourceError::Unreachable(read_detail(e.kind()).to_string()))?;
        Ok(bytes)
    }

    fn download(
        &self,
        _track: &RemoteRef,
        _out: &mut dyn Write,
        _progress: &mut dyn FnMut(u64, Option<u64>) -> bool,
    ) -> Result<(), SourceError> {
        Err(SourceError::NotFound)
    }

    fn whole_albums(&self) -> bool {
        true
    }

    fn album_of(&self, track: &RemoteRef) -> Option<RemoteAlbum> {
        let (key, _) = split_item(&track.item);
        self.with_collection(|c| {
            let item = c.items.iter().find(|i| i.key == key)?;
            Some(self.album_of_item(item, c.tracks.get(key)))
        })
        .ok()
        .flatten()
    }
}

#[cfg(test)]
mod tests;
