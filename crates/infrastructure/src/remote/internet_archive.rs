//! Source Internet Archive : API publique sans clé. Un élément (item) est un album, ses
//! fichiers audio originaux sont les titres.

use super::subsonic::{copy_with_progress, host_of, read_detail, transport_detail};
use application::ports::music_source_port::{MusicSourcePort, StreamBody};
use domain::entities::source::{
    RemoteAlbum, RemoteArtist, RemoteRef, RemoteTrack, SearchResults, Source, SourceId,
};
use domain::errors::SourceError;
use serde::Deserialize;
use std::io::{Read, Write};
use std::time::Duration;

const BASE: &str = "https://archive.org";
const BOUND: &str = "mediatype:audio AND collection:(netlabels OR etree)";
const UNKNOWN_ARTIST: &str = "Artiste inconnu";
const AUDIO_FORMATS: [&str; 7] = [
    "VBR MP3",
    "MP3",
    "Flac",
    "Ogg Vorbis",
    "Apple Lossless Audio",
    "WAVE",
    "24bit Flac",
];

/// (clé, libellé), `original` d'abord (défaut).
pub const FORMATS: [(&str, &str); 2] = [("original", "Original"), ("mp3", "MP3")];

#[derive(Debug)]
pub struct ArchiveClient {
    source: SourceId,
    base: String,
    format: String,
    agent: ureq::Agent,
}

impl ArchiveClient {
    pub fn new(source: &Source) -> Self {
        Self::with_base(source, BASE)
    }

    /// Une seule base pour la recherche, les métadonnées, les fichiers et les pochettes.
    pub fn with_base(source: &Source, base: &str) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(Duration::from_secs(30))
            .user_agent("listeningUnicorns")
            .build();
        Self {
            source: source.id.clone(),
            base: base.trim_end_matches('/').to_string(),
            format: source
                .format
                .clone()
                .unwrap_or_else(|| "original".to_string()),
            agent,
        }
    }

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

    fn get_json<T: for<'de> Deserialize<'de>>(&self, req: ureq::Request) -> Result<T, SourceError> {
        let text = self
            .send(req)?
            .into_string()
            .map_err(|_| SourceError::Server("réponse illisible".into()))?;
        parse_json(&text)
    }

    /// Recherche bornée ; `extra` s'ajoute avec `AND`.
    fn search_docs(
        &self,
        extra: Option<&str>,
        sort: Option<&str>,
        rows: u32,
    ) -> Result<Vec<Doc>, SourceError> {
        let q = match extra {
            Some(e) => format!("{BOUND} AND {e}"),
            None => BOUND.to_string(),
        };
        let mut req = self
            .agent
            .get(&format!("{}/advancedsearch.php", self.base))
            .query("q", &q)
            .query("rows", &rows.to_string())
            .query("output", "json");
        for f in ["identifier", "title", "creator", "year", "date"] {
            req = req.query("fl[]", f);
        }
        if let Some(s) = sort {
            req = req.query("sort[]", s);
        }
        Ok(self.get_json::<SearchReply>(req)?.response.docs)
    }

    fn albums_of(&self, docs: Vec<Doc>) -> Vec<RemoteAlbum> {
        docs.into_iter()
            .map(|d| to_album(&self.source, d))
            .collect()
    }

    fn metadata(&self, identifier: &str) -> Result<Metadata, SourceError> {
        let req = self
            .agent
            .get(&format!("{}/metadata/{}", self.base, encode(identifier)));
        let m: Metadata = self.get_json(req)?;
        if m.files.is_empty() && m.metadata.is_none() {
            return Err(SourceError::NotFound);
        }
        Ok(m)
    }

    /// Fichier original d'un titre et son dérivé MP3, d'après les métadonnées de l'élément.
    fn files_of(&self, track: &RemoteRef) -> Result<(String, File, Option<File>), SourceError> {
        let (id, name) = track.item.split_once('/').ok_or(SourceError::NotFound)?;
        let meta = self.metadata(id)?;
        let original = meta
            .files
            .iter()
            .find(|f| f.name == name)
            .cloned()
            .ok_or(SourceError::NotFound)?;
        let mp3 = meta.files.iter().find(|f| is_mp3_of(f, name)).cloned();
        Ok((id.to_string(), original, mp3))
    }

    fn fetch(&self, id: &str, file: &str, from: u64) -> Result<ureq::Response, SourceError> {
        let mut req = self.agent.get(&format!(
            "{}/download/{}/{}",
            self.base,
            encode(id),
            encode_path(file)
        ));
        if from > 0 {
            req = req.set("Range", &format!("bytes={from}-"));
        }
        let resp = self.send(req)?;
        if from > 0 && resp.status() != 206 {
            return Err(SourceError::Server("reprise refusée".into()));
        }
        Ok(resp)
    }
}

