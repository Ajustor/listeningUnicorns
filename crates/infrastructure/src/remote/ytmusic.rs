//! Source YouTube Music, sans compte et en écoute seule.
//!
//! YouTube n'a pas d'API publique pour cela : on interroge celle de ses propres clients.
//! - recherche, albums, artistes : comme music.youtube.com ;
//! - titres d'un album : comme l'app Android VR, qui donne les titres là où le site donne
//!   souvent leurs clips (intro et durée différentes) ;
//! - son : comme les clients de `PLAYERS`, dont les adresses sont directes.
//!
//! Tout cela peut changer sans prévenir. Les adresses du son expirent : la référence d'un
//! titre est l'identifiant de sa vidéo, et chaque ouverture demande une adresse neuve.

use super::subsonic::{host_of, read_detail, transport_detail};
use application::ports::music_source_port::{MusicSourcePort, StreamBody};
use domain::entities::source::{
    RemoteAlbum, RemoteArtist, RemoteRef, RemoteTrack, SearchResults, Source, SourceId,
};
use domain::errors::SourceError;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const WEB: &str = "https://music.youtube.com";
const WEB_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";
const PLAYER_HOST: &str = "https://www.youtube.com";
const VR_HOST: &str = "https://youtubei.googleapis.com";
const VR_VERSION: &str = "1.73.21";
const VR_AGENT: &str =
    "com.google.android.apps.youtube.vr.pico/1.73.21 (Linux; U; Android 10; A8110 Build/QKQ1) gzip";

// Filtres de la recherche.
const SONGS: &str = "EgWKAQIIAWoKEAkQBRAKEAMQBA==";
const ALBUMS: &str = "EgWKAQIYAWoKEAkQBRAKEAMQBA==";
const ARTISTS: &str = "EgWKAQIgAWoKEAkQBRAKEAMQBA==";

const NEW_RELEASES: &str = "FEmusic_new_releases_albums";
const MAX_FEATURED: usize = 50;
const UNKNOWN_ARTIST: &str = "Artiste inconnu";
/// AAC-LC ~128 kbps en MP4 : le meilleur format que notre lecteur sait décoder.
const AAC: u64 = 140;
/// Une requête unique sur un gros fichier est bridée à ~30 Kio/s ; par blocs, non.
const BLOCK: u64 = 1024 * 1024;
const SESSION_TTL: Duration = Duration::from_secs(6 * 3600);

/// Client sous lequel on demande le son.
struct Player {
    name: &'static str,
    id: &'static str,
    version: &'static str,
    agent: &'static str,
    model: &'static str,
    os: &'static str,
    os_version: &'static str,
}

/// Essayés dans l'ordre. Le second a les titres « pour enfants », que le premier refuse, et
/// les fichiers que YouTube coupe après 1 Mio pour le premier (HTTP 403).
const PLAYERS: [Player; 2] = [
    Player {
        name: "VISIONOS",
        id: "101",
        version: "1.02",
        agent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15",
        model: "RealityDevice17,1",
        os: "visionOS",
        os_version: "26.5.23O471",
    },
    Player {
        name: "IOS_PRODUCER",
        id: "92",
        version: "0.147.945",
        agent: "com.google.ios.youtubeproducer/0.147.945 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)",
        model: "iPhone16,2",
        os: "iPhone",
        os_version: "18.3.2.22D82",
    },
];

/// Ce que la page d'accueil donne à un visiteur, et que toute requête reprend.
#[derive(Clone)]
struct Session {
    version: String,
    visitor: String,
    read_at: Instant,
}

/// Par adresse du site : l'app recrée le client à chaque usage, la page n'est lue qu'une fois.
static SESSIONS: Mutex<Option<HashMap<String, Session>>> = Mutex::new(None);

pub struct YtMusicClient {
    source: SourceId,
    web: String,
    player: String,
    vr: String,
    agent: ureq::Agent,
}

/// Jamais l'URL entière : celle du son porte des jetons.
fn failed(e: ureq::Error) -> SourceError {
    match e {
        ureq::Error::Status(404, _) => SourceError::NotFound,
        ureq::Error::Status(code, _) => SourceError::Server(format!("HTTP {code}")),
        ureq::Error::Transport(t) => SourceError::Unreachable(transport_detail(t.kind()).into()),
    }
}

fn read_json(answer: ureq::Response) -> Result<Value, SourceError> {
    // Pas `into_string`, limité à 10 Mio, ni l'erreur de serde, sans intérêt ici.
    serde_json::from_reader(answer.into_reader())
        .map_err(|_| SourceError::Server("réponse illisible".into()))
}

impl YtMusicClient {
    pub fn new(source: &Source) -> Self {
        Self::with_hosts(source, WEB, PLAYER_HOST, VR_HOST)
    }

