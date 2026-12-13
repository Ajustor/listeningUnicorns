//! Source Bandcamp : collection d'un fan, via les points d'accès non documentés du site.
//! Le cookie `identity` est le seul secret ; il ne sort jamais dans une erreur, un journal
//! ou un `Debug`.

mod parse;
mod unzip;

#[cfg(test)]
mod fake;

use application::ports::music_source_port::{MusicSourcePort, StreamBody};
use domain::entities::source::{
    RemoteAlbum, RemoteArtist, RemoteRef, RemoteTrack, SearchResults, Source, SourceId,
};
use domain::errors::SourceError;
use parse::{Item, StreamUrl, TrackInfo};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub use parse::parse_identity;

const SITE: &str = "https://bandcamp.com";
const ART: &str = "https://f4.bcbits.com";
const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0";
const MAX_REDIRECTS: usize = 5;
const PAGE_SIZE: u32 = 100;
const COLLECTION_TTL: Duration = Duration::from_secs(10 * 60);
/// Écart minimal entre deux pages d'album lues pendant une synchronisation.
const PAGE_GAP: Duration = Duration::from_secs(1);
/// Durée de vie des adresses d'écoute d'un album.
const STREAM_TTL: Duration = Duration::from_secs(10 * 60);
/// Extension des écoutes (`mp3-128`).
const STREAM_EXT: &str = "mp3";
/// Garde-fou contre une pagination qui ne finirait jamais.
const MAX_PAGES: usize = 500;

pub const CHALLENGE: &str = "Bandcamp a bloqué la connexion, réessaie plus tard";
pub const AUTH: &str = "Session Bandcamp expirée : reconnecte-toi";
pub const EXPIRED: &str = "Lien Bandcamp expiré : recharge la collection";
/// Taille des lectures d'un téléchargement : `progress` est appelé au moins à ce rythme.
const CHUNK: usize = 64 * 1024;
const REAUTH: &str = "email-reauth-error";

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

/// Adresses d'écoute d'un album, par numéro de titre.
type Streams = HashMap<u32, StreamUrl>;

/// Réponse d'un échange : la réponse, ou le statut et la réponse d'une erreur HTTP.
type Exchange = Result<ureq::Response, (u16, ureq::Response)>;

#[derive(Default)]
struct Collection {
    items: Vec<Item>,
    tracks: HashMap<String, Vec<TrackInfo>>,
    /// Pages de re-téléchargement, par `<sale_item_type><sale_item_id>`.
    redownload_urls: HashMap<String, String>,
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
    page_gap: Duration,
    /// `COLLECTION_TTL` et `STREAM_TTL`, réglables par les tests.
    collection_ttl: Duration,
    stream_ttl: Duration,
    /// Adresses d'écoute par clé d'achat, lues sur la page de l'album.
    streams: Mutex<HashMap<String, (Instant, Streams)>>,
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

fn starts_with_ci(s: &str, prefix: &str) -> bool {
    s.get(..prefix.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
}

/// Chemin d'une URL absolue, sans requête ni fragment (`/` s'il est vide).
fn path_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    rest.find('/').map_or("/", |at| &rest[at..])
}

/// Vrai si `url` mène à la page de connexion de Bandcamp.
fn is_login(url: &str) -> bool {
    let path = path_of(url);
    path == "/login" || path.starts_with("/login/")
}

/// Résout l'en-tête `Location` d'une redirection par rapport à l'URL d'origine. Seul un
/// `Location` qui commence par `http://` ou `https://` est absolu ; `//hôte/…` garde le
/// schéma courant avec une nouvelle autorité.
fn resolve(base: &str, location: &str) -> String {
    if starts_with_ci(location, "http://") || starts_with_ci(location, "https://") {
        return location.to_string();
    }
    let Some((scheme, authority)) = origin_parts(base) else {
        return location.to_string();
    };
    if let Some(rest) = location.strip_prefix("//") {
        format!("{scheme}://{rest}")
    } else if location.starts_with('/') {
        format!("{scheme}://{authority}{location}")
    } else {
        let path = path_of(base);
        let dir = path.rsplit_once('/').map_or("", |(d, _)| d);
        format!("{scheme}://{authority}{dir}/{location}")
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
            page_gap: PAGE_GAP,
            collection_ttl: COLLECTION_TTL,
            stream_ttl: STREAM_TTL,
            streams: Mutex::new(HashMap::new()),
        }
    }

