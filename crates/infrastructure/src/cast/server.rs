//! Serveur HTTP du cast : routes du récepteur et service des médias (avec `Range`).

use super::growing::{GrowingMedia, ReadSeek};
use application::ports::cast_port::CastReceiverPort;
use domain::entities::cast::{CastControl, CastMedia, PairRequest};
use rand::RngCore;
use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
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

/// Pochette obtenue à la demande, dans le fil de la requête ; `None` : pas de pochette.
pub type CoverFetch = Arc<dyn Fn() -> Option<Vec<u8>> + Send + Sync>;

/// La pochette d'un titre partagé.
#[derive(Clone)]
pub enum SharedCover {
    /// Un fichier image, servi tel quel.
    File(PathBuf),
    /// Des octets obtenus seulement quand l'appareil la demande.
    Fetch(CoverFetch),
}

/// Un titre partagé : le jeton, le fichier audio et sa pochette éventuelle.
type Shared = (String, PathBuf, Option<SharedCover>);

/// Table des fichiers partagés, indexés par jeton aléatoire de 128 bits.
#[derive(Clone, Default)]
pub struct MediaShare {
    entries: Arc<Mutex<VecDeque<Shared>>>,
    /// Fichiers du cache de streaming peut-être encore en téléchargement.
    growing: Option<Arc<dyn GrowingMedia>>,
}

impl MediaShare {
    pub fn new() -> Self {
        Self::default()
    }

    /// Table qui sert aussi les fichiers du cache de streaming en cours de téléchargement.
    pub fn with_growing(growing: Arc<dyn GrowingMedia>) -> Self {
        Self {
            growing: Some(growing),
            ..Self::default()
        }
    }