// ---- Analyse ----

/// Analyse un JSON ; les caractères de contrôle bruts (refusés par serde_json) sont
/// remplacés par une espace en cas d'échec.
fn parse_json<T: for<'de> Deserialize<'de>>(text: &str) -> Result<T, SourceError> {
    let attempt = |s: &str| T::deserialize(&mut serde_json::Deserializer::from_str(s));
    attempt(text)
        .or_else(|_| {
            let cleaned: String = text
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect();
            attempt(&cleaned)
        })
        .map_err(|_| SourceError::Server("réponse invalide".into()))
}

/// Chaîne, nombre, liste ou absent : tout champ texte d'Internet Archive.
#[derive(Deserialize, Clone, Default)]
#[serde(untagged)]
enum Text {
    #[default]
    Null,
    S(String),
    N(f64),
    L(Vec<Text>),
}

impl Text {
    /// Le texte, ou le premier élément d'une liste ; `None` si vide.
    fn first(&self) -> Option<String> {
        let s = match self {
            Text::Null => return None,
            Text::S(s) => s.trim().to_string(),
            Text::N(n) if n.fract() == 0.0 => format!("{}", *n as i64),
            Text::N(n) => n.to_string(),
            Text::L(l) => return l.iter().find_map(Text::first),
        };
        (!s.is_empty()).then_some(s)
    }
}

#[derive(Deserialize)]
struct SearchReply {
    response: SearchResponse,
}

#[derive(Deserialize)]
struct SearchResponse {
    #[serde(default)]
    docs: Vec<Doc>,
}

#[derive(Deserialize)]
struct Doc {
    identifier: String,
    #[serde(default)]
    title: Text,
    #[serde(default)]
    creator: Text,
    #[serde(default)]
    year: Text,
    #[serde(default)]
    date: Text,
}

#[derive(Deserialize)]
struct Metadata {
    metadata: Option<ItemMeta>,
    #[serde(default)]
    files: Vec<File>,
}

#[derive(Deserialize, Default)]
struct ItemMeta {
    #[serde(default)]
    title: Text,
    #[serde(default)]
    creator: Text,
}

#[derive(Deserialize, Clone)]
struct File {
    name: String,
    #[serde(default)]
    format: Text,
    #[serde(default)]
    source: Text,
    #[serde(default)]
    title: Text,
    #[serde(default)]
    track: Text,
    #[serde(default)]
    length: Text,
    #[serde(default)]
    size: Text,
    #[serde(default)]
    original: Text,
    #[serde(default)]
    creator: Text,
    #[serde(default)]
    album: Text,
}

fn is_mp3_of(f: &File, original: &str) -> bool {
    f.source.first().as_deref() == Some("derivative")
        && f.format.first().as_deref() == Some("VBR MP3")
        && f.original.first().as_deref() == Some(original)
}

fn year_of(year: &Text, date: &Text) -> Option<u32> {
    [year, date]
        .iter()
        .filter_map(|t| t.first())
        .find_map(|s| s.get(..4).and_then(|y| y.parse::<u32>().ok()))
        .filter(|y| *y > 0)
}

fn to_album(source: &SourceId, d: Doc) -> RemoteAlbum {
    RemoteAlbum {
        r#ref: RemoteRef {
            source: source.clone(),
            item: d.identifier.clone(),
        },
        title: d.title.first().unwrap_or_else(|| d.identifier.clone()),
        artist: d.creator.first().unwrap_or_else(|| UNKNOWN_ARTIST.into()),
        year: year_of(&d.year, &d.date),
        cover: Some(d.identifier),
        track_count: 0,
    }
}

/// Durée en secondes (« 7266.58 ») ou « m:ss » / « h:mm:ss ».
fn parse_duration(s: &str) -> Option<Duration> {
    let s = s.trim();
    if s.contains(':') {
        let mut secs = 0.0f64;
        for part in s.split(':') {
            secs = secs * 60.0 + part.trim().parse::<f64>().ok()?;
        }
        return (secs.is_finite() && secs >= 0.0)
            .then(|| Duration::try_from_secs_f64(secs).ok())
            .flatten();
    }
    let v: f64 = s.parse().ok()?;
    (v.is_finite() && v >= 0.0)
        .then(|| Duration::try_from_secs_f64(v).ok())
        .flatten()
}