    /// Écart entre deux pages d'album pendant `catalog` (tests : `Duration::ZERO`).
    pub fn with_page_gap(mut self, gap: Duration) -> Self {
        self.page_gap = gap;
        self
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
        self.send_with(method, url, body, None)?
            .map_err(|(code, resp)| self.status_error(code, resp))
    }

    /// Comme `send`, avec un en-tête `Range` facultatif repris à chaque saut. Une réponse
    /// d'erreur HTTP est rendue telle quelle (`Ok(Err((statut, réponse)))`) pour que
    /// l'appelant décide de son sens.
    fn send_with(
        &self,
        method: &str,
        url: &str,
        body: Option<String>,
        range: Option<&str>,
    ) -> Result<Exchange, SourceError> {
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
            if let Some(range) = range {
                req = req.set("Range", range);
            }
            let result = match &body {
                Some(b) => req.set("Content-Type", "application/json").send_string(b),
                None => req.call(),
            };
            let resp = match result {
                Ok(resp) => resp,
                Err(ureq::Error::Status(code, resp)) => return Ok(Err((code, resp))),
                Err(e) => return Err(self.map_error(e)),
            };
            if !matches!(resp.status(), 301 | 302 | 303 | 307 | 308) {
                return Ok(Ok(resp));
            }
            hops += 1;
            let next = resp.header("Location").map(|l| resolve(&url, l));
            let Some(next) = next.filter(|_| hops <= MAX_REDIRECTS) else {
                return Err(SourceError::Server("trop de redirections".into()));
            };
            if is_login(&next) {
                return Err(self.auth_lost());
            }
            if !matches!(resp.status(), 307 | 308) {
                method = "GET".into();
                body = None;
            }
            url = next;
        }
    }

    fn status_error(&self, code: u16, resp: ureq::Response) -> SourceError {
        let text = resp.into_string().unwrap_or_default();
        if parse::is_challenge(&text) {
            plain(CHALLENGE)
        } else {
            match code {
                401 | 403 => self.auth_lost(),
                404 => SourceError::NotFound,
                _ => SourceError::Server(format!("HTTP {code}")),
            }
        }
    }

    fn map_error(&self, e: ureq::Error) -> SourceError {
        match e {
            ureq::Error::Status(code, resp) => self.status_error(code, resp),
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

    /// Page d'album (`item_url`). Sur une autre origine que le site (sous-domaine de
    /// l'artiste, domaine propre), aucun cookie n'est envoyé : un refus 401, 403, 404 ou
    /// 410 y signifie une page absente (`NotFound`), pas une session perdue.
    fn album_page(&self, url: &str) -> Result<String, SourceError> {
        let resp = match self.send_with("GET", url, None, None)? {
            Ok(resp) => resp,
            Err((code, resp)) => {
                let foreign = !self.may_send_cookie(resp.get_url());
                if foreign && matches!(code, 401 | 403 | 404 | 410) {
                    let text = resp.into_string().unwrap_or_default();
                    return Err(if parse::is_challenge(&text) {
                        plain(CHALLENGE)
                    } else {
                        SourceError::NotFound
                    });
                }
                return Err(self.status_error(code, resp));
            }
        };
        let text = resp
            .into_string()
            .map_err(|_| SourceError::Server("réponse illisible".into()))?;
        if parse::is_challenge(&text) {
            return Err(plain(CHALLENGE));
        }
        Ok(text)
    }

    /// Session perdue en cours de route : fan_id et collection seront relus au prochain
    /// essai.
    fn auth_lost(&self) -> SourceError {
        *self.fan_id.lock().unwrap() = None;
        *self.collection.lock().unwrap() = None;
        plain(AUTH)
    }

    /// `fan_id` de la page d'accueil, sinon de `/api/fan/2/collection_summary`.
    fn fan_id(&self) -> Result<u64, SourceError> {
        if let Some(id) = *self.fan_id.lock().unwrap() {
            return Ok(id);
        }
        let html = self.get_text(&format!("{}/", self.site))?;
        let id = match parse::fan_id(&html) {
            Some(id) => id,
            None => {
                let url = format!("{}/api/fan/2/collection_summary", self.site);
                match self.get_text(&url) {
                    Ok(json) => parse::summary_fan_id(&json).ok_or_else(|| plain(AUTH))?,
                    Err(e @ SourceError::Unreachable(_)) => return Err(e),
                    Err(e) if e == plain(CHALLENGE) => return Err(e),
                    Err(_) => return Err(plain(AUTH)),
                }
            }
        };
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
            if parse::auth_error(&text) {
                return Err(self.auth_lost());
            }
            let page = parse::parse_page(&text)
                .ok_or_else(|| SourceError::Server("réponse invalide".into()))?;
            col.items.extend(page.items);
            col.tracks.extend(page.tracklists);
            col.redownload_urls.extend(page.redownload_urls);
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
                if at.elapsed() < self.collection_ttl {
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
            album_id: Some(item.key.clone()),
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
        let html = self.album_page(&url)?;
        let tracks = parse::album_page_tracks(&html)
            .ok_or_else(|| SourceError::Server("page d'album illisible".into()))?;
        if let Some((_, col)) = self.collection.lock().unwrap().as_mut() {
            col.tracks.insert(key.to_string(), tracks.clone());
        }
        Ok((item, tracks))
    }

    /// Lien expiré : la collection (et ses liens) sera relue au prochain accès.
    fn expired(&self) -> SourceError {
        *self.collection.lock().unwrap() = None;
        plain(EXPIRED)
    }

    /// Réponse portant le fichier d'un achat : page de re-téléchargement, lien du format,
    /// statdownload, puis le fichier. Aucune URL n'apparaît dans les erreurs.
    fn file_response(&self, item: &Item) -> Result<ureq::Response, SourceError> {
        let page_url = self
            .with_collection(|c| c.redownload_urls.get(&item.key).cloned())?
            .ok_or(SourceError::NotFound)?;
        // Pas de test de `email-reauth-error` ici : la page normale en porte un modèle
        // caché. Seule une réponse HTML à la place du fichier signale un lien expiré.
        let html = self.get_text(&page_url)?;
        if parse::auth_error(&html) {
            return Err(self.auth_lost());
        }
        let urls = parse::download_urls(&html, item.item_id).ok_or(SourceError::NotFound)?;
        let url = urls.get(&self.format).ok_or_else(|| {
            plain(&format!(
                "format {} indisponible sur Bandcamp",
                format_label(&self.format)
            ))
        })?;
        let file_url = if url.contains("/download/") {
            let stat = self.get_text(&url.replacen("/download/", "/statdownload/", 1))?;
            match parse::stat(&stat) {
                parse::Stat::Ok => url.clone(),
                parse::Stat::Url(u) => u,
                parse::Stat::Unknown => {
                    return Err(SourceError::Server("réponse inattendue".into()));
                }
            }
        } else {
            url.clone()
        };
        let resp = self.send("GET", &file_url, None)?;
        if resp.content_type() == "text/html" {
            let mut text = String::new();
            let _ = resp
                .into_reader()
                .take(1024 * 1024)
                .read_to_string(&mut text);
            return Err(if text.contains(REAUTH) {
                self.expired()
            } else if parse::is_challenge(&text) {
                plain(CHALLENGE)
            } else {
                SourceError::Server("réponse inattendue".into())
            });
        }
        Ok(resp)
    }

    /// Extension du fichier reçu : celle de `Content-Disposition` si c'est une extension
    /// audio connue, sinon celle du format.
    fn file_ext(&self, resp: &ureq::Response) -> String {
        resp.header("Content-Disposition")
            .and_then(parse::disposition_ext)
            .filter(|e| unzip::AUDIO.contains(&e.as_str()))
            .unwrap_or_else(|| format_ext(&self.format).to_string())
    }

    /// Titre acheté seul : écrit en direct dans `dir/<Titre>.<ext>.part`, puis renommé.
    fn land_single(
        &self,
        item: &Item,
        dir: &Path,
        progress: &mut dyn FnMut(u64, Option<u64>) -> bool,
    ) -> Result<Vec<(RemoteRef, PathBuf)>, SourceError> {
        let resp = self.file_response(item)?;
        let ext = self.file_ext(&resp);
        let mut rollback = unzip::Rollback::prepare(dir)?;
        let stem = application::offline_path::sanitize(&item.title);
        let (target, part, file) = unzip::create_free(dir, &stem, &ext, &mut rollback)?;
        let mut out = BufWriter::new(file);
        copy_progress(resp, &mut out, progress)?;
        out.flush().map_err(unzip::io)?;
        drop(out);
        unzip::rename_into(&part, &target, &mut rollback)?;
        rollback.commit();
        Ok(vec![(self.rref(item.key.clone()), target)])
    }

    /// Album : l'archive passe par `dir/.bandcamp-<item>.zip.part`, puis est extraite.
    fn land_album(
        &self,
        item: &Item,
        tracks: &[TrackInfo],
        dir: &Path,
        skip: &HashSet<RemoteRef>,
        progress: &mut dyn FnMut(u64, Option<u64>) -> bool,
    ) -> Result<Vec<(RemoteRef, PathBuf)>, SourceError> {
        let skipped = |n: u32| skip.contains(&self.rref(format!("{}#{n}", item.key)));
        if !tracks.is_empty() && tracks.iter().all(|t| skipped(t.number)) {
            return Ok(Vec::new());
        }
        let resp = self.file_response(item)?;
        let ext = self.file_ext(&resp);
        let mut rollback = unzip::Rollback::prepare(dir)?;
        let stem = format!(
            ".bandcamp-{}",
            application::offline_path::sanitize(&item.key)
        );
        let (_, tmp, file) = unzip::create_free(dir, &stem, "zip", &mut rollback)?;
        let mut out = BufWriter::new(file);
        let (done, total) = {
            let mut last = (0, None);
            copy_progress(resp, &mut out, &mut |d, t| {
                last = (d, t);
                progress(d, t)
            })?;
            last
        };
        out.flush().map_err(unzip::io)?;
        drop(out);
        let mut magic = [0u8; 4];
        let is_zip = File::open(&tmp)
            .and_then(|mut f| f.read_exact(&mut magic))
            .is_ok()
            && magic == *b"PK\x03\x04";
        let landed = if is_zip {
            let mut tick = || progress(done, total);
            unzip::extract(&tmp, dir, tracks, &skipped, &mut rollback, &mut tick)?
        } else if let [only] = tracks {
            // album d'un seul titre servi sans archive
            if skipped(only.number) {
                Vec::new()
            } else {
                let stem = format!(
                    "{:02} - {}",
                    only.number,
                    application::offline_path::sanitize(&only.title)
                );
                let target = unzip::free_name(dir, &stem, &ext);
                unzip::rename_into(&tmp, &target, &mut rollback)?;
                vec![(only.number, target)]
            }
        } else {
            return Err(SourceError::Server("archive invalide".into()));
        };
        let _ = std::fs::remove_file(&tmp);
        rollback.commit();
        Ok(landed
            .into_iter()
            .map(|(n, p)| (self.rref(format!("{}#{n}", item.key)), p))
            .collect())
    }

    /// Titres de toute la collection `col` ; les pages d'album lues sont gardées dans
    /// `col.tracks`. Une page absente (404) ou sans `data-tralbum` fait sauter l'album.
    fn catalog_of(
        &self,
        col: &mut Collection,
        progress: &mut dyn FnMut(usize),
    ) -> Result<Vec<RemoteTrack>, SourceError> {
        let mut all = Vec::new();
        let mut page_read = false;
        for item in &col.items {
            if item.single {
                all.push(self.track_of(item, &Self::single_info(item), true));
                progress(all.len());
                continue;
            }
            let tracks = match col.tracks.get(&item.key) {
                Some(t) => t.clone(),
                None => {
                    let Some(url) = item.item_url.as_deref() else {
                        continue;
                    };
                    if page_read {
                        std::thread::sleep(self.page_gap);
                    }
                    page_read = true;
                    let html = match self.album_page(url) {
                        Ok(html) => html,
                        Err(SourceError::NotFound) => continue,
                        Err(e) => return Err(e),
                    };
                    let Some(tracks) = parse::album_page_tracks(&html) else {
                        continue;
                    };
                    col.tracks.insert(item.key.clone(), tracks.clone());
                    tracks
                }
            };
            all.extend(tracks.iter().map(|t| self.track_of(item, t, false)));
            progress(all.len());
        }
        Ok(all)
    }

    /// Adresse d'écoute du titre `number` de l'achat `item` (l'unique titre de la page si
    /// `number` vaut `None`). La page de l'album est gardée `STREAM_TTL`.
    fn stream_url(&self, item: &Item, number: Option<u32>) -> Result<StreamUrl, SourceError> {
        let cached = self
            .streams
            .lock()
            .unwrap()
            .get(&item.key)
            .filter(|(at, _)| at.elapsed() < self.stream_ttl)
            .map(|(_, urls)| urls.clone());
        let urls = match cached {
            Some(urls) => urls,
            None => {
                let url = item.item_url.as_deref().ok_or(SourceError::NotFound)?;
                let html = self.album_page(url)?;
                // page sans `data-tralbum` : pas d'écoute à lire
                let urls = parse::album_page_streams(&html).ok_or(SourceError::NotFound)?;
                self.streams
                    .lock()
                    .unwrap()
                    .insert(item.key.clone(), (Instant::now(), urls.clone()));
                urls
            }
        };
        let found = match number {
            Some(n) => urls.get(&n).cloned(),
            None if urls.len() == 1 => urls.into_values().next(),
            None => None,
        };
        found.ok_or(SourceError::NotFound)
    }

    /// Requête d'écoute. `Ok(None)` : adresse refusée (403, 404 ou 410).
    fn fetch_stream(&self, url: &StreamUrl, from: u64) -> Result<Option<StreamBody>, SourceError> {
        let range = (from > 0).then(|| format!("bytes={from}-"));
        let resp = match self.send_with("GET", &url.0, None, range.as_deref())? {
            Ok(resp) => resp,
            Err((code, resp)) => {
                let text = resp.into_string().unwrap_or_default();
                return if parse::is_challenge(&text) {
                    Err(plain(CHALLENGE))
                } else if matches!(code, 403 | 404 | 410) {
                    Ok(None)
                } else {
                    Err(SourceError::Server(format!("HTTP {code}")))
                };
            }
        };
        if resp.content_type() == "text/html" {
            let mut text = String::new();
            let _ = resp
                .into_reader()
                .take(1024 * 1024)
                .read_to_string(&mut text);
            return Err(if parse::is_challenge(&text) {
                plain(CHALLENGE)
            } else {
                SourceError::Server("réponse inattendue".into())
            });
        }
        if from > 0 && resp.status() != 206 {
            return Err(SourceError::Server("reprise refusée".into()));
        }
        let length = resp
            .header("Content-Length")
            .and_then(|v| v.trim().parse::<u64>().ok());
        let total = resp
            .header("Content-Range")
            .filter(|_| resp.status() == 206)
            .and_then(|v| v.rsplit_once('/')?.1.trim().parse().ok())
            .or(length.map(|l| l + from));
        Ok(Some(StreamBody {
            reader: Box::new(resp.into_reader()),
            total,
            ext: STREAM_EXT.to_string(),
        }))
    }
}

/// Recopie `resp` dans `out` par blocs de 64 Kio ; `progress` reçoit (octets reçus,
/// `Content-Length`) après chaque bloc. Un corps vide est une erreur.
fn copy_progress(
    resp: ureq::Response,
    out: &mut dyn Write,
    progress: &mut dyn FnMut(u64, Option<u64>) -> bool,
) -> Result<u64, SourceError> {
    let total = resp
        .header("Content-Length")
        .and_then(|v| v.trim().parse().ok());
    let mut reader = resp.into_reader();
    let mut buf = vec![0; CHUNK];
    let mut done = 0u64;
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(SourceError::Unreachable(read_detail(e.kind()).into())),
        };
        out.write_all(&buf[..n]).map_err(unzip::io)?;
        done += n as u64;
        if !progress(done, total) {
            return Err(SourceError::Cancelled);
        }
    }
    if done == 0 {
        return Err(SourceError::Server("fichier vide".into()));
    }
    Ok(done)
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

    /// Seuls les titres achetés seuls (`item_type` `track` ou `tralbum_type` `t`) se
    /// téléchargent un par un.
    fn download(
        &self,
        track: &RemoteRef,
        out: &mut dyn Write,
        progress: &mut dyn FnMut(u64, Option<u64>) -> bool,
    ) -> Result<(), SourceError> {
        if track.item.contains('#') {
            return Err(SourceError::NotFound);
        }
        let key = track.item.as_str();
        let item = self
            .with_collection(|c| c.items.iter().find(|i| i.key == key).cloned())?
            .filter(|i| i.single)
            .ok_or(SourceError::NotFound)?;
        let resp = self.file_response(&item)?;
        copy_progress(resp, out, progress).map(|_| ())
    }

    fn download_album(
        &self,
        album: &RemoteRef,
        dir: &Path,
        skip: &HashSet<RemoteRef>,
        progress: &mut dyn FnMut(u64, Option<u64>) -> bool,
    ) -> Result<Vec<(RemoteRef, PathBuf)>, SourceError> {
        let (key, _) = split_item(&album.item);
        let (item, tracks) = self.tracks_of(key)?;
        if item.single {
            if skip.contains(&self.rref(item.key.clone())) {
                return Ok(Vec::new());
            }
            return self.land_single(&item, dir, progress);
        }
        self.land_album(&item, &tracks, dir, skip, progress)
    }

    /// Relit la collection (sans le cache), puis la remet en cache si tout a réussi.
    fn catalog(&self, progress: &mut dyn FnMut(usize)) -> Result<Vec<RemoteTrack>, SourceError> {
        let mut col = self.fetch_collection()?;
        let all = self.catalog_of(&mut col, progress)?;
        *self.collection.lock().unwrap() = Some((Instant::now(), col));
        Ok(all)
    }

    /// Écoute MP3 128 de la page de l'album. `NotFound` : pas d'écoute pour ce titre.
    fn open_stream(&self, track: &RemoteRef, from: u64) -> Result<StreamBody, SourceError> {
        let (key, number) = split_item(&track.item);
        // Une collection périmée suffit pour trouver la page de l'album : elle n'est relue
        // (avec le cookie) que si l'achat n'y est pas, ou s'il n'y en a aucune.
        let find = |c: &Collection| c.items.iter().find(|i| i.key == key).cloned();
        let stale = self
            .collection
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|(_, c)| find(c));
        let item = match stale {
            Some(item) => item,
            None => self
                .with_collection(|c| find(c))?
                .ok_or(SourceError::NotFound)?,
        };
        let number = if item.single {
            None
        } else {
            Some(number.ok_or(SourceError::NotFound)?)
        };
        for _ in 0..2 {
            let url = self.stream_url(&item, number)?;
            if let Some(body) = self.fetch_stream(&url, from)? {
                return Ok(body);
            }
            // adresse refusée : la page sera relue une fois
            self.streams.lock().unwrap().remove(&item.key);
        }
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
