//! Serveur HTTP du cast : routes du récepteur et service des médias (avec `Range`).

use application::ports::cast_port::CastReceiverPort;
use domain::entities::cast::{CastControl, CastMedia, PairRequest};
use rand::RngCore;
use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

/// Nombre maximal de médias servis : le courant et le suivant.
const MAX_SHARED: usize = 2;
/// Requêtes simultanées au plus ; au-delà : `503`.
const MAX_IN_FLIGHT: usize = 32;
/// Taille maximale d'un corps JSON reçu.
const MAX_BODY: u64 = 64 * 1024;

/// Un titre partagé : le jeton, le fichier audio et sa pochette éventuelle.
type Shared = (String, PathBuf, Option<PathBuf>);

/// Table des fichiers partagés, indexés par jeton aléatoire de 128 bits.
#[derive(Clone, Default)]
pub struct MediaShare {
    entries: Arc<Mutex<VecDeque<Shared>>>,
}

impl MediaShare {
    pub fn new() -> Self {
        Self::default()
    }

    /// Partage un fichier et renvoie son jeton ; le plus ancien est retiré au-delà de deux.
    pub fn share(&self, path: PathBuf, cover: Option<PathBuf>) -> String {
        let mut raw = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut raw);
        let token: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        let mut e = self.entries.lock().unwrap();
        e.push_back((token.clone(), path, cover));
        while e.len() > MAX_SHARED {
            e.pop_front();
        }
        token
    }

    pub fn clear(&self) {
        self.entries.lock().unwrap().clear();
    }

    /// Ne partage plus le fichier de ce jeton ; les autres restent.
    pub fn remove(&self, token: &str) {
        self.entries.lock().unwrap().retain(|(t, _, _)| t != token);
    }

    fn lookup(&self, token: &str) -> Option<(PathBuf, Option<PathBuf>)> {
        self.entries
            .lock()
            .unwrap()
            .iter()
            .find(|(t, _, _)| t == token)
            .map(|(_, p, c)| (p.clone(), c.clone()))
    }
}

pub struct CastServer {
    server: Arc<Server>,
    port: u16,
}

impl CastServer {
    pub fn start(receiver: Arc<dyn CastReceiverPort>, media: MediaShare) -> io::Result<CastServer> {
        Self::start_with_limit(receiver, media, MAX_IN_FLIGHT)
    }

    fn start_with_limit(
        receiver: Arc<dyn CastReceiverPort>,
        media: MediaShare,
        max_in_flight: usize,
    ) -> io::Result<CastServer> {
        let server = Arc::new(Server::http("0.0.0.0:0").map_err(io::Error::other)?);
        let port = server
            .server_addr()
            .to_ip()
            .map(|a| a.port())
            .ok_or_else(|| io::Error::other("adresse d'écoute inconnue"))?;
        let s = server.clone();
        let in_flight = Arc::new(AtomicUsize::new(0));
        let pair_busy = Arc::new(AtomicBool::new(false));
        std::thread::spawn(move || {
            for req in s.incoming_requests() {
                let taken = in_flight.fetch_add(1, Ordering::SeqCst);
                let slot = SlotGuard(in_flight.clone());
                if taken >= max_in_flight {
                    let _ = text(req, 503, "trop de requêtes");
                    continue;
                }
                let (r, m, b) = (receiver.clone(), media.clone(), pair_busy.clone());
                std::thread::spawn(move || {
                    let _slot = slot;
                    let _ = handle(req, r.as_ref(), &m, &b);
                });
            }
        });
        Ok(CastServer { server, port })
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for CastServer {
    fn drop(&mut self) {
        self.server.unblock();
    }
}

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).unwrap()
}

fn text(req: Request, code: u16, body: &str) -> io::Result<()> {
    req.respond(Response::from_string(body).with_status_code(code))
}

fn json<T: serde::Serialize>(req: Request, code: u16, v: &T) -> io::Result<()> {
    let body = serde_json::to_string(v).unwrap_or_else(|_| "{}".into());
    req.respond(
        Response::from_string(body)
            .with_status_code(code)
            .with_header(header("Content-Type", "application/json")),
    )
}