    fn with_hosts(source: &Source, web: &str, player: &str, vr: &str) -> Self {
        Self {
            source: source.id.clone(),
            web: web.into(),
            player: player.into(),
            vr: vr.into(),
            agent: ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_secs(10))
                .timeout_read(Duration::from_secs(20))
                .build(),
        }
    }

    fn sessions<T>(&self, f: impl FnOnce(&mut HashMap<String, Session>) -> T) -> T {
        let mut guard = SESSIONS.lock().unwrap_or_else(|e| e.into_inner());
        f(guard.get_or_insert_with(HashMap::new))
    }

    fn session(&self) -> Result<Session, SourceError> {
        let kept = self.sessions(|all| all.get(&self.web).cloned());
        if let Some(s) = kept.filter(|s| s.read_at.elapsed() < SESSION_TTL) {
            return Ok(s);
        }
        let html = self
            .agent
            .get(&format!("{}/", self.web))
            .set("User-Agent", WEB_AGENT)
            .set("Cookie", "SOCS=CAI") // cookies refusés : pas de page de consentement
            .call()
            .map_err(failed)?
            .into_string()
            .map_err(|e| SourceError::Unreachable(read_detail(e.kind()).into()))?;
        let read = |key| {
            in_page(&html, key)
                .ok_or_else(|| SourceError::Server("page d'accueil inattendue".into()))
        };
        let session = Session {
            version: read("INNERTUBE_CLIENT_VERSION")?,
            visitor: read("VISITOR_DATA")?,
            read_at: Instant::now(),
        };
        self.sessions(|all| all.insert(self.web.clone(), session.clone()));
        Ok(session)
    }

    /// Une requête du site ; `body` reçoit le contexte du client.
    fn ask(&self, endpoint: &str, mut body: Value) -> Result<Value, SourceError> {
        let session = self.session()?;
        body["context"] = json!({ "client": {
            "clientName": "WEB_REMIX",
            "clientVersion": session.version,
            "visitorData": session.visitor,
            "hl": "fr",
            "gl": "FR",
        }});
        let answer = self
            .agent
            .post(&format!(
                "{}/youtubei/v1/{endpoint}?prettyPrint=false",
                self.web
            ))
            .set("User-Agent", WEB_AGENT)
            .set("Origin", &self.web)
            .send_json(body);
        if matches!(answer, Err(ureq::Error::Status(..))) {
            // Peut-être une version trop ancienne : la prochaine requête relit la page.
            self.sessions(|all| all.remove(&self.web));
        }
        read_json(answer.map_err(failed)?)
    }

    fn search_rows(&self, q: &str, filter: &str) -> Result<Value, SourceError> {
        self.ask("search", json!({ "query": q, "params": filter }))
    }

    fn reference(&self, item: &str) -> RemoteRef {
        RemoteRef {
            source: self.source.clone(),
            item: item.into(),
        }
    }

    /// Ligne d'un titre trouvé : « artistes • album • durée ».
    fn found_track(&self, row: &Value) -> Option<RemoteTrack> {
        let byline = segments(column(row, 1));
        let (album, album_id) = byline
            .iter()
            .find_map(|s| Some((s.text.clone(), s.album.clone()?)))
            .map_or((String::new(), None), |(t, id)| (t, Some(id)));
        Some(RemoteTrack {
            r#ref: self.reference(row["playlistItemData"]["videoId"].as_str()?),
            title: text(column(row, 0))?,
            artist: byline
                .first()
                .map_or_else(|| UNKNOWN_ARTIST.into(), |s| s.text.clone()),
            album,
            album_id,
            track_number: None,
            duration: byline.iter().find_map(|s| clock(&s.text)),
            size: None,
            suffix: "m4a".into(),
            cover: cover_of(&row["thumbnail"]),
        })
    }

    /// Album d'une ligne de recherche ou d'une vignette. `artist` : celui de la page, dont
    /// les vignettes ne le répètent pas.
    fn album(
        &self,
        link: &Value,
        title: &Value,
        byline: &Value,
        cover: &Value,
        artist: Option<&str>,
    ) -> Option<RemoteAlbum> {
        let id = link["browseEndpoint"]["browseId"]
            .as_str()
            .filter(|id| id.starts_with("MPREb_"))?;
        let byline = segments(byline);
        let year = byline.iter().find_map(|s| year(&s.text));
        // « Album • Artiste • 2013 » : l'artiste a un lien, ou suit le type.
        let named = byline
            .iter()
            .find(|s| s.artist)
            .or_else(|| byline.get(1).filter(|s| self::year(&s.text).is_none()))
            .map(|s| s.text.clone());
        Some(RemoteAlbum {
            r#ref: self.reference(id),
            title: text(title)?,
            artist: named
                .or_else(|| artist.map(Into::into))
                .unwrap_or_else(|| UNKNOWN_ARTIST.into()),
            year,
            cover: cover_of(cover),
            track_count: 0,
        })
    }

    /// Les albums d'une page de vignettes, sans doublon.
    fn tiles(&self, page: &Value, artist: Option<&str>) -> Vec<RemoteAlbum> {
        all(page, "musicTwoRowItemRenderer")
            .into_iter()
            .filter_map(|t| {
                self.album(
                    &t["navigationEndpoint"],
                    &t["title"],
                    &t["subtitle"],
                    &t["thumbnailRenderer"],
                    artist,
                )
            })
            .collect()
    }

    /// Titres d'un album (identifiant, titre, durée), sans leurs clips.
    fn songs_of(&self, playlist: &str) -> Result<Vec<Song>, SourceError> {
        let answer = self
            .agent
            .post(&format!("{}/youtubei/v1/next?prettyPrint=false", self.vr))
            .set("User-Agent", VR_AGENT)
            .set("X-YouTube-Client-Name", "28")
            .set("X-YouTube-Client-Version", VR_VERSION)
            .send_json(json!({
                "context": { "client": {
                    "clientName": "ANDROID_VR",
                    "clientVersion": VR_VERSION,
                    "deviceMake": "Pico",
                    "deviceModel": "A8110",
                    "osName": "Android",
                    "osVersion": "10",
                    "androidSdkVersion": 29,
                    "hl": "fr",
                    "gl": "FR",
                }},
                "playlistId": playlist,
            }))
            .map_err(failed)?;
        Ok(all(&read_json(answer)?, "playlistPanelVideoRenderer")
            .into_iter()
            .filter_map(|v| {
                Some(Song {
                    id: v["videoId"].as_str()?.into(),
                    title: text(&v["title"])?,
                    duration: text(&v["lengthText"]).and_then(|t| clock(&t)),
                })
            })
            .collect())
    }

    /// Adresse et taille du son d'un titre.
    fn audio(&self, video: &str, player: &Player) -> Result<(String, u64), SourceError> {
        let session = self.session()?;
        let answer = self
            .agent
            .post(&format!(
                "{}/youtubei/v1/player?prettyPrint=false",
                self.player
            ))
            .set("User-Agent", player.agent)
            .set("X-YouTube-Client-Name", player.id)
            .set("X-YouTube-Client-Version", player.version)
            .set("X-Goog-Visitor-Id", &session.visitor)
            .send_json(json!({
                "context": { "client": {
                    "clientName": player.name,
                    "clientVersion": player.version,
                    "deviceMake": "Apple",
                    "deviceModel": player.model,
                    "osName": player.os,
                    "osVersion": player.os_version,
                    "userAgent": player.agent,
                    "visitorData": session.visitor,
                    "hl": "fr",
                    "gl": "FR",
                }},
                "videoId": video,
            }))
            .map_err(failed)?;
        let answer = read_json(answer)?;
        let status = &answer["playabilityStatus"];
        if status["status"] != "OK" {
            return Err(SourceError::Plain(match status["reason"].as_str() {
                Some(reason) => format!("refusé par YouTube ({reason})"),
                None => "refusé par YouTube".into(),
            }));
        }
        // Un clip doublé liste le même format une fois par langue : la piste par défaut d'abord.
        let formats = answer["streamingData"]["adaptiveFormats"].as_array();
        let aac = || formats.into_iter().flatten().filter(|f| f["itag"] == AAC);
        aac()
            .find(|f| f["audioTrack"]["audioIsDefault"] == true)
            .or_else(|| aac().next())
            .and_then(|f| {
                let size = f["contentLength"].as_str()?.parse().ok()?;
                Some((f["url"].as_str()?.to_string(), size))
            })
            .ok_or_else(|| SourceError::Plain("aucun son lisible chez YouTube".into()))
    }
}

