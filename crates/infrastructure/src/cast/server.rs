//! Serveur HTTP du cast : routes du récepteur et service des médias (avec `Range`).

use application::ports::cast_port::CastReceiverPort;
use domain::entities::cast::{CastControl, CastMedia, PairRequest};
use rand::RngCore;
use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

/// Nombre maximal de médias servis : le courant et le suivant.
const MAX_SHARED: usize = 2;

/// Table des fichiers partagés, indexés par jeton aléatoire de 128 bits.
#[derive(Clone, Default)]
pub struct MediaShare {
    entries: Arc<Mutex<VecDeque<(String, PathBuf)>>>,
}

impl MediaShare {
    pub fn new() -> Self {
        Self::default()
    }

    /// Partage un fichier et renvoie son jeton ; le plus ancien est retiré au-delà de deux.
    pub fn share(&self, path: PathBuf) -> String {
        let mut raw = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut raw);
        let token: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        let mut e = self.entries.lock().unwrap();
        e.push_back((token.clone(), path));
        while e.len() > MAX_SHARED {
            e.pop_front();
        }
        token
    }

    pub fn clear(&self) {
        self.entries.lock().unwrap().clear();
    }

    fn lookup(&self, token: &str) -> Option<PathBuf> {
        self.entries
            .lock()
            .unwrap()
            .iter()
            .find(|(t, _)| t == token)
            .map(|(_, p)| p.clone())
    }
}

pub struct CastServer {
    server: Arc<Server>,
    port: u16,
}

impl CastServer {
    pub fn start(receiver: Arc<dyn CastReceiverPort>, media: MediaShare) -> io::Result<CastServer> {
        let server = Arc::new(Server::http("0.0.0.0:0").map_err(io::Error::other)?);
        let port = server
            .server_addr()
            .to_ip()
            .map(|a| a.port())
            .ok_or_else(|| io::Error::other("adresse d'écoute inconnue"))?;
        let s = server.clone();
        std::thread::spawn(move || {
            for req in s.incoming_requests() {
                let (r, m) = (receiver.clone(), media.clone());
                std::thread::spawn(move || {
                    let _ = handle(req, r.as_ref(), &m);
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

fn read_json<T: serde::de::DeserializeOwned>(req: &mut Request) -> Option<T> {
    let mut body = String::new();
    req.as_reader().read_to_string(&mut body).ok()?;
    serde_json::from_str(&body).ok()
}

fn handle(mut req: Request, rx: &dyn CastReceiverPort, media: &MediaShare) -> io::Result<()> {
    let method = req.method().clone();
    let url = req.url().split('?').next().unwrap_or("").to_string();

    if method == Method::Get {
        if let Some(token) = url
            .strip_prefix("/media/")
            .or_else(|| url.strip_prefix("/cover/"))
        {
            return match media.lookup(token) {
                Some(path) => serve_file(req, &path),
                None => text(req, 404, "not found"),
            };
        }
    }

    if method == Method::Post && url == "/pair" {
        let Some(p) = read_json::<PairRequest>(&mut req) else {
            return text(req, 400, "bad request");
        };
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
            Some(m) => {
                rx.cast(m);
                text(req, 200, "ok")
            }
            None => text(req, 400, "bad request"),
        },
        "/control" => match read_json::<CastControl>(&mut req) {
            Some(c) => {
                rx.control(c);
                text(req, 200, "ok")
            }
            None => text(req, 400, "bad request"),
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
        _ => "application/octet-stream",
    }
}

/// Interprète `bytes=a-b`, `bytes=a-` ou `bytes=-n` ; `None` si illisible ou hors du fichier.
fn parse_range(value: &str, len: u64) -> Option<(u64, u64)> {
    let spec = value.trim().strip_prefix("bytes=")?;
    let (a, b) = spec.split_once('-')?;
    if len == 0 {
        return None;
    }
    let (start, end) = if a.is_empty() {
        let n: u64 = b.parse().ok()?;
        if n == 0 {
            return None;
        }
        (len.saturating_sub(n), len - 1)
    } else {
        let start: u64 = a.parse().ok()?;
        let end = if b.is_empty() {
            len - 1
        } else {
            b.parse::<u64>().ok()?.min(len - 1)
        };
        (start, end)
    };
    (start <= end && start < len).then_some((start, end))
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
    ];
    let (code, start, count) = match range {
        None => (200, 0, len),
        Some(r) => match parse_range(&r, len) {
            Some((s, e)) => {
                headers.push(header("Content-Range", &format!("bytes {s}-{e}/{len}")));
                (206, s, e - s + 1)
            }
            None => {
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
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Fake {
        casts: AtomicUsize,
        refuse: bool,
    }

    impl CastReceiverPort for Fake {
        fn pair(&self, _: PairRequest) -> Result<PairReply, String> {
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
        fn cast(&self, _: CastMedia) {
            self.casts.fetch_add(1, Ordering::SeqCst);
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
        let token = media.share(path);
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
            tokens.push(media.share(p));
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
            status_of(ureq::get(&format!("{base}/cover/{}", tokens[2])).call()),
            200
        );
        media.clear();
        assert_eq!(
            status_of(ureq::get(&format!("{base}/media/{}", tokens[2])).call()),
            404
        );
    }
}
