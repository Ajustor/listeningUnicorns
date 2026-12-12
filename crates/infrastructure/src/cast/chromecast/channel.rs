//! Canal Cast : TLS vers l'appareil, trames, battement de cœur et attente des
//! réponses par `requestId`.
//!
//! Un seul fil possède le flux TLS : il alterne l'envoi de la file sortante et
//! une lecture à délai court, les trames partielles restant dans un tampon.

use super::codec::{decode, encode, CastMessage, MAX_FRAME};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, SignatureScheme, StreamOwned};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const NS_CONNECTION: &str = "urn:x-cast:com.google.cast.tp.connection";
pub const NS_HEARTBEAT: &str = "urn:x-cast:com.google.cast.tp.heartbeat";
pub const NS_RECEIVER: &str = "urn:x-cast:com.google.cast.receiver";
pub const NS_MEDIA: &str = "urn:x-cast:com.google.cast.media";
pub const SENDER: &str = "sender-0";
pub const RECEIVER: &str = "receiver-0";

/// Attente d'une lecture : borne la latence des envois et des PING.
const POLL: Duration = Duration::from_millis(50);

/// Écriture bloquée au plus ce délai : la fermeture ne dépasse pas ~1 s face à
/// un appareil qui ne lit plus.
const WRITE_TIMEOUT: Duration = Duration::from_secs(1);

/// Délais du canal.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// Intervalle entre deux PING.
    pub ping: Duration,
    /// Connexion morte sans aucun message reçu depuis ce délai.
    pub dead: Duration,
    /// Attente maximale d'une réponse.
    pub request: Duration,
    /// Attente des requêtes lentes (LOAD, QUEUE_INSERT/REMOVE, LAUNCH) : leur
    /// réponse ne vient qu'une fois le média chargé.
    pub slow: Duration,
}

impl Timing {
    pub const PRODUCTION: Timing = Timing {
        ping: Duration::from_secs(5),
        dead: Duration::from_secs(15),
        request: Duration::from_secs(3),
        slow: Duration::from_secs(15),
    };
}

/// Appelé par le fil du canal pour chaque message reçu (hors PING), avant
/// que la réponse ne soit remise à celui qui l'attend.
pub type Handler = Box<dyn Fn(&CastMessage, &Value) + Send>;

enum Out {
    Msg(CastMessage),
    Stop,
}

struct Shared {
    pending: Mutex<HashMap<u64, Sender<Value>>>,
    dead: AtomicBool,
}