    /// Partage un fichier et renvoie son jeton ; le plus ancien est retiré au-delà de deux.
    pub fn share(&self, path: PathBuf, cover: Option<SharedCover>) -> String {
        let mut raw = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut raw);
        let token: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        let mut e = self.entries.lock().unwrap();
        e.push_back((token.clone(), path, cover));
        while e.len() > MAX_SHARED {
            e.pop_front();
        }
        self.keep_shared(&e);
        token
    }

    pub fn clear(&self) {
        let mut e = self.entries.lock().unwrap();
        e.clear();
        self.keep_shared(&e);
    }

    /// Ne partage plus le fichier de ce jeton ; les autres restent.
    pub fn remove(&self, token: &str) {
        let mut e = self.entries.lock().unwrap();
        e.retain(|(t, _, _)| t != token);
        self.keep_shared(&e);
    }

    /// Part reçue de `path` s'il vient du cache de streaming ; `None` sinon.
    pub fn received_share(&self, path: &Path) -> Option<f64> {
        self.growing.as_ref()?.received_share(path)
    }

    /// Signale au cache les fichiers encore partagés ; appelé sous le verrou de la table
    /// pour que le dernier appel reçu soit toujours le dernier état.
    fn keep_shared(&self, entries: &VecDeque<Shared>) {
        if let Some(g) = &self.growing {
            g.keep_shared(entries.iter().map(|(_, p, _)| p.clone()).collect());
        }
    }

    fn lookup(&self, token: &str) -> Option<(PathBuf, Option<SharedCover>)> {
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
            // La table n'est plus verrouillée : l'attente des octets ne bloque personne.
            let Some((path, _)) = media.lookup(token) else {
                return text(req, 404, "not found");
            };
            if let Some((reader, len)) = media.growing.as_ref().and_then(|g| g.open_growing(&path))
            {
                return serve_growing(req, &path, reader, len);
            }
            return serve_file(req, &path);
        }
        if let Some(token) = url.strip_prefix("/cover/") {
            return match media.lookup(token) {
                Some((_, Some(SharedCover::File(cover)))) => serve_file(req, &cover),
                Some((_, Some(SharedCover::Fetch(fetch)))) => serve_fetched_cover(req, &fetch),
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

/// Code, premier octet et nombre d'octets à servir d'un média de `len` octets selon
/// l'en-tête `Range` ; `None` : plage hors du fichier (416). Ajoute `Content-Range`.
fn plan_range(req: &Request, len: u64, headers: &mut Vec<Header>) -> Option<(u16, u64, u64)> {
    let range = req
        .headers()
        .iter()
        .find(|h| h.field.equiv("Range"))
        .map(|h| h.value.as_str().to_string());
    match range.map(|r| parse_range(&r, len)) {
        None | Some(RangeSpec::Whole) => Some((200, 0, len)),
        Some(RangeSpec::Part(s, e)) => {
            headers.push(header("Content-Range", &format!("bytes {s}-{e}/{len}")));
            Some((206, s, e - s + 1))
        }
        Some(RangeSpec::Unsatisfiable) => None,
    }
}

fn unsatisfiable(req: Request, len: u64) -> io::Result<()> {
    req.respond(
        Response::from_string("range not satisfiable")
            .with_status_code(416)
            .with_header(header("Content-Range", &format!("bytes */{len}"))),
    )
}

fn serve_file(req: Request, path: &Path) -> io::Result<()> {
    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(_) => return text(req, 404, "not found"),
    };
    let len = file.metadata()?.len();
    let mut headers = vec![
        header("Content-Type", mime(path)),
        header("Accept-Ranges", "bytes"),
        header("Access-Control-Allow-Origin", "*"),
    ];
    let Some((code, start, count)) = plan_range(&req, len, &mut headers) else {
        return unsatisfiable(req, len);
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

/// Sert un fichier encore en téléchargement : taille connue, comme `serve_file` (plages
/// comprises) ; inconnue, le fichier entier sans longueur, `Range` ignorée. Le lecteur
/// attend les octets manquants ; son erreur coupe la réponse.
fn serve_growing(
    req: Request,
    path: &Path,
    mut reader: Box<dyn ReadSeek>,
    len: Option<u64>,
) -> io::Result<()> {
    let mut headers = vec![
        header("Content-Type", mime(path)),
        header("Access-Control-Allow-Origin", "*"),
    ];
    let Some(len) = len else {
        return send_body(req, 200, headers, reader, None);
    };
    headers.push(header("Accept-Ranges", "bytes"));
    let Some((code, start, count)) = plan_range(&req, len, &mut headers) else {
        return unsatisfiable(req, len);
    };
    reader.seek(SeekFrom::Start(start))?;
    send_body(req, code, headers, reader.take(count), Some(count))
}

/// Type d'une image d'après ses premiers octets.
fn image_type(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(&[0xFF, 0xD8]) {
        Some("image/jpeg")
    } else if data.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
        Some("image/png")
    } else if data.len() >= 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

fn serve_fetched_cover(req: Request, fetch: &CoverFetch) -> io::Result<()> {
    let Some((data, kind)) = fetch().and_then(|d| image_type(&d).map(|t| (d, t))) else {
        return text(req, 404, "not found");
    };
    req.respond(
        Response::from_data(data)
            .with_header(header("Content-Type", kind))
            .with_header(header("Access-Control-Allow-Origin", "*")),
    )
}

/// Envoie une réponse dont le corps est lu de `body` au fil de l'eau : `len` connue,
/// `Content-Length` ; inconnue, découpage `chunked` (client HTTP/1.1 supposé). Écrite à
/// la main : `respond` de tiny_http, sur une erreur du lecteur, garde ce qu'il a en
/// tampon. Ici les octets lus partent tout de suite ; sur une erreur, longueur inconnue,
/// une ligne de bloc invalide fait échouer le client aussitôt ; longueur connue, rien de
/// plus n'est écrit : le corps reste incomplet et le client échoue à son délai d'attente.
fn send_body(
    req: Request,
    code: u16,
    mut headers: Vec<Header>,
    mut body: impl Read,
    len: Option<u64>,
) -> io::Result<()> {
    let head_only = *req.method() == Method::Head;
    match len {
        Some(n) => headers.push(header("Content-Length", &n.to_string())),
        None => headers.push(header("Transfer-Encoding", "chunked")),
    }
    let status = StatusCode(code);
    let mut out = req.into_writer();
    write!(
        out,
        "HTTP/1.1 {code} {}\r\n",
        status.default_reason_phrase()
    )?;
    for h in &headers {
        write!(out, "{}: {}\r\n", h.field, h.value)?;
    }
    out.write_all(b"\r\n")?;
    out.flush()?;
    if head_only {
        return Ok(());
    }
    let chunked = len.is_none();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = match body.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                if chunked {
                    // Taille de bloc illisible (aucun chiffre hexadécimal) : le client
                    // abandonne sans attendre.
                    let _ = out.write_all(b"zz\r\n");
                }
                // Longueur connue : tiny_http garde la connexion ouverte, le corps n'est
                // jamais complet et le client échoue à son propre délai.
                let _ = out.flush();
                return Err(e);
            }
        };
        if chunked {
            write!(out, "{n:x}\r\n")?;
            out.write_all(&buf[..n])?;
            out.write_all(b"\r\n")?;
        } else {
            out.write_all(&buf[..n])?;
        }
        out.flush()?;
    }
    if chunked {
        out.write_all(b"0\r\n\r\n")?;
    }
    out.flush()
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
        let t = media.share(audio.clone(), Some(SharedCover::File(cover)));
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

    /// Rend `left` octets puis une erreur.
    struct Failing {
        left: usize,
    }

    impl Read for Failing {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.left == 0 {
                return Err(io::Error::other("téléchargement échoué"));
            }
            let n = buf.len().min(self.left);
            buf[..n].fill(7);
            self.left -= n;
            Ok(n)
        }
    }

    /// Le client voit une erreur quand le lecteur du corps échoue : longueur inconnue,
    /// aussitôt ; connue, à son délai d'attente, sans jamais un corps complet.
    #[test]
    fn reader_error_cuts_the_response() {
        for len in [Some(4000u64), None] {
            let server = Arc::new(Server::http("127.0.0.1:0").unwrap());
            let port = server.server_addr().to_ip().unwrap().port();
            let s = server.clone();
            std::thread::spawn(move || {
                for req in s.incoming_requests() {
                    std::thread::spawn(move || {
                        let _ = send_body(req, 200, vec![], Failing { left: 1000 }, len);
                    });
                }
            });
            let agent = ureq::AgentBuilder::new()
                .timeout_read(std::time::Duration::from_secs(1))
                .build();
            let started = std::time::Instant::now();
            let resp = agent
                .get(&format!("http://127.0.0.1:{port}/"))
                .call()
                .unwrap();
            let mut body = Vec::new();
            let read = resp.into_reader().read_to_end(&mut body);
            let took = started.elapsed();
            assert!(
                read.is_err(),
                "longueur {len:?} : fin propre après {} octets",
                body.len()
            );
            assert_eq!(body.len(), 1000, "longueur {len:?}");
            if len.is_none() {
                assert!(
                    took < std::time::Duration::from_millis(500),
                    "longueur inconnue : {took:?}"
                );
            }
            server.unblock();
        }
    }

    /// Octets d'un téléchargement simulé, ajoutés à la main.
    #[derive(Default)]
    struct Feed {
        /// Octets reçus, téléchargement fini, téléchargement échoué.
        state: Mutex<(Vec<u8>, bool, bool)>,
        changed: std::sync::Condvar,
    }

    impl Feed {
        fn push(&self, bytes: &[u8]) {
            self.state.lock().unwrap().0.extend_from_slice(bytes);
            self.changed.notify_all();
        }
        fn finish(&self) {
            self.state.lock().unwrap().1 = true;
            self.changed.notify_all();
        }
        fn fail(&self) {
            self.state.lock().unwrap().2 = true;
            self.changed.notify_all();
        }
    }

    /// Lit `Feed` en attendant les octets pas encore reçus.
    struct FeedReader {
        feed: Arc<Feed>,
        pos: u64,
    }

    impl Read for FeedReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let mut st = self.feed.state.lock().unwrap();
            loop {
                let have = st.0.len() as u64;
                if self.pos < have {
                    let from = self.pos as usize;
                    let n = buf.len().min(st.0.len() - from);
                    buf[..n].copy_from_slice(&st.0[from..from + n]);
                    self.pos += n as u64;
                    return Ok(n);
                }
                if st.2 {
                    return Err(io::Error::other("téléchargement échoué"));
                }
                if st.1 {
                    return Ok(0);
                }
                st = self.feed.changed.wait(st).unwrap();
            }
        }
    }

    impl Seek for FeedReader {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            match to {
                SeekFrom::Start(n) => self.pos = n,
                _ => return Err(io::Error::other("non pris en charge")),
            }
            Ok(self.pos)
        }
    }

    /// Un fichier en cours de téléchargement : chemin, octets, taille entière si connue.
    type Growing = (PathBuf, Arc<Feed>, Option<u64>);

    #[derive(Default)]
    struct FakeGrowing {
        files: Mutex<Vec<Growing>>,
        kept: Mutex<Vec<Vec<PathBuf>>>,
    }

    impl GrowingMedia for FakeGrowing {
        fn open_growing(&self, path: &Path) -> Option<(Box<dyn ReadSeek>, Option<u64>)> {
            let files = self.files.lock().unwrap();
            let (_, feed, len) = files.iter().find(|(p, _, _)| p == path)?;
            let reader = FeedReader {
                feed: feed.clone(),
                pos: 0,
            };
            Some((Box::new(reader), *len))
        }
        fn received_share(&self, _: &Path) -> Option<f64> {
            Some(0.5)
        }
        fn keep_shared(&self, paths: Vec<PathBuf>) {
            self.kept.lock().unwrap().push(paths);
        }
    }

    fn start_growing() -> (CastServer, Arc<FakeGrowing>, MediaShare, String) {
        let fake = Arc::new(Fake {
            casts: AtomicUsize::new(0),
            refuse: false,
            gate: Mutex::new(None),
        });
        let growing = Arc::new(FakeGrowing::default());
        let media = MediaShare::with_growing(growing.clone());
        let server = CastServer::start(fake, media.clone()).unwrap();
        let base = format!("http://127.0.0.1:{}", server.port());
        (server, growing, media, base)
    }

    /// Un fichier de 4 000 octets en cours de téléchargement, `received` déjà reçus ; le
    /// reste arrive 200 ms plus tard.
    fn growing_4000(
        growing: &FakeGrowing,
        media: &MediaShare,
        len: Option<u64>,
        received: usize,
    ) -> (Vec<u8>, String) {
        let data: Vec<u8> = (0..4000u32).map(|i| (i % 251) as u8).collect();
        let path = PathBuf::from("/cache/stream/titre.mp3");
        let feed = Arc::new(Feed::default());
        feed.push(&data[..received]);
        growing
            .files
            .lock()
            .unwrap()
            .push((path.clone(), feed.clone(), len));
        let rest = data[received..].to_vec();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            feed.push(&rest);
            feed.finish();
        });
        (data, media.share(path, None))
    }

    fn agent() -> ureq::Agent {
        ureq::AgentBuilder::new()
            .timeout(std::time::Duration::from_secs(10))
            .build()
    }

    #[test]
    fn growing_file_is_served_whole_with_its_full_length() {
        let (_s, growing, media, base) = start_growing();
        let (data, t) = growing_4000(&growing, &media, Some(4000), 1000);
        let r = agent().get(&format!("{base}/media/{t}")).call().unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(r.header("Content-Length"), Some("4000"));
        assert_eq!(r.header("Accept-Ranges"), Some("bytes"));
        assert_eq!(r.header("Content-Type"), Some("audio/mpeg"));
        assert_eq!(r.header("Access-Control-Allow-Origin"), Some("*"));
        assert_eq!(body_of(r), data);
    }

    #[test]
    fn range_past_received_waits_for_bytes() {
        let (_s, growing, media, base) = start_growing();
        let (data, t) = growing_4000(&growing, &media, Some(4000), 1000);
        let r = agent()
            .get(&format!("{base}/media/{t}"))
            .set("Range", "bytes=3000-")
            .call()
            .unwrap();
        assert_eq!(r.status(), 206);
        assert_eq!(r.header("Content-Range"), Some("bytes 3000-3999/4000"));
        assert_eq!(r.header("Content-Length"), Some("1000"));
        assert_eq!(body_of(r), data[3000..]);
    }

    #[test]
    fn unknown_length_is_streamed_without_ranges() {
        let (_s, growing, media, base) = start_growing();
        let (data, t) = growing_4000(&growing, &media, None, 1000);
        let r = agent()
            .get(&format!("{base}/media/{t}"))
            .set("Range", "bytes=10-")
            .call()
            .unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(r.header("Content-Length"), None);
        assert_eq!(r.header("Accept-Ranges"), None);
        assert_eq!(r.header("Content-Range"), None);
        assert_eq!(body_of(r), data);
    }

    #[test]
    fn head_on_growing_file_gives_headers_without_body() {
        let (_s, growing, media, base) = start_growing();
        let (_data, t) = growing_4000(&growing, &media, Some(4000), 1000);
        let r = agent().head(&format!("{base}/media/{t}")).call().unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(r.header("Content-Length"), Some("4000"));
        assert_eq!(r.header("Accept-Ranges"), Some("bytes"));
        assert_eq!(r.header("Content-Type"), Some("audio/mpeg"));
        assert!(body_of(r).is_empty());
    }

    #[test]
    fn failed_download_cuts_the_response() {
        let (_s, growing, media, base) = start_growing();
        let path = PathBuf::from("/cache/stream/echec.mp3");
        let feed = Arc::new(Feed::default());
        feed.push(&[1u8; 1000]);
        growing
            .files
            .lock()
            .unwrap()
            .push((path.clone(), feed.clone(), Some(4000)));
        let t = media.share(path, None);
        // Le client échoue à son délai d'attente, jamais sur un corps tronqué pris pour entier.
        let client = ureq::AgentBuilder::new()
            .timeout_read(std::time::Duration::from_secs(1))
            .build();
        let r = client.get(&format!("{base}/media/{t}")).call().unwrap();
        assert_eq!(r.header("Content-Length"), Some("4000"));
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(100));
            feed.fail();
        });
        let mut body = Vec::new();
        assert!(r.into_reader().read_to_end(&mut body).is_err());
        assert_eq!(body.len(), 1000);
    }

    #[test]
    fn failed_download_of_unknown_length_never_ends_on_a_chunk_size() {
        use std::io::Write as _;
        let (s, growing, media, _base) = start_growing();
        let path = PathBuf::from("/cache/stream/echec-sans-taille.mp3");
        let feed = Arc::new(Feed::default());
        feed.push(&[1u8; 1000]);
        growing
            .files
            .lock()
            .unwrap()
            .push((path.clone(), feed.clone(), None));
        let t = media.share(path, None);
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(100));
            feed.fail();
        });
        let mut tcp = std::net::TcpStream::connect(("127.0.0.1", s.port())).unwrap();
        tcp.set_read_timeout(Some(std::time::Duration::from_secs(1)))
            .unwrap();
        write!(tcp, "GET /media/{t} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        let mut raw = Vec::new();
        let mut buf = [0u8; 4096];
        while let Ok(n) = tcp.read(&mut buf) {
            if n == 0 {
                break;
            }
            raw.extend_from_slice(&buf[..n]);
        }
        let start = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
        let body = &raw[start..];
        assert!(body.starts_with(b"3e8\r\n"), "{body:?}");
        // Après le bloc reçu : une ligne qu'aucun client ne lit comme une taille de bloc.
        let after = &body[5 + 1000 + 2..];
        assert!(!after.is_empty(), "une ligne marque la coupure");
        assert!(
            !after[0].is_ascii_hexdigit(),
            "{:?}",
            String::from_utf8_lossy(after)
        );
    }

    /// Une PNG minimale : la signature suffit au serveur.
    const PNG: &[u8] = &[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3];

    #[test]
    fn lazy_cover_is_fetched_on_request() {
        let (_s, _f, media, base) = start(false);
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        let fetch: CoverFetch = Arc::new(move || {
            c.fetch_add(1, Ordering::SeqCst);
            Some(PNG.to_vec())
        });
        let t = media.share(
            PathBuf::from("/nulle/part.mp3"),
            Some(SharedCover::Fetch(fetch)),
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        let r = ureq::get(&format!("{base}/cover/{t}")).call().unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(r.header("Content-Type"), Some("image/png"));
        assert_eq!(r.header("Access-Control-Allow-Origin"), Some("*"));
        assert_eq!(body_of(r), PNG);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn lazy_cover_missing_is_404() {
        let (_s, _f, media, base) = start(false);
        let fetch: CoverFetch = Arc::new(|| None);
        let t = media.share(
            PathBuf::from("/nulle/part.mp3"),
            Some(SharedCover::Fetch(fetch)),
        );
        assert_eq!(
            status_of(ureq::get(&format!("{base}/cover/{t}")).call()),
            404
        );
        // Des octets qui ne sont pas une image connue : pas de pochette non plus.
        let fetch: CoverFetch = Arc::new(|| Some(b"pas une image".to_vec()));
        let t = media.share(
            PathBuf::from("/nulle/part.mp3"),
            Some(SharedCover::Fetch(fetch)),
        );
        assert_eq!(
            status_of(ureq::get(&format!("{base}/cover/{t}")).call()),
            404
        );
    }

    #[test]
    fn image_type_reads_the_signature() {
        assert_eq!(image_type(&[0xFF, 0xD8, 0xFF]), Some("image/jpeg"));
        assert_eq!(image_type(PNG), Some("image/png"));
        assert_eq!(image_type(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(image_type(b"RIFF\0\0\0\0WAVE"), None);
        assert_eq!(image_type(b""), None);
    }

    #[test]
    fn shared_paths_are_kept() {
        let growing = Arc::new(FakeGrowing::default());
        let media = MediaShare::with_growing(growing.clone());
        let paths: Vec<PathBuf> = (0..3)
            .map(|i| PathBuf::from(format!("/c/{i}.mp3")))
            .collect();
        let tokens: Vec<String> = paths.iter().map(|p| media.share(p.clone(), None)).collect();
        media.remove(&tokens[1]);
        let kept = growing.kept.lock().unwrap();
        assert_eq!(kept.len(), 4);
        assert_eq!(kept.last().unwrap(), &vec![paths[2].clone()]);
        drop(kept);
        media.clear();
        assert!(growing.kept.lock().unwrap().last().unwrap().is_empty());
    }

    #[test]
    fn received_share_comes_from_the_cache() {
        let plain = MediaShare::new();
        assert_eq!(plain.received_share(Path::new("/c/a.mp3")), None);
        let media = MediaShare::with_growing(Arc::new(FakeGrowing::default()));
        assert_eq!(media.received_share(Path::new("/c/a.mp3")), Some(0.5));
    }

    #[test]
    fn plain_files_are_still_served_with_growing_media() {
        let (_s, _g, media, base) = start_growing();
        let (_d, data, t) = shared_1000(&media);
        let r = ureq::get(&format!("{base}/media/{t}")).call().unwrap();
        assert_eq!(r.header("Content-Length"), Some("1000"));
        assert_eq!(body_of(r), data);
    }
}