fn bearer(req: &Request) -> Option<String> {
    req.headers()
        .iter()
        .find(|h| h.field.equiv("Authorization"))
        .and_then(|h| h.value.as_str().strip_prefix("Bearer "))
        .map(|t| t.trim().to_string())
}

/// Lit un corps JSON de 64 Kio au plus ; `Err(code)` : 413 trop gros, 400 illisible.
fn read_json<T: serde::de::DeserializeOwned>(req: &mut Request) -> Result<T, u16> {
    if req.body_length().is_some_and(|n| n as u64 > MAX_BODY) {
        return Err(413);
    }
    let mut body = String::new();
    req.as_reader()
        .take(MAX_BODY + 1)
        .read_to_string(&mut body)
        .map_err(|_| 400u16)?;
    if body.len() as u64 > MAX_BODY {
        return Err(413);
    }
    serde_json::from_str(&body).map_err(|_| 400)
}

fn bad_body(req: Request, code: u16) -> io::Result<()> {
    text(
        req,
        code,
        if code == 413 {
            "payload too large"
        } else {
            "bad request"
        },
    )
}

/// Libère un créneau de requête en cours, même si le traitement panique.
struct SlotGuard(Arc<AtomicUsize>);

impl Drop for SlotGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Libère l'indicateur « appairage en cours » à la sortie.
struct PairGuard<'a>(&'a AtomicBool);

impl Drop for PairGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn handle(
    mut req: Request,
    rx: &dyn CastReceiverPort,
    media: &MediaShare,
    pair_busy: &AtomicBool,
) -> io::Result<()> {
    let method = req.method().clone();
    let url = req.url().split('?').next().unwrap_or("").to_string();

    // `HEAD` : tiny_http n'envoie pas le corps, les en-têtes sont ceux de `GET`.
    if method == Method::Get || method == Method::Head {
        if let Some(token) = url.strip_prefix("/media/") {
            return match media.lookup(token) {
                Some((path, _)) => serve_file(req, &path),
                None => text(req, 404, "not found"),
            };
        }
        if let Some(token) = url.strip_prefix("/cover/") {
            return match media.lookup(token) {
                Some((_, Some(cover))) => serve_file(req, &cover),
                _ => text(req, 404, "not found"),
            };
        }
    }

    if method == Method::Post && url == "/pair" {
        let p = match read_json::<PairRequest>(&mut req) {
            Ok(p) => p,
            Err(code) => return bad_body(req, code),
        };
        if pair_busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return text(req, 409, "une demande est déjà en cours");
        }
        let _guard = PairGuard(pair_busy);
        return match rx.pair(p) {
            Ok(reply) => json(req, 200, &reply),
            Err(reason) => text(req, 403, &reason),
        };
    }

    let known = matches!(
        (&method, url.as_str()),
        (Method::Post, "/cast") | (Method::Post, "/control") | (Method::Get, "/status")
    );
    if !known {
        return text(req, 404, "not found");
    }
    match bearer(&req) {
        Some(t) if rx.authorized(&t) => {}
        _ => return text(req, 401, "unauthorized"),
    }
    match url.as_str() {
        "/cast" => match read_json::<CastMedia>(&mut req) {
            Ok(m) => match rx.cast(m) {
                Ok(()) => text(req, 200, "ok"),
                Err(reason) => text(req, 403, &reason),
            },
            Err(code) => bad_body(req, code),
        },
        "/control" => match read_json::<CastControl>(&mut req) {
            Ok(c) => {
                rx.control(c);
                text(req, 200, "ok")
            }
            Err(code) => bad_body(req, code),
        },
        _ => json(req, 200, &rx.status()),
    }
}

fn mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("mp3") => "audio/mpeg",
        Some("flac") => "audio/flac",
        Some("ogg") | Some("oga") | Some("opus") => "audio/ogg",
        Some("m4a") | Some("mp4") | Some("aac") => "audio/mp4",
        Some("wav") => "audio/wav",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        _ => "application/octet-stream",
    }
}