fn parse_number(s: &str) -> Option<u32> {
    s.split('/').next()?.trim().parse().ok()
}

fn extension(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default()
}

fn stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(s, _)| s)
}

/// Préfixe d'un `\` les caractères spéciaux de Lucene.
fn escape_query(q: &str) -> String {
    let mut out = String::with_capacity(q.len());
    for c in q.chars() {
        if "+-&|!(){}[]^\"~*?:\\/".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Encodage d'un segment de chemin.
fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Encodage d'un chemin : chaque segment séparément, les `/` sont conservés.
fn encode_path(s: &str) -> String {
    s.split('/').map(encode).collect::<Vec<_>>().join("/")
}

fn total_from_range(value: &str) -> Option<u64> {
    value.rsplit_once('/')?.1.trim().parse().ok()
}

impl MusicSourcePort for ArchiveClient {
    fn ping(&self) -> Result<(), SourceError> {
        self.search_docs(None, None, 1).map(|_| ())
    }

    fn artists(&self) -> Result<Vec<RemoteArtist>, SourceError> {
        Ok(Vec::new())
    }

    fn featured(&self) -> Result<Vec<RemoteAlbum>, SourceError> {
        let docs = self.search_docs(None, Some("downloads desc"), 50)?;
        Ok(self.albums_of(docs))
    }

    fn artist_albums(&self, artist: &RemoteRef) -> Result<Vec<RemoteAlbum>, SourceError> {
        let extra = format!("creator:\"{}\"", escape_query(&artist.item));
        let docs = self.search_docs(Some(&extra), None, 100)?;
        Ok(self.albums_of(docs))
    }

    fn album_tracks(&self, album: &RemoteRef) -> Result<Vec<RemoteTrack>, SourceError> {
        let meta = self.metadata(&album.item)?;
        let item = meta.metadata.unwrap_or_default();
        let album_title = item.title.first().unwrap_or_else(|| album.item.clone());
        let item_artist = item.creator.first();
        let mut tracks: Vec<(Option<u32>, RemoteTrack)> = meta
            .files
            .iter()
            .filter(|f| {
                f.source.first().as_deref() == Some("original")
                    && f.format
                        .first()
                        .is_some_and(|fm| AUDIO_FORMATS.contains(&fm.as_str()))
            })
            .map(|f| {
                // Le fichier que `download()` récupérera : l'original, sauf
                // format « mp3 » avec un dérivé disponible.
                let served = if self.format == "mp3" {
                    meta.files
                        .iter()
                        .find(|d| is_mp3_of(d, &f.name))
                        .unwrap_or(f)
                } else {
                    f
                };
                let number = f.track.first().and_then(|t| parse_number(&t));
                let track = RemoteTrack {
                    r#ref: RemoteRef {
                        source: self.source.clone(),
                        item: format!("{}/{}", album.item, f.name),
                    },
                    title: f.title.first().unwrap_or_else(|| stem(&f.name).to_string()),
                    artist: f
                        .creator
                        .first()
                        .or_else(|| item_artist.clone())
                        .unwrap_or_else(|| UNKNOWN_ARTIST.into()),
                    album: f.album.first().unwrap_or_else(|| album_title.clone()),
                    album_id: Some(album.item.clone()),
                    track_number: number,
                    duration: f.length.first().and_then(|l| parse_duration(&l)),
                    size: served.size.first().and_then(|s| s.parse().ok()),
                    suffix: extension(&served.name),
                    cover: Some(album.item.clone()),
                };
                (number, track)
            })
            .collect();
        tracks.sort_by(|(na, a), (nb, b)| {
            na.unwrap_or(u32::MAX)
                .cmp(&nb.unwrap_or(u32::MAX))
                .then_with(|| a.r#ref.item.cmp(&b.r#ref.item))
        });
        Ok(tracks.into_iter().map(|(_, t)| t).collect())
    }

    fn search(&self, q: &str) -> Result<SearchResults, SourceError> {
        if q.trim().is_empty() {
            return Ok(SearchResults {
                artists: Vec::new(),
                albums: Vec::new(),
                tracks: Vec::new(),
            });
        }
        let extra = format!("({})", escape_query(q));
        let docs = self.search_docs(Some(&extra), None, 50)?;
        let mut artists: Vec<RemoteArtist> = Vec::new();
        for d in &docs {
            let name = d.creator.first().unwrap_or_else(|| UNKNOWN_ARTIST.into());
            match artists.iter_mut().find(|a| a.name == name) {
                Some(a) => a.album_count += 1,
                None => artists.push(RemoteArtist {
                    r#ref: RemoteRef {
                        source: self.source.clone(),
                        item: name.clone(),
                    },
                    name,
                    album_count: 1,
                }),
            }
        }
        Ok(SearchResults {
            artists,
            albums: self.albums_of(docs),
            tracks: Vec::new(),
        })
    }

    fn open_stream(&self, track: &RemoteRef, from: u64) -> Result<StreamBody, SourceError> {
        let (id, original, mp3) = self.files_of(track)?;
        let served = mp3.unwrap_or(original);
        let resp = self.fetch(&id, &served.name, from)?;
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
            ext: extension(&served.name),
        })
    }

    fn cover(&self, cover: &str, _size: u32) -> Result<Vec<u8>, SourceError> {
        let req = self
            .agent
            .get(&format!("{}/services/img/{}", self.base, encode(cover)));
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
        let (id, original, mp3) = self.files_of(track)?;
        let served = if self.format == "mp3" {
            mp3.unwrap_or(original)
        } else {
            original
        };
        let resp = self.fetch(&id, &served.name, 0)?;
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
    use domain::entities::source::SourceKind;

    fn client(fake: &Fake, format: Option<&str>) -> ArchiveClient {
        let source = Source {
            id: SourceId::new(),
            kind: SourceKind::InternetArchive,
            name: "Internet Archive".into(),
            base_url: String::new(),
            user: String::new(),
            format: format.map(String::from),
        };
        ArchiveClient::with_base(&source, &fake.base)
    }

    fn rref(c: &ArchiveClient, item: &str) -> RemoteRef {
        RemoteRef {
            source: c.source.clone(),
            item: item.into(),
        }
    }

    /// Décode une chaîne de requête (`+` et `%XX`).
    fn decode(q: &str) -> String {
        let b = q.as_bytes();
        let mut out = Vec::new();
        let mut i = 0;
        while i < b.len() {
            match b[i] {
                b'+' => out.push(b' '),
                b'%' if i + 2 < b.len() => {
                    out.push(u8::from_str_radix(&q[i + 1..i + 3], 16).unwrap());
                    i += 2;
                }
                c => out.push(c),
            }
            i += 1;
        }
        String::from_utf8(out).unwrap()
    }

    fn docs(json: &str) -> Reply {
        Reply::json(format!(r#"{{"response":{{"numFound":3,"docs":{json}}}}}"#))
    }

    #[test]
    fn featured_is_bounded_and_sorted() {
        let fake = Fake::start();
        fake.route("GET", "/advancedsearch.php", |_| {
            docs(r#"[{"identifier":"a1","title":"Un","creator":"A","year":"2005"}]"#)
        });
        let albums = client(&fake, None).featured().unwrap();
        let q = decode(&fake.requests()[0].query);
        assert!(q.contains("mediatype:audio AND collection:(netlabels OR etree)"));
        assert!(q.contains("downloads desc"));
        assert!(q.contains("rows=50"));
        assert_eq!(albums[0].r#ref.item, "a1");
        assert_eq!(albums[0].year, Some(2005));
        assert_eq!(albums[0].cover.as_deref(), Some("a1"));
    }

    #[test]
    fn search_escapes_and_lists_creators() {
        let fake = Fake::start();
        fake.route("GET", "/advancedsearch.php", |_| {
            docs(
                r#"[{"identifier":"a","title":"T1","creator":"A"},
                    {"identifier":"b","title":"T2","creator":["B","C"]},
                    {"identifier":"c","title":"T3"}]"#,
            )
        });
        let r = client(&fake, None).search("AC/DC: live").unwrap();
        let q = decode(&fake.requests()[0].query);
        assert!(q.contains(r"AND (AC\/DC\: live)"), "{q}");
        let names: Vec<_> = r
            .artists
            .iter()
            .map(|a| (a.name.as_str(), a.album_count))
            .collect();
        assert_eq!(names, [("A", 1), ("B", 1), ("Artiste inconnu", 1)]);
        assert_eq!(r.albums.len(), 3);
        assert!(r.tracks.is_empty());
    }

    #[test]
    fn control_chars_in_json_are_tolerated() {
        let fake = Fake::start();
        fake.route("GET", "/advancedsearch.php", |_| {
            docs("[{\"identifier\":\"a\",\"title\":\"Bi\u{7}p\",\"creator\":\"A\"}]")
        });
        let albums = client(&fake, None).featured().unwrap();
        assert_eq!(albums.len(), 1);
        assert_eq!(albums[0].title, "Bi p");
    }

    const META: &str = r#"{"metadata":{"title":"Concert","creator":["Zed","Y"]},"files":[
      {"name":"b.flac","format":"Flac","source":"original","title":"Deux","track":"2/10","length":"7266.58","size":"1000"},
      {"name":"a.mp3","format":"VBR MP3","source":"original","track":"10","length":"4:05","creator":"Solo"},
      {"name":"b.ogg","format":"Ogg Vorbis","source":"derivative","original":"b.flac"},
      {"name":"cover.png","format":"PNG","source":"original"},
      {"name":"x_meta.xml","format":"Metadata","source":"metadata"}]}"#;

    #[test]
    fn album_tracks_keep_originals_only() {
        let fake = Fake::start();
        fake.route("GET", "/metadata/conc", |_| Reply::json(META));
        let c = client(&fake, None);
        let t = c.album_tracks(&rref(&c, "conc")).unwrap();
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].r#ref.item, "conc/b.flac");
        assert_eq!(t[0].title, "Deux");
        assert_eq!(t[0].track_number, Some(2));
        assert_eq!(t[0].duration, Some(Duration::from_secs_f64(7266.58)));
        assert_eq!(t[0].artist, "Zed");
        assert_eq!(t[0].size, Some(1000));
        assert_eq!(t[1].r#ref.item, "conc/a.mp3");
        assert_eq!(t[1].title, "a");
        assert_eq!(t[1].track_number, Some(10));
        assert_eq!(t[1].duration, Some(Duration::from_secs(245)));
        assert_eq!(t[1].artist, "Solo");
        assert_eq!(t[1].album, "Concert");
    }

    const MP3_META: &str = r#"{"metadata":{"title":"T"},"files":[
      {"name":"track01.flac","format":"Flac","source":"original"},
      {"name":"track01.mp3","format":"VBR MP3","source":"derivative","original":"track01.flac"}]}"#;

    #[test]
    fn stream_prefers_mp3_derivative() {
        let fake = Fake::start();
        fake.route("GET", "/metadata/id1", |_| Reply::json(MP3_META));
        fake.route("GET", "/download/id1/track01.mp3", |_| {
            Reply::bytes("audio/mpeg", b"mp3data".to_vec())
        });
        let c = client(&fake, None);
        let mut s = c.open_stream(&rref(&c, "id1/track01.flac"), 0).unwrap();
        assert_eq!(s.ext, "mp3");
        let mut buf = Vec::new();
        s.reader.read_to_end(&mut buf).unwrap();
        assert_eq!(buf, b"mp3data");
        assert!(
            fake.requests()
                .iter()
                .any(|r| r.path == "/download/id1/track01.mp3")
        );
    }

    #[test]
    fn stream_with_offset_requires_partial_content() {
        let fake = Fake::start();
        fake.route("GET", "/metadata/id1", |_| Reply::json(MP3_META));
        fake.route("GET", "/download/id1/track01.mp3", |_| {
            Reply::bytes("audio/mpeg", b"mp3data".to_vec())
        });
        let c = client(&fake, None);
        assert!(c.open_stream(&rref(&c, "id1/track01.flac"), 3).is_err());
        assert_eq!(
            fake.requests().last().unwrap().range.as_deref(),
            Some("bytes=3-")
        );
    }

    #[test]
    fn download_original_by_default() {
        let fake = Fake::start();
        fake.route("GET", "/metadata/id1", |_| Reply::json(MP3_META));
        fake.route("GET", "/download/id1/track01.flac", |_| {
            Reply::bytes("audio/flac", b"flacdata".to_vec())
        });
        let c = client(&fake, None);
        let mut out = Vec::new();
        c.download(&rref(&c, "id1/track01.flac"), &mut out, &mut |_, _| true)
            .unwrap();
        assert_eq!(out, b"flacdata");
        assert!(
            fake.requests()
                .iter()
                .any(|r| r.path == "/download/id1/track01.flac")
        );
    }

    #[test]
    fn download_mp3_format_uses_derivative() {
        let fake = Fake::start();
        fake.route("GET", "/metadata/id1", |_| Reply::json(MP3_META));
        fake.route("GET", "/download/id1/track01.mp3", |_| {
            Reply::bytes("audio/mpeg", b"mp3data".to_vec())
        });
        let c = client(&fake, Some("mp3"));
        let mut out = Vec::new();
        c.download(&rref(&c, "id1/track01.flac"), &mut out, &mut |_, _| true)
            .unwrap();
        assert_eq!(out, b"mp3data");
    }

    #[test]
    fn file_names_are_url_encoded() {
        let fake = Fake::start();
        fake.route("GET", "/metadata/id1", |_| {
            Reply::json(
                r#"{"metadata":{},"files":[{"name":"01 Ça va.mp3","format":"VBR MP3","source":"original"}]}"#,
            )
        });
        fake.route("GET", "/download/id1/01%20%C3%87a%20va.mp3", |_| {
            Reply::bytes("audio/mpeg", b"x".to_vec())
        });
        let c = client(&fake, None);
        let s = c.open_stream(&rref(&c, "id1/01 Ça va.mp3"), 0).unwrap();
        assert_eq!(s.ext, "mp3");
    }

    #[test]
    fn subfolder_file_names_keep_slashes() {
        let fake = Fake::start();
        fake.route("GET", "/metadata/id1", |_| {
            Reply::json(
                r#"{"metadata":{},"files":[{"name":"disc 1/01.flac","format":"Flac","source":"original"}]}"#,
            )
        });
        fake.route("GET", "/download/id1/disc%201/01.flac", |_| {
            Reply::bytes("audio/flac", b"x".to_vec())
        });
        let c = client(&fake, None);
        let s = c.open_stream(&rref(&c, "id1/disc 1/01.flac"), 0).unwrap();
        assert_eq!(s.ext, "flac");
    }

    #[test]
    fn suffix_follows_the_file_download_fetches() {
        let fake = Fake::start();
        fake.route("GET", "/metadata/id1", |_| Reply::json(MP3_META));
        let c = client(&fake, None);
        let t = c.album_tracks(&rref(&c, "id1")).unwrap();
        assert_eq!(t[0].suffix, "flac");
        let c = client(&fake, Some("mp3"));
        let t = c.album_tracks(&rref(&c, "id1")).unwrap();
        assert_eq!(t[0].suffix, "mp3");
    }

    #[test]
    fn artist_albums_search_by_creator() {
        let fake = Fake::start();
        fake.route("GET", "/advancedsearch.php", |_| docs("[]"));
        let c = client(&fake, None);
        c.artist_albums(&rref(&c, "Le \"Duo\"")).unwrap();
        let q = decode(&fake.requests()[0].query);
        assert!(q.contains(r#"AND creator:"Le \"Duo\"""#), "{q}");
    }

    #[test]
    fn duration_formats() {
        assert_eq!(parse_duration("1:02:03"), Some(Duration::from_secs(3723)));
        assert_eq!(parse_duration("abc"), None);
        assert_eq!(parse_duration("1e300"), None);
        assert_eq!(parse_duration("99999999999999999999"), None);
        assert_eq!(parse_duration("1e300:00"), None);
    }

    #[test]
    fn empty_search_makes_no_request() {
        let fake = Fake::start();
        let r = client(&fake, None).search("  ").unwrap();
        assert!(r.albums.is_empty() && r.artists.is_empty());
        assert_eq!(fake.hits(), 0);
    }

    #[test]
    fn album_tracks_report_mp3_derivative_suffix_and_size() {
        let fake = Fake::start();
        fake.route("GET", "/metadata/id1", |_| {
            Reply::json(
                r#"{"metadata":{},"files":[
                {"name":"t.flac","format":"Flac","source":"original","size":"900"},
                {"name":"t.mp3","format":"VBR MP3","source":"derivative","original":"t.flac","size":"123"}]}"#,
            )
        });
        // The default format downloads the original.
        let c = client(&fake, None);
        let t = c.album_tracks(&rref(&c, "id1")).unwrap();
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].suffix, "flac");
        assert_eq!(t[0].size, Some(900));
        let c = client(&fake, Some("mp3"));
        let t = c.album_tracks(&rref(&c, "id1")).unwrap();
        assert_eq!(t[0].suffix, "mp3");
        assert_eq!(t[0].size, Some(123));
    }
}