pub struct Channel {
    out: Mutex<Sender<Out>>,
    shared: Arc<Shared>,
    next_id: AtomicU64,
    timing: Timing,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Channel {
    /// Connexion TLS (certificat accepté sans vérification) et départ du fil.
    pub fn open(
        host: &str,
        port: u16,
        timeout: Duration,
        timing: Timing,
        handler: Handler,
    ) -> Result<Channel, String> {
        let addr = (host, port)
            .to_socket_addrs()
            .ok()
            .and_then(|mut a| a.next())
            .ok_or("adresse introuvable")?;
        let mut sock =
            TcpStream::connect_timeout(&addr, timeout).map_err(|_| "connexion impossible")?;
        let _ = sock.set_nodelay(true);
        sock.set_read_timeout(Some(timeout))
            .and_then(|_| sock.set_write_timeout(Some(timeout)))
            .map_err(|e| e.to_string())?;
        let name = ServerName::IpAddress(addr.ip().into());
        let mut conn = ClientConnection::new(Arc::new(client_config()?), name)
            .map_err(|e| format!("TLS : {e}"))?;
        while conn.is_handshaking() {
            conn.complete_io(&mut sock)
                .map_err(|e| format!("TLS : {e}"))?;
        }
        sock.set_read_timeout(Some(POLL))
            .and_then(|_| sock.set_write_timeout(Some(timeout.min(WRITE_TIMEOUT))))
            .map_err(|e| e.to_string())?;
        let stream = StreamOwned::new(conn, sock);
        let shared = Arc::new(Shared {
            pending: Mutex::new(HashMap::new()),
            dead: AtomicBool::new(false),
        });
        let (tx, rx) = mpsc::channel();
        let sh = shared.clone();
        let thread = std::thread::Builder::new()
            .name("chromecast".into())
            .spawn(move || io_loop(stream, rx, sh, timing, handler))
            .map_err(|e| e.to_string())?;
        Ok(Channel {
            out: Mutex::new(tx),
            shared,
            next_id: AtomicU64::new(1),
            timing,
            thread: Mutex::new(Some(thread)),
        })
    }

    pub fn is_dead(&self) -> bool {
        self.shared.dead.load(Ordering::SeqCst)
    }

    /// Envoie un message sans attendre de réponse.
    pub fn send(&self, dest: &str, ns: &str, payload: &Value) -> Result<(), String> {
        if self.is_dead() {
            return Err("connexion perdue".into());
        }
        let m = CastMessage {
            source: SENDER.into(),
            destination: dest.into(),
            namespace: ns.into(),
            payload: payload.to_string(),
        };
        self.out
            .lock()
            .unwrap()
            .send(Out::Msg(m))
            .map_err(|_| "connexion perdue".to_string())
    }

    /// Envoie une requête (un `requestId` lui est donné) et attend sa réponse.
    pub fn request(&self, dest: &str, ns: &str, payload: Value) -> Result<Value, String> {
        self.request_within(dest, ns, payload, self.timing.request)
    }

    /// Requête lente (`Timing::slow`).
    pub fn slow_request(&self, dest: &str, ns: &str, payload: Value) -> Result<Value, String> {
        self.request_within(dest, ns, payload, self.timing.slow)
    }

    fn request_within(
        &self,
        dest: &str,
        ns: &str,
        mut payload: Value,
        wait: Duration,
    ) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        payload["requestId"] = id.into();
        let (tx, rx) = mpsc::channel();
        self.shared.pending.lock().unwrap().insert(id, tx);
        let res = self.send(dest, ns, &payload).and_then(|_| {
            rx.recv_timeout(wait).map_err(|e| match e {
                RecvTimeoutError::Timeout => "pas de réponse".to_string(),
                RecvTimeoutError::Disconnected => "connexion perdue".to_string(),
            })
        });
        self.shared.pending.lock().unwrap().remove(&id);
        res
    }

    /// Arrête le fil après l'envoi de ce qui est déjà en file.
    pub fn shutdown(&self) {
        let _ = self.out.lock().unwrap().send(Out::Stop);
        if let Some(t) = self.thread.lock().unwrap().take() {
            let _ = t.join();
        }
    }
}

impl Drop for Channel {
    fn drop(&mut self) {
        let _ = self.out.lock().unwrap().send(Out::Stop);
    }
}

fn io_loop(
    mut s: StreamOwned<ClientConnection, TcpStream>,
    rx: Receiver<Out>,
    shared: Arc<Shared>,
    timing: Timing,
    handler: Handler,
) {
    let mut frames = Frames::default();
    let mut last_rx = Instant::now();
    let mut last_ping = Instant::now();
    let res: Result<(), String> = (|| loop {
        loop {
            match rx.try_recv() {
                Ok(Out::Msg(m)) => write_msg(&mut s, &m)?,
                Ok(Out::Stop) | Err(TryRecvError::Disconnected) => {
                    s.conn.send_close_notify();
                    let _ = s.flush();
                    return Ok(());
                }
                Err(TryRecvError::Empty) => break,
            }
        }
        if last_ping.elapsed() >= timing.ping {
            write_msg(&mut s, &heartbeat(SENDER, RECEIVER, "PING"))?;
            last_ping = Instant::now();
        }
        if last_rx.elapsed() >= timing.dead {
            return Err("silence".into());
        }
        if !read_available(&mut s, &mut frames).map_err(|e| e.to_string())? {
            return Err("connexion fermée".into());
        }
        while let Some(m) = frames.next_message()? {
            last_rx = Instant::now();
            let v: Value = serde_json::from_str(&m.payload).unwrap_or(Value::Null);
            if m.namespace == NS_HEARTBEAT {
                if v["type"] == "PING" {
                    write_msg(&mut s, &heartbeat(&m.destination, &m.source, "PONG"))?;
                }
                continue;
            }
            handler(&m, &v);
            if let Some(id) = v["requestId"].as_u64().filter(|&id| id != 0) {
                if let Some(tx) = shared.pending.lock().unwrap().remove(&id) {
                    let _ = tx.send(v);
                }
            }
        }
    })();
    if let Err(e) = res {
        log::warn!("chromecast : {e}");
    }
    shared.dead.store(true, Ordering::SeqCst);
    // Les attentes en cours se réveillent sur « connexion perdue ».
    shared.pending.lock().unwrap().clear();
}