/// Ce que demande l'en-tête `Range`.
#[derive(Debug, PartialEq)]
enum RangeSpec {
    /// Absente, mal formée, à plusieurs plages ou inversée : le fichier entier.
    Whole,
    /// Une plage bien formée, bornes comprises.
    Part(u64, u64),
    /// Une plage bien formée mais hors du fichier.
    Unsatisfiable,
}

/// Interprète `bytes=a-b`, `bytes=a-` ou `bytes=-n` ; tout ce qu'un lecteur
/// tolérant ignorerait (Chromecast) donne le fichier entier.
fn parse_range(value: &str, len: u64) -> RangeSpec {
    let Some(spec) = value.trim().strip_prefix("bytes=") else {
        return RangeSpec::Whole;
    };
    let Some((a, b)) = spec.split_once('-') else {
        return RangeSpec::Whole;
    };
    let (a, b) = (a.trim(), b.trim());
    if a.is_empty() {
        let Ok(n) = b.parse::<u64>() else {
            return RangeSpec::Whole;
        };
        if n == 0 || len == 0 {
            return RangeSpec::Unsatisfiable;
        }
        return RangeSpec::Part(len.saturating_sub(n), len - 1);
    }
    let Ok(start) = a.parse::<u64>() else {
        return RangeSpec::Whole;
    };
    let end = if b.is_empty() {
        None
    } else {
        match b.parse::<u64>() {
            Ok(e) => Some(e),
            Err(_) => return RangeSpec::Whole,
        }
    };
    if end.is_some_and(|e| e < start) {
        return RangeSpec::Whole;
    }
    if start >= len {
        return RangeSpec::Unsatisfiable;
    }
    RangeSpec::Part(start, end.map_or(len - 1, |e| e.min(len - 1)))
}