struct Song {
    id: String,
    title: String,
    duration: Option<Duration>,
}

// ---- Analyse ----

/// La chaîne JSON associée à `key` dans une page HTML.
fn in_page(html: &str, key: &str) -> Option<String> {
    let mark = format!("\"{key}\":");
    let start = html.find(&mark)? + mark.len();
    serde_json::Deserializer::from_str(&html[start..])
        .into_iter::<String>()
        .next()?
        .ok()
}

/// Tous les objets rangés sous `key`, dans l'ordre de la page.
fn all<'a>(v: &'a Value, key: &str) -> Vec<&'a Value> {
    fn walk<'a>(v: &'a Value, key: &str, out: &mut Vec<&'a Value>) {
        match v {
            Value::Object(map) => {
                for (k, v) in map {
                    if k == key {
                        out.push(v);
                    } else {
                        walk(v, key, out);
                    }
                }
            }
            Value::Array(list) => list.iter().for_each(|v| walk(v, key, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(v, key, &mut out);
    out
}

/// Un texte de YouTube (`runs`), recollé ; `None` s'il est vide.
fn text(v: &Value) -> Option<String> {
    let t: String = v["runs"]
        .as_array()?
        .iter()
        .filter_map(|r| r["text"].as_str())
        .collect();
    let t = t.trim();
    (!t.is_empty()).then(|| t.to_string())
}

fn column(row: &Value, i: usize) -> &Value {
    &row["flexColumns"][i]["musicResponsiveListItemFlexColumnRenderer"]["text"]
}

/// Morceau d'une ligne « a • b • c ».
#[derive(Default)]
struct Segment {
    text: String,
    /// Contient un lien vers un artiste.
    artist: bool,
    /// Album vers lequel il mène.
    album: Option<String>,
}

fn segments(v: &Value) -> Vec<Segment> {
    let mut out = vec![Segment::default()];
    for run in v["runs"].as_array().into_iter().flatten() {
        let t = run["text"].as_str().unwrap_or_default();
        if t.trim() == "•" {
            out.push(Segment::default());
            continue;
        }
        let last = out.last_mut().expect("jamais vide");
        last.text.push_str(t);
        let link = &run["navigationEndpoint"]["browseEndpoint"];
        let page = link["browseEndpointContextSupportedConfigs"]
            ["browseEndpointContextMusicConfig"]["pageType"]
            .as_str();
        match page {
            Some("MUSIC_PAGE_TYPE_ARTIST") => last.artist = true,
            Some("MUSIC_PAGE_TYPE_ALBUM") => last.album = link["browseId"].as_str().map(Into::into),
            _ => {}
        }
    }
    for s in &mut out {
        s.text = s.text.trim().to_string();
    }
    out.retain(|s| !s.text.is_empty());
    out
}

fn year(t: &str) -> Option<u32> {
    (t.len() == 4).then(|| t.parse().ok()).flatten()
}

/// « 4:36 » ou « 1:02:03 ».
fn clock(t: &str) -> Option<Duration> {
    if !t.contains(':') {
        return None;
    }
    t.split(':')
        .try_fold(0u64, |sum, n| {
            sum.checked_mul(60)?.checked_add(n.parse().ok()?)
        })
        .map(Duration::from_secs)
}

/// L'adresse de la plus grande image.
fn cover_of(v: &Value) -> Option<String> {
    all(v, "thumbnails").first()?.as_array()?.last()?["url"]
        .as_str()
        .map(Into::into)
}

/// L'adresse d'une image à la taille voulue (`…=w544-h544-l90-rj`).
fn sized(cover: &str, size: u32) -> String {
    match cover.rsplit_once('=') {
        Some((base, options)) if options.starts_with('w') => {
            format!("{base}=w{size}-h{size}-l90-rj")
        }
        _ => cover.into(),
    }
}

/// Les images ne viennent que des serveurs de Google.
fn is_image_host(url: &str) -> bool {
    let host = host_of(url);
    url.starts_with("https://")
        && ["googleusercontent.com", "ggpht.com", "ytimg.com"]
            .iter()
            .any(|d| host.strip_suffix(d).is_some_and(|h| h.ends_with('.')))
}

// ---- Son ----

/// Le son, demandé bloc après bloc.
struct Blocks {
    agent: ureq::Agent,
    player: &'static Player,
    url: String,
    /// Prochain octet à rendre.
    at: u64,
    /// Fin du bloc ouvert.
    end: u64,
    total: u64,
    block: Box<dyn Read + Send + Sync>,
}

impl Blocks {
    fn advance(&mut self) -> Result<(), SourceError> {
        let end = (self.at + BLOCK).min(self.total);
        let answer = self
            .agent
            .get(&self.url)
            .set("User-Agent", self.player.agent)
            .set("Range", &format!("bytes={}-{}", self.at, end - 1))
            .call()
            .map_err(failed)?;
        if answer.status() != 206 {
            return Err(SourceError::Server("extrait refusé".into()));
        }
        self.block = answer.into_reader();
        self.end = end;
        Ok(())
    }
}

impl Read for Blocks {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() || self.at >= self.total {
            return Ok(0);
        }
        if self.at >= self.end {
            // Refus en route : le cache reprend ici avec une adresse neuve.
            self.advance()
                .map_err(|e| std::io::Error::other(e.to_string()))?;
        }
        let most = buf
            .len()
            .min(usize::try_from(self.end - self.at).unwrap_or(usize::MAX));
        let n = self.block.read(&mut buf[..most])?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        self.at += n as u64;
        Ok(n)
    }
}

impl MusicSourcePort for YtMusicClient {
    fn ping(&self) -> Result<(), SourceError> {
        // La page d'accueil peut être en mémoire : on demande vraiment quelque chose.
        self.search_rows("musique", SONGS).map(|_| ())
    }

    fn artists(&self) -> Result<Vec<RemoteArtist>, SourceError> {
        Ok(Vec::new())
    }

    /// Les nouveautés.
    fn featured(&self) -> Result<Vec<RemoteAlbum>, SourceError> {
        let page = self.ask("browse", json!({ "browseId": NEW_RELEASES }))?;
        let mut albums = self.tiles(&page, None);
        albums.truncate(MAX_FEATURED);
        Ok(albums)
    }

    fn artist_albums(&self, artist: &RemoteRef) -> Result<Vec<RemoteAlbum>, SourceError> {
        let page = self.ask("browse", json!({ "browseId": artist.item }))?;
        let name = page["header"]
            .as_object()
            .and_then(|h| h.values().find_map(|h| text(&h["title"])));
        let mut albums = Vec::new();
        for shelf in all(&page, "musicCarouselShelfRenderer") {
            let shown = self.tiles(shelf, name.as_deref());
            if shown.is_empty() {
                continue; // playlists, clips, artistes proches
            }
            // Le titre mène à la liste complète, quand la page n'en montre qu'une partie.
            let more = all(&shelf["header"], "browseEndpoint")
                .into_iter()
                .find(|l| {
                    l["browseId"]
                        .as_str()
                        .is_some_and(|b| b.starts_with("MPAD"))
                });
            albums.extend(match more {
                Some(l) => {
                    let list = self.ask(
                        "browse",
                        json!({ "browseId": l["browseId"], "params": l["params"] }),
                    )?;
                    let full = self.tiles(&list, name.as_deref());
                    if full.is_empty() {
                        shown
                    } else {
                        full
                    }
                }
                None => shown,
            });
        }
        let mut seen = HashSet::new();
        albums.retain(|a| seen.insert(a.r#ref.item.clone()));
        Ok(albums)
    }

    fn album_tracks(&self, album: &RemoteRef) -> Result<Vec<RemoteTrack>, SourceError> {
        let page = self.ask("browse", json!({ "browseId": album.item }))?;
        let header = *all(&page, "musicResponsiveHeaderRenderer")
            .first()
            .ok_or(SourceError::NotFound)?;
        let title = text(&header["title"]).ok_or(SourceError::NotFound)?;
        let artist = text(&header["straplineTextOne"]).unwrap_or_else(|| UNKNOWN_ARTIST.into());
        let cover = cover_of(&header["thumbnail"]);
        let shelf = all(&page, "musicShelfRenderer");
        let rows = shelf
            .first()
            .map(|s| all(s, "musicResponsiveListItemRenderer"))
            .unwrap_or_default();
        let playlist = rows.iter().find_map(|r| {
            all(column(r, 0), "playlistId")
                .first()?
                .as_str()
                .filter(|p| p.starts_with("OLAK5uy_"))
        });
        // Sans cette liste, les clips se lisent quand même.
        let songs = playlist
            .and_then(|p| self.songs_of(p).ok())
            .unwrap_or_default();
        let same_length = songs.len() == rows.len();

        Ok(rows
            .iter()
            .enumerate()
            .filter_map(|(i, row)| {
                let name = text(column(row, 0))?;
                let song = if same_length {
                    songs.get(i)
                } else {
                    songs.iter().find(|s| s.title == name)
                };
                let length = &row["fixedColumns"][0]["musicResponsiveListItemFixedColumnRenderer"];
                let id = match song {
                    Some(s) => s.id.as_str(),
                    // Titre indisponible : pas d'identifiant.
                    None => row["playlistItemData"]["videoId"].as_str()?,
                };
                Some(RemoteTrack {
                    r#ref: self.reference(id),
                    title: name,
                    artist: text(column(row, 1)).unwrap_or_else(|| artist.clone()),
                    album: title.clone(),
                    album_id: Some(album.item.clone()),
                    track_number: text(&row["index"]).and_then(|n| n.parse().ok()),
                    duration: song
                        .and_then(|s| s.duration)
                        .or_else(|| clock(&text(&length["text"])?)),
                    size: None,
                    suffix: "m4a".into(),
                    cover: cover.clone(),
                })
            })
            .collect())
    }

    fn search(&self, q: &str) -> Result<SearchResults, SourceError> {
        if q.trim().is_empty() {
            return Ok(SearchResults {
                artists: Vec::new(),
                albums: Vec::new(),
                tracks: Vec::new(),
            });
        }
        // La page d'accueil d'abord : les trois recherches la liraient sinon chacune.
        self.session()?;
        let (songs, albums, artists) = std::thread::scope(|s| {
            let albums = s.spawn(|| self.search_rows(q, ALBUMS));
            let artists = s.spawn(|| self.search_rows(q, ARTISTS));
            let songs = self.search_rows(q, SONGS);
            let lost = |_| Err(SourceError::Server("recherche interrompue".into()));
            (
                songs,
                albums.join().unwrap_or_else(lost),
                artists.join().unwrap_or_else(lost),
            )
        });
        let (songs, albums, artists) = (songs?, albums?, artists?);
        const ROW: &str = "musicResponsiveListItemRenderer";
        Ok(SearchResults {
            artists: all(&artists, ROW)
                .into_iter()
                .filter_map(|r| {
                    let id = r["navigationEndpoint"]["browseEndpoint"]["browseId"].as_str()?;
                    Some(RemoteArtist {
                        r#ref: self.reference(id),
                        name: text(column(r, 0))?,
                        album_count: 0,
                    })
                })
                .collect(),
            albums: all(&albums, ROW)
                .into_iter()
                .filter_map(|r| {
                    self.album(
                        &r["navigationEndpoint"],
                        column(r, 0),
                        column(r, 1),
                        &r["thumbnail"],
                        None,
                    )
                })
                .collect(),
            tracks: all(&songs, ROW)
                .into_iter()
                .filter_map(|r| self.found_track(r))
                .collect(),
        })
    }

    fn cover(&self, cover: &str, size: u32) -> Result<Vec<u8>, SourceError> {
        if !is_image_host(cover) {
            return Err(SourceError::NotFound);
        }
        let mut bytes = Vec::new();
        self.agent
            .get(&sized(cover, size))
            .call()
            .map_err(failed)?
            .into_reader()
            .take(32 * 1024 * 1024)
            .read_to_end(&mut bytes)
            .map_err(|e| SourceError::Unreachable(read_detail(e.kind()).into()))?;
        Ok(bytes)
    }

    /// Écoute seule : l'app ne propose pas le téléchargement de cette source.
    fn download(
        &self,
        _: &RemoteRef,
        _: &mut dyn Write,
        _: &mut dyn FnMut(u64, Option<u64>) -> bool,
    ) -> Result<(), SourceError> {
        Err(SourceError::Plain(
            "YouTube Music : écoute en ligne seulement".into(),
        ))
    }

    fn open_stream(&self, track: &RemoteRef, from: u64) -> Result<StreamBody, SourceError> {
        let mut refusal = None;
        let mut passing = None;
        for player in &PLAYERS {
            let opened = self.audio(&track.item, player).and_then(|(url, total)| {
                let mut blocks = Blocks {
                    agent: self.agent.clone(),
                    player,
                    url,
                    at: from,
                    end: from,
                    total,
                    block: Box::new(std::io::empty()),
                };
                if from < total {
                    blocks.advance()?;
                }
                Ok(blocks)
            });
            match opened {
                Ok(blocks) => {
                    return Ok(StreamBody {
                        total: Some(blocks.total),
                        reader: Box::new(blocks),
                        ext: "m4a".into(),
                    })
                }
                Err(e @ SourceError::Plain(_)) => refusal = Some(e),
                Err(SourceError::NotFound) => {
                    passing = Some(SourceError::Server("HTTP 404".into()))
                }
                Err(e) => passing = Some(e),
            }
        }
        // Une panne passagère se retente ; un refus de tous les clients est définitif.
        Err(passing.or(refusal).unwrap_or(SourceError::NotFound))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::fake_http::{Fake, Reply};
    use domain::entities::source::SourceKind;

    fn client(fake: &Fake) -> YtMusicClient {
        fake.route("GET", "/", |_| {
            Reply::html(r#"{"INNERTUBE_CLIENT_VERSION":"1.2","VISITOR_DATA":"v\u003d"}"#)
        });
        let source = Source {
            id: SourceId::new(),
            kind: SourceKind::YouTubeMusic,
            name: "YouTube Music".into(),
            base_url: WEB.into(),
            user: String::new(),
            format: None,
        };
        YtMusicClient::with_hosts(&source, &fake.base, &fake.base, &fake.base)
    }

    fn runs(parts: &[Value]) -> Value {
        json!({ "runs": parts })
    }

    fn t(s: &str) -> Value {
        json!({ "text": s })
    }

    fn link(s: &str, id: &str, kind: &str) -> Value {
        json!({ "text": s, "navigationEndpoint": { "browseEndpoint": {
            "browseId": id,
            "browseEndpointContextSupportedConfigs": { "browseEndpointContextMusicConfig": {
                "pageType": format!("MUSIC_PAGE_TYPE_{kind}") } } } } })
    }

    fn cols(cols: &[Value]) -> Value {
        cols.iter()
            .map(|c| json!({ "musicResponsiveListItemFlexColumnRenderer": { "text": c } }))
            .collect()
    }

    fn thumb(name: &str) -> Value {
        json!({ "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [
            { "url": format!("https://x.googleusercontent.com/{name}=w60-h60-l90-rj") },
            { "url": format!("https://x.googleusercontent.com/{name}=w544-h544-l90-rj") } ] } } })
    }

    fn list(rows: Vec<Value>) -> Reply {
        let rows: Vec<_> = rows
            .into_iter()
            .map(|r| json!({ "musicResponsiveListItemRenderer": r }))
            .collect();
        Reply::json(json!({ "contents": rows }).to_string())
    }

    fn tile(title: &str, id: &str, subtitle: Value) -> Value {
        json!({ "musicTwoRowItemRenderer": {
            "title": runs(&[t(title)]),
            "subtitle": subtitle,
            "thumbnailRenderer": thumb(id),
            "navigationEndpoint": { "browseEndpoint": { "browseId": id } } } })
    }

    #[test]
    fn search_reads_songs_albums_and_artists() {
        let fake = Fake::start();
        fake.route("POST", "/youtubei/v1/search", |r| {
            if r.body.contains(SONGS) {
                list(vec![
                    json!({
                        "flexColumns": cols(&[
                            runs(&[t("One More Time")]),
                            runs(&[link("Daft Punk", "UC1", "ARTIST"), t(" et "), t("Romanthony"), t(" • "),
                                   link("Discovery", "MPREb_1", "ALBUM"), t(" • "), t("5:21")]),
                        ]),
                        "playlistItemData": { "videoId": "vid1" },
                        "thumbnail": thumb("c"),
                    }),
                    // Titre indisponible : ignoré.
                    json!({ "flexColumns": cols(&[runs(&[t("Perdu")]), runs(&[t("X")])]) }),
                ])
            } else if r.body.contains(ALBUMS) {
                list(vec![json!({
                    "flexColumns": cols(&[
                        runs(&[t("Discovery")]),
                        runs(&[t("Album"), t(" • "), link("Daft Punk", "UC1", "ARTIST"), t(" • "), t("2001")]),
                    ]),
                    "navigationEndpoint": { "browseEndpoint": { "browseId": "MPREb_1" } },
                    "thumbnail": thumb("d"),
                })])
            } else {
                list(vec![json!({
                    "flexColumns": cols(&[runs(&[t("Daft Punk")]), runs(&[t("Artiste")])]),
                    "navigationEndpoint": { "browseEndpoint": { "browseId": "UC1" } },
                })])
            }
        });
        let c = client(&fake);
        let r = c.search("daft punk").unwrap();
        assert_eq!(r.tracks.len(), 1);
        let song = &r.tracks[0];
        assert_eq!(song.r#ref.item, "vid1");
        assert_eq!(song.artist, "Daft Punk et Romanthony");
        assert_eq!(song.album, "Discovery");
        assert_eq!(song.album_id.as_deref(), Some("MPREb_1"));
        assert_eq!(song.duration, Some(Duration::from_secs(321)));
        assert_eq!(
            song.cover.as_deref(),
            Some("https://x.googleusercontent.com/c=w544-h544-l90-rj")
        );
        let album = &r.albums[0];
        assert_eq!(
            (album.artist.as_str(), album.year),
            ("Daft Punk", Some(2001))
        );
        assert_eq!(r.artists[0].r#ref.item, "UC1");
        // La page d'accueil n'est lue qu'une fois, son jeton est repris.
        let home = |f: &Fake| f.requests().iter().filter(|r| r.path == "/").count();
        c.search("encore").unwrap();
        assert_eq!(home(&fake), 1);
        assert!(fake.requests()[1].body.contains(r#""visitorData":"v=""#));
    }

    fn album_page(fake: &Fake) {
        fake.route("POST", "/youtubei/v1/browse", |_| {
            let row = |n: &str, title: &str, by: Value, clip: &str| {
                json!({ "musicResponsiveListItemRenderer": {
                    "flexColumns": cols(&[
                        runs(&[json!({ "text": title, "navigationEndpoint": { "watchEndpoint": {
                            "videoId": clip, "playlistId": "OLAK5uy_a" } } })]),
                        by,
                    ]),
                    "fixedColumns": [{ "musicResponsiveListItemFixedColumnRenderer": { "text": runs(&[t("4:44")]) } }],
                    "playlistItemData": { "videoId": clip },
                    "index": runs(&[t(n)]) } })
            };
            Reply::json(
                json!({
                    "header": { "musicResponsiveHeaderRenderer": {
                        "title": runs(&[t("Album A")]),
                        "straplineTextOne": runs(&[t("Artiste A")]),
                        "thumbnail": thumb("a") } },
                    "contents": { "musicShelfRenderer": { "contents": [
                        row("1", "Un", json!({}), "clip1"),
                        row("2", "Deux", runs(&[t("Invité")]), "clip2"),
                    ] } },
                })
                .to_string(),
            )
        });
    }

    #[test]
    fn album_tracks_are_the_songs_not_their_clips() {
        let fake = Fake::start();
        album_page(&fake);
        fake.route("POST", "/youtubei/v1/next", |r| {
            assert!(r.body.contains("OLAK5uy_a"));
            let v = |id: &str, title: &str| {
                json!({ "playlistPanelVideoRenderer": {
                    "videoId": id, "title": runs(&[t(title)]), "lengthText": runs(&[t("4:36")]) } })
            };
            Reply::json(json!([v("song1", "Un"), v("song2", "Deux")]).to_string())
        });
        let c = client(&fake);
        let tracks = c.album_tracks(&c.reference("MPREb_a")).unwrap();
        let ids: Vec<_> = tracks.iter().map(|t| t.r#ref.item.as_str()).collect();
        assert_eq!(ids, ["song1", "song2"]);
        assert_eq!(tracks[0].duration, Some(Duration::from_secs(276)));
        assert_eq!(tracks[0].artist, "Artiste A");
        assert_eq!(tracks[1].artist, "Invité");
        assert_eq!(tracks[1].track_number, Some(2));
        assert_eq!(tracks[1].album, "Album A");
        assert_eq!(tracks[1].album_id.as_deref(), Some("MPREb_a"));
    }

    #[test]
    fn album_tracks_fall_back_to_the_page() {
        let fake = Fake::start();
        album_page(&fake); // la liste des titres répond 404
        let c = client(&fake);
        let tracks = c.album_tracks(&c.reference("MPREb_a")).unwrap();
        assert_eq!(tracks[0].r#ref.item, "clip1");
        assert_eq!(tracks[0].duration, Some(Duration::from_secs(284)));
    }

    #[test]
    fn artist_albums_follow_the_full_lists_without_duplicates() {
        let fake = Fake::start();
        fake.route("POST", "/youtubei/v1/browse", |r| {
            if r.body.contains("MPADUC1") {
                return Reply::json(
                    json!([
                        tile("A", "MPREb_a", runs(&[t("Album"), t(" • "), t("2001")])),
                        tile("B", "MPREb_b", runs(&[t("Album"), t(" • "), t("1997")])),
                    ])
                    .to_string(),
                );
            }
            let shelf = |header: Value, tiles: Vec<Value>| {
                json!({ "musicCarouselShelfRenderer": { "header": header, "contents": tiles } })
            };
            Reply::json(
                json!({
                    "header": { "musicImmersiveHeaderRenderer": { "title": runs(&[t("Duo")]) } },
                    "contents": [
                        shelf(json!({ "browseEndpoint": { "browseId": "MPADUC1", "params": "p" } }),
                              vec![tile("A", "MPREb_a", runs(&[t("2001")]))]),
                        shelf(json!({}), vec![tile("S", "MPREb_s", runs(&[t("2003")])),
                                              tile("B", "MPREb_b", runs(&[t("1997")]))]),
                        shelf(json!({}), vec![tile("Playlist", "VLRD", runs(&[t("YouTube")]))]),
                    ],
                })
                .to_string(),
            )
        });
        let c = client(&fake);
        let albums = c.artist_albums(&c.reference("UC1")).unwrap();
        let ids: Vec<_> = albums.iter().map(|a| a.r#ref.item.as_str()).collect();
        assert_eq!(ids, ["MPREb_a", "MPREb_b", "MPREb_s"]);
        assert!(albums.iter().all(|a| a.artist == "Duo"), "{albums:?}");
        assert_eq!(albums[2].year, Some(2003));
    }

    /// `size` octets par client ; `refuse(client, début du bloc)` répond 403.
    fn audio(fake: &Fake, size: usize, refuse: fn(&str, usize) -> bool) -> Vec<u8> {
        let data: Vec<u8> = (0..size).map(|i| (i / 7) as u8).collect();
        let base = fake.base.clone();
        fake.route("POST", "/youtubei/v1/player", move |r| {
            let name = if r.body.contains("VISIONOS") { "vision" } else { "ios" };
            Reply::json(
                json!({
                    "playabilityStatus": { "status": "OK" },
                    "streamingData": { "adaptiveFormats": [
                        { "itag": 251, "url": "opus", "contentLength": "1" },
                        { "itag": 140, "url": format!("{base}/{name}"), "contentLength": size.to_string() },
                    ] },
                })
                .to_string(),
            )
        });
        for name in ["vision", "ios"] {
            let data = data.clone();
            fake.route("GET", &format!("/{name}"), move |r| {
                let range = r.range.as_deref().unwrap().strip_prefix("bytes=").unwrap();
                let (a, b) = range.split_once('-').unwrap();
                let (a, b): (usize, usize) = (a.parse().unwrap(), b.parse().unwrap());
                if refuse(name, a) {
                    return Reply::status(403, "");
                }
                Reply::bytes("audio/mp4", data[a..=b].to_vec()).with_status(206)
            });
        }
        data
    }

    #[test]
    fn a_stream_is_read_block_by_block_from_any_byte() {
        let fake = Fake::start();
        let data = audio(&fake, 2_500_000, |_, _| false);
        let c = client(&fake);
        for from in [0, 1_500_000, data.len()] {
            let mut body = c.open_stream(&c.reference("v"), from as u64).unwrap();
            assert_eq!((body.total, body.ext.as_str()), (Some(2_500_000), "m4a"));
            let mut got = Vec::new();
            body.reader.read_to_end(&mut got).unwrap();
            assert!(got == data[from..], "depuis {from}");
        }
        let blocks = fake.requests().iter().filter(|r| r.range.is_some()).count();
        assert_eq!(blocks, 3 + 1);
    }

    #[test]
    fn a_file_cut_after_1_mib_goes_on_with_the_other_client() {
        let fake = Fake::start();
        let data = audio(&fake, 2_500_000, |name, at| name == "vision" && at > 0);
        let c = client(&fake);
        let mut got = Vec::new();
        let mut first = c.open_stream(&c.reference("v"), 0).unwrap();
        assert!(first.reader.read_to_end(&mut got).is_err());
        assert_eq!(got.len() as u64, BLOCK);
        // Ce que fait le cache après une coupure.
        let mut next = c.open_stream(&c.reference("v"), BLOCK).unwrap();
        next.reader.read_to_end(&mut got).unwrap();
        assert!(got == data);
    }

    #[test]
    fn refusals_are_final_but_failures_are_not() {
        let fake = Fake::start();
        fake.route("POST", "/youtubei/v1/player", |_| {
            Reply::json(r#"{"playabilityStatus":{"status":"UNPLAYABLE","reason":"Indisponible"}}"#)
        });
        let c = client(&fake);
        let open = || c.open_stream(&c.reference("v"), 0).err().unwrap();
        assert_eq!(
            open(),
            SourceError::Plain("refusé par YouTube (Indisponible)".into())
        );
        audio(&fake, 10, |_, _| true);
        assert_eq!(open(), SourceError::Server("HTTP 403".into()));
    }

    #[test]
    fn covers_come_only_from_google_at_the_asked_size() {
        assert_eq!(
            sized("https://a/b=w60-h60-l90-rj", 320),
            "https://a/b=w320-h320-l90-rj"
        );
        assert_eq!(
            sized("https://i.ytimg.com/vi/x/hq.jpg?sqp=-o", 320),
            "https://i.ytimg.com/vi/x/hq.jpg?sqp=-o"
        );
        assert!(is_image_host("https://yt3.googleusercontent.com/x"));
        for bad in [
            "http://yt3.googleusercontent.com/x",
            "https://evilytimg.com/x",
            "https://a.b/ytimg.com",
            "x",
        ] {
            assert!(!is_image_host(bad), "{bad}");
        }
    }
}