fn heartbeat(source: &str, destination: &str, kind: &str) -> CastMessage {
    CastMessage {
        source: source.into(),
        destination: destination.into(),
        namespace: NS_HEARTBEAT.into(),
        payload: json!({ "type": kind }).to_string(),
    }
}

/// Écrit une trame complète.
pub fn write_msg<W: Write>(w: &mut W, m: &CastMessage) -> Result<(), String> {
    w.write_all(&encode(m))
        .and_then(|_| w.flush())
        .map_err(|e| e.to_string())
}

/// Lit ce qui est disponible ; `Ok(false)` : fin de connexion. Un délai de
/// lecture écoulé n'est pas une erreur.
pub fn read_available<R: Read>(r: &mut R, frames: &mut Frames) -> io::Result<bool> {
    let mut tmp = [0u8; 8192];
    match r.read(&mut tmp) {
        Ok(0) => Ok(false),
        Ok(n) => {
            frames.buf.extend_from_slice(&tmp[..n]);
            Ok(true)
        }
        Err(e)
            if matches!(
                e.kind(),
                ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
            ) =>
        {
            Ok(true)
        }
        Err(e) => Err(e),
    }
}

/// Tampon de réception : découpe les trames (longueur big-endian sur 4 octets).
#[derive(Default)]
pub struct Frames {
    buf: Vec<u8>,
}

impl Frames {
    pub fn next_message(&mut self) -> Result<Option<CastMessage>, String> {
        let Some(head) = self.buf.get(..4) else {
            return Ok(None);
        };
        let len = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        if len > MAX_FRAME {
            return Err("trame trop grande".into());
        }
        if self.buf.len() < 4 + len {
            return Ok(None);
        }
        let m = decode(&self.buf[4..4 + len]);
        self.buf.drain(..4 + len);
        m.map(Some)
    }
}

/// Fournisseur ring (pas d'aws-lc ni d'OpenSSL) : déprécié pour l'absence
/// d'échange post-quantique, que les Chromecast ne proposent pas.
#[allow(deprecated)]
pub(crate) fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn client_config() -> Result<ClientConfig, String> {
    let provider = provider();
    Ok(ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AcceptAny(provider)))
        .with_no_client_auth())
}

/// Le certificat d'un Chromecast n'est pas vérifiable : tout est accepté, seules
/// les signatures de la poignée de main sont contrôlées.
#[derive(Debug)]
struct AcceptAny(Arc<CryptoProvider>);

impl ServerCertVerifier for AcceptAny {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_wait_for_a_whole_frame() {
        let m = CastMessage {
            source: "a".into(),
            destination: "b".into(),
            namespace: NS_MEDIA.into(),
            payload: "{}".into(),
        };
        let bytes = encode(&m);
        let mut f = Frames::default();
        f.buf.extend_from_slice(&bytes[..5]);
        assert_eq!(f.next_message().unwrap(), None);
        f.buf.extend_from_slice(&bytes[5..]);
        f.buf.extend_from_slice(&bytes);
        assert_eq!(f.next_message().unwrap(), Some(m.clone()));
        assert_eq!(f.next_message().unwrap(), Some(m));
        assert_eq!(f.next_message().unwrap(), None);
    }

    #[test]
    fn oversized_frame_is_refused() {
        let mut f = Frames::default();
        f.buf
            .extend_from_slice(&((MAX_FRAME as u32) + 1).to_be_bytes());
        assert!(f.next_message().is_err());
    }
}