fn serve_file(req: Request, path: &Path) -> io::Result<()> {
    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(_) => return text(req, 404, "not found"),
    };
    let len = file.metadata()?.len();
    let range = req
        .headers()
        .iter()
        .find(|h| h.field.equiv("Range"))
        .map(|h| h.value.as_str().to_string());
    let mut headers = vec![
        header("Content-Type", mime(path)),
        header("Accept-Ranges", "bytes"),
        header("Access-Control-Allow-Origin", "*"),
    ];
    let (code, start, count) = match range {
        None => (200, 0, len),
        Some(r) => match parse_range(&r, len) {
            RangeSpec::Whole => (200, 0, len),
            RangeSpec::Part(s, e) => {
                headers.push(header("Content-Range", &format!("bytes {s}-{e}/{len}")));
                (206, s, e - s + 1)
            }
            RangeSpec::Unsatisfiable => {
                return req.respond(
                    Response::from_string("range not satisfiable")
                        .with_status_code(416)
                        .with_header(header("Content-Range", &format!("bytes */{len}"))),
                );
            }
        },
    };
    file.seek(SeekFrom::Start(start))?;
    req.respond(Response::new(
        StatusCode(code),
        headers,
        file.take(count),
        Some(count as usize),
        None,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::entities::cast::{CastState, CastStatus, PairReply};
    use std::sync::mpsc;

    struct Fake {
        casts: AtomicUsize,
        refuse: bool,
        /// Si présent, `pair` signale son entrée puis attend d'être libéré.
        gate: Mutex<Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>>,
    }

    impl CastReceiverPort for Fake {
        fn pair(&self, _: PairRequest) -> Result<PairReply, String> {
            if let Some((entered, release)) = self.gate.lock().unwrap().take() {
                entered.send(()).unwrap();
                let _ = release.recv();
            }
            if self.refuse {
                Err("refusé par l'utilisateur".into())
            } else {
                Ok(PairReply {
                    token: "tok".into(),
                })
            }
        }
        fn authorized(&self, token: &str) -> bool {
            token == "good"
        }
        fn cast(&self, _: CastMedia) -> Result<(), String> {
            if self.refuse {
                return Err("Ouvre l'app".into());
            }
            self.casts.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn control(&self, _: CastControl) {}
        fn status(&self) -> CastStatus {
            CastStatus {
                state: CastState::Stopped,
                position_ms: 0,
                volume: 1.0,
                track_url: None,
                error: None,
            }
        }
    }

    fn start(refuse: bool) -> (CastServer, Arc<Fake>, MediaShare, String) {
        let fake = Arc::new(Fake {
            casts: AtomicUsize::new(0),
            refuse,
            gate: Mutex::new(None),
        });
        let media = MediaShare::new();
        let server = CastServer::start(fake.clone(), media.clone()).unwrap();
        let base = format!("http://127.0.0.1:{}", server.port());
        (server, fake, media, base)
    }

    fn status_of(r: Result<ureq::Response, ureq::Error>) -> u16 {
        match r {
            Ok(r) => r.status(),
            Err(ureq::Error::Status(c, _)) => c,
            Err(e) => panic!("{e}"),
        }
    }

    #[test]
    fn unauthorized_requests_get_401() {
        let (_s, fake, _m, base) = start(false);
        assert_eq!(status_of(ureq::get(&format!("{base}/status")).call()), 401);
        let r = ureq::get(&format!("{base}/status"))
            .set("Authorization", "Bearer bad")
            .call();
        assert_eq!(status_of(r), 401);
        let body = serde_json::json!({
            "url": "u", "next_url": null, "title": "t", "artist": "a", "album": "b",
            "duration_ms": 1, "position_ms": 0, "playing": true, "cover_url": null
        });
        let r = ureq::post(&format!("{base}/cast"))
            .set("Authorization", "Bearer bad")
            .send_json(body.clone());
        assert_eq!(status_of(r), 401);
        assert_eq!(fake.casts.load(Ordering::SeqCst), 0);
        let r = ureq::post(&format!("{base}/cast"))
            .set("Authorization", "Bearer good")
            .send_json(body);
        assert_eq!(status_of(r), 200);
        assert_eq!(fake.casts.load(Ordering::SeqCst), 1);
        let r = ureq::get(&format!("{base}/status"))
            .set("Authorization", "Bearer good")
            .call();
        assert_eq!(status_of(r), 200);
    }

    #[test]
    fn cast_refusal_is_403_with_reason() {
        let (_s, fake, _m, base) = start(true);
        let r = ureq::post(&format!("{base}/cast"))
            .set("Authorization", "Bearer good")
            .send_json(serde_json::json!({
                "url": "u", "next_url": null, "title": "t", "artist": "a", "album": "b",
                "duration_ms": 1, "position_ms": 0, "playing": true, "cover_url": null
            }));
        match r {
            Err(ureq::Error::Status(403, resp)) => {
                assert_eq!(resp.into_string().unwrap(), "Ouvre l'app")
            }
            other => panic!("attendu 403, obtenu {other:?}"),
        }
        assert_eq!(fake.casts.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn pair_refusal_is_403_with_reason() {
        let (_s, _f, _m, base) = start(true);
        let r = ureq::post(&format!("{base}/pair"))
            .send_json(serde_json::json!({"id": "x", "name": "Phone"}));
        match r {
            Err(ureq::Error::Status(403, resp)) => {
                assert!(resp.into_string().unwrap().contains("refusé"))
            }
            other => panic!("attendu 403, obtenu {other:?}"),
        }
    }

    #[test]
    fn pair_accepted_returns_token() {
        let (_s, _f, _m, base) = start(false);
        let r: serde_json::Value = ureq::post(&format!("{base}/pair"))
            .send_json(serde_json::json!({"id": "x", "name": "Phone"}))
            .unwrap()
            .into_json()
            .unwrap();
        assert_eq!(r["token"], "tok");
    }

    #[test]
    fn range_request_returns_the_asked_bytes() {
        let (_s, _f, media, base) = start(false);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.mp3");
        let data: Vec<u8> = (0..1000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &data).unwrap();
        let token = media.share(path, None);
        assert_eq!(token.len(), 32);
        let resp = ureq::get(&format!("{base}/media/{token}"))
            .set("Range", "bytes=100-199")
            .call()
            .unwrap();
        assert_eq!(resp.status(), 206);
        assert_eq!(resp.header("Content-Range"), Some("bytes 100-199/1000"));
        assert_eq!(resp.header("Content-Type"), Some("audio/mpeg"));
        assert_eq!(resp.header("Accept-Ranges"), Some("bytes"));
        let mut body = Vec::new();
        resp.into_reader().read_to_end(&mut body).unwrap();
        assert_eq!(body, data[100..200]);
        let full = ureq::get(&format!("{base}/media/{token}")).call().unwrap();
        assert_eq!(full.status(), 200);
    }

    #[test]
    fn unknown_media_token_is_404() {
        let (_s, _f, _m, base) = start(false);
        assert_eq!(
            status_of(ureq::get(&format!("{base}/media/nope")).call()),
            404
        );
    }

    #[test]
    fn only_two_media_are_shared() {
        let (_s, _f, media, base) = start(false);
        let dir = tempfile::tempdir().unwrap();
        let mut tokens = Vec::new();
        for i in 0..3 {
            let p = dir.path().join(format!("{i}.flac"));
            std::fs::write(&p, b"data").unwrap();
            tokens.push(media.share(p, None));
        }
        assert_eq!(
            status_of(ureq::get(&format!("{base}/media/{}", tokens[0])).call()),
            404
        );
        assert_eq!(
            status_of(ureq::get(&format!("{base}/media/{}", tokens[1])).call()),
            200
        );
        assert_eq!(
            status_of(ureq::get(&format!("{base}/media/{}", tokens[2])).call()),
            200
        );
        media.clear();
        assert_eq!(
            status_of(ureq::get(&format!("{base}/media/{}", tokens[2])).call()),
            404
        );
    }

    #[test]
    fn removing_a_token_keeps_the_others() {
        let (_s, _f, media, base) = start(false);
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.flac");
        let b = dir.path().join("b.flac");
        std::fs::write(&a, b"data").unwrap();
        std::fs::write(&b, b"data").unwrap();
        let ta = media.share(a, None);
        let tb = media.share(b, None);
        media.remove(&ta);
        assert_eq!(
            status_of(ureq::get(&format!("{base}/media/{ta}")).call()),
            404
        );
        assert_eq!(
            status_of(ureq::get(&format!("{base}/media/{tb}")).call()),
            200
        );
    }

    fn shared_1000(media: &MediaShare) -> (tempfile::TempDir, Vec<u8>, String) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.mp3");
        let data: Vec<u8> = (0..1000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &data).unwrap();
        let t = media.share(path, None);
        (dir, data, t)
    }

    fn ranged(base: &str, t: &str, range: &str) -> Result<ureq::Response, Box<ureq::Error>> {
        ureq::get(&format!("{base}/media/{t}"))
            .set("Range", range)
            .call()
            .map_err(Box::new)
    }

    fn body_of(r: ureq::Response) -> Vec<u8> {
        let mut b = Vec::new();
        r.into_reader().read_to_end(&mut b).unwrap();
        b
    }

    #[test]
    fn range_edge_cases() {
        let (_s, _f, media, base) = start(false);
        let (_d, data, t) = shared_1000(&media);
        let r = ranged(&base, &t, "bytes=-100").unwrap();
        assert_eq!(r.status(), 206);
        assert_eq!(r.header("Content-Range"), Some("bytes 900-999/1000"));
        assert_eq!(body_of(r), data[900..]);
        let r = ranged(&base, &t, "bytes=900-").unwrap();
        assert_eq!(r.header("Content-Range"), Some("bytes 900-999/1000"));
        assert_eq!(body_of(r), data[900..]);
        let r = ranged(&base, &t, "bytes=990-5000").unwrap();
        assert_eq!(r.header("Content-Range"), Some("bytes 990-999/1000"));
        assert_eq!(body_of(r), data[990..]);
        assert_eq!(
            status_of(ranged(&base, &t, "bytes=1000-").map_err(|e| *e)),
            416
        );
        let r = ranged(&base, &t, "bytes=500-100").unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(body_of(r), data);
    }

    #[test]
    fn multi_range_serves_the_whole_file() {
        let (_s, _f, media, base) = start(false);
        let (_d, data, t) = shared_1000(&media);
        let r = ranged(&base, &t, "bytes=0-10,20-30").unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(body_of(r), data);
    }

    #[test]
    fn garbage_range_serves_the_whole_file() {
        let (_s, _f, media, base) = start(false);
        let (_d, data, t) = shared_1000(&media);
        let r = ranged(&base, &t, "items=1-2").unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(body_of(r), data);
    }

    #[test]
    fn head_gives_headers_without_body() {
        let (_s, _f, media, base) = start(false);
        let (_d, _data, t) = shared_1000(&media);
        let r = ureq::head(&format!("{base}/media/{t}")).call().unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(r.header("Content-Length"), Some("1000"));
        assert_eq!(r.header("Accept-Ranges"), Some("bytes"));
        assert_eq!(r.header("Content-Type"), Some("audio/mpeg"));
        assert_eq!(r.header("Access-Control-Allow-Origin"), Some("*"));
        assert!(body_of(r).is_empty());
        assert_eq!(
            status_of(ureq::head(&format!("{base}/media/inconnu")).call()),
            404
        );
    }

    #[test]
    fn cover_route_serves_the_cover_not_the_audio() {
        let (_s, _f, media, base) = start(false);
        let dir = tempfile::tempdir().unwrap();
        let audio = dir.path().join("a.flac");
        let cover = dir.path().join("c.jpg");
        std::fs::write(&audio, b"AUDIO").unwrap();
        std::fs::write(&cover, b"COVER").unwrap();
        let t = media.share(audio.clone(), Some(cover));
        let r = ureq::get(&format!("{base}/cover/{t}")).call().unwrap();
        assert_eq!(r.header("Content-Type"), Some("image/jpeg"));
        assert_eq!(r.header("Access-Control-Allow-Origin"), Some("*"));
        assert_eq!(body_of(r), b"COVER");
        let r = ureq::get(&format!("{base}/media/{t}")).call().unwrap();
        assert_eq!(r.header("Content-Type"), Some("audio/flac"));
        assert_eq!(body_of(r), b"AUDIO");
        let none = media.share(audio, None);
        assert_eq!(
            status_of(ureq::get(&format!("{base}/cover/{none}")).call()),
            404
        );
    }

    #[test]
    fn oversized_body_is_413() {
        let (_s, _f, _m, base) = start(false);
        let big = format!("{{\"id\":\"{}\",\"name\":\"x\"}}", "a".repeat(100_000));
        let r = ureq::post(&format!("{base}/pair")).send_string(&big);
        assert_eq!(status_of(r), 413);
    }

    fn gated(max: usize) -> (CastServer, mpsc::Receiver<()>, mpsc::Sender<()>, String) {
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let fake = Arc::new(Fake {
            casts: AtomicUsize::new(0),
            refuse: false,
            gate: Mutex::new(Some((entered_tx, release_rx))),
        });
        let server = CastServer::start_with_limit(fake, MediaShare::new(), max).unwrap();
        let base = format!("http://127.0.0.1:{}", server.port());
        (server, entered_rx, release_tx, base)
    }

    fn pair_call(base: &str) -> u16 {
        status_of(
            ureq::post(&format!("{base}/pair"))
                .send_json(serde_json::json!({"id": "x", "name": "P"})),
        )
    }

    #[test]
    fn second_concurrent_pair_gets_409() {
        let (_s, entered, release, base) = gated(32);
        let b = base.clone();
        let first = std::thread::spawn(move || pair_call(&b));
        entered.recv().unwrap();
        assert_eq!(pair_call(&base), 409);
        release.send(()).unwrap();
        assert_eq!(first.join().unwrap(), 200);
        assert_eq!(pair_call(&base), 200);
    }

    #[test]
    fn in_flight_cap_gets_503() {
        let (_s, entered, release, base) = gated(1);
        let b = base.clone();
        let first = std::thread::spawn(move || pair_call(&b));
        entered.recv().unwrap();
        assert_eq!(status_of(ureq::get(&format!("{base}/media/x")).call()), 503);
        release.send(()).unwrap();
        assert_eq!(first.join().unwrap(), 200);
        assert_eq!(status_of(ureq::get(&format!("{base}/media/x")).call()), 404);
    }
}
