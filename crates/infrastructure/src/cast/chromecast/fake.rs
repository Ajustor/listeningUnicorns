//! Faux Chromecast pour les tests : serveur TLS local (certificat autosigné)
//! qui répond au protocole Cast comme le récepteur multimédia par défaut.

use super::channel::{
    provider, read_available, write_msg, Frames, NS_CONNECTION, NS_HEARTBEAT, NS_MEDIA,
    NS_RECEIVER, RECEIVER, SENDER,
};
use super::codec::CastMessage;
use domain::entities::cast::{CastDevice, DeviceKind};
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use serde_json::{json, Value};
use std::io::ErrorKind;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SESSION: &str = "fake-session";
const TRANSPORT: &str = "fake-transport";

struct Item {
    id: i64,
    media: Value,
}

struct State {
    received: Vec<Value>,
    /// `(appId, sessionId, transportId)` de l'app qui tourne.
    app: Option<(String, String, String)>,
    volume: f32,
    loaded: bool,
    items: Vec<Item>,
    current: Option<i64>,
    next_item_id: i64,
    media_session_id: i64,
    player_state: String,
    idle_reason: Option<String>,
    current_time: f64,
    refuse_queue: bool,
    /// Toute LOAD reçoit `LOAD_FAILED` (média illisible ou introuvable).
    fail_load: bool,
    silent: bool,
    /// Commandes multimédia auxquelles répondre `{"type": "ERROR"}`.
    failing: Vec<String>,
    /// Messages spontanés à envoyer au client.
    push: Vec<CastMessage>,
}

pub struct FakeChromecast {
    port: u16,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
}

impl FakeChromecast {
    pub fn start() -> FakeChromecast {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(Mutex::new(State {
            received: Vec::new(),
            app: None,
            volume: 1.0,
            loaded: false,
            items: Vec::new(),
            current: None,
            next_item_id: 1,
            media_session_id: 0,
            player_state: "IDLE".into(),
            idle_reason: None,
            current_time: 0.0,
            refuse_queue: false,
            fail_load: false,
            silent: false,
            failing: Vec::new(),
            push: Vec::new(),
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let config = Arc::new(server_config());
        let (st, sp) = (state.clone(), stop.clone());
        std::thread::spawn(move || {
            while !sp.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((sock, _)) => {
                        let (st, sp, config) = (st.clone(), sp.clone(), config.clone());
                        std::thread::spawn(move || serve(sock, config, st, sp));
                    }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => return,
                }
            }
        });
        FakeChromecast { port, state, stop }
    }

    pub fn device(&self) -> CastDevice {
        CastDevice {
            id: "fake-chromecast".into(),
            name: "Faux Chromecast".into(),
            host: "127.0.0.1".into(),
            port: self.port,
            proto: 0,
            kind: DeviceKind::Chromecast,
        }
    }

    /// Charges reçues, sans PING/PONG.
    pub fn received(&self) -> Vec<Value> {
        self.state.lock().unwrap().received.clone()
    }

    pub fn session_id(&self) -> String {
        SESSION.into()
    }

    /// État du lecteur. IDLE avec FINISHED ou ERROR : annoncé une fois, puis
    /// la session multimédia se termine (`status: []`), comme sur l'appareil.
    pub fn set_player_state(&self, state: &str, idle_reason: Option<&str>) {
        let mut s = self.state.lock().unwrap();
        s.player_state = state.into();
        s.idle_reason = idle_reason.map(Into::into);
        if state == "IDLE" && matches!(idle_reason, Some("FINISHED" | "ERROR")) {
            s.end_media_session();
        }
    }

    /// File actuelle : `(itemId, contentId)`.
    pub fn queue(&self) -> Vec<(i64, String)> {
        let s = self.state.lock().unwrap();
        s.items
            .iter()
            .map(|i| {
                (
                    i.id,
                    i.media["contentId"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                )
            })
            .collect()
    }

    /// La commande multimédia `kind` reçoit désormais `{"type": "ERROR"}`.
    pub fn fail_command(&self, kind: &str) {
        self.state.lock().unwrap().failing.push(kind.into());
    }

    /// Passe à l'élément suivant de la file ; sans suivant : IDLE / FINISHED.
    pub fn advance(&self) {
        let mut s = self.state.lock().unwrap();
        let pos = s
            .current
            .and_then(|c| s.items.iter().position(|i| i.id == c));
        match pos.and_then(|p| s.items.get(p + 1)).map(|i| i.id) {
            Some(next) => {
                s.current = Some(next);
                s.player_state = "PLAYING".into();
                s.idle_reason = None;
            }
            None => {
                s.current = None;
                s.player_state = "IDLE".into();
                s.idle_reason = Some("FINISHED".into());
                s.current_time = 0.0;
                s.end_media_session();
                return;
            }
        }
        s.current_time = 0.0;
    }

    /// Une autre app remplace la nôtre.
    pub fn take_over(&self) {
        let mut s = self.state.lock().unwrap();
        s.app = Some((
            "233637DE".into(),
            "other-session".into(),
            "other-transport".into(),
        ));
        s.loaded = false;
        s.items.clear();
        s.current = None;
        let status = s.receiver_status(Value::from(0));
        s.push.push(CastMessage {
            source: RECEIVER.into(),
            destination: "*".into(),
            namespace: NS_RECEIVER.into(),
            payload: status.to_string(),
        });
        s.push.push(CastMessage {
            source: TRANSPORT.into(),
            destination: SENDER.into(),
            namespace: NS_CONNECTION.into(),
            payload: json!({ "type": "CLOSE" }).to_string(),
        });
    }

    /// Les LOAD suivantes sont refusées (`LOAD_FAILED`), comme celle d'un
    /// média que l'appareil ne sait pas lire.
    pub fn fail_load(&self, fail: bool) {
        self.state.lock().unwrap().fail_load = fail;
    }

    pub fn refuse_queue(&self, refuse: bool) {
        self.state.lock().unwrap().refuse_queue = refuse;
    }

    /// Plus rien n'est écrit, PONG compris.
    pub fn go_silent(&self) {
        self.state.lock().unwrap().silent = true;
    }

    /// Volume changé sur l'appareil (télécommande) : annoncé spontanément.
    pub fn set_volume(&self, level: f32) {
        let mut s = self.state.lock().unwrap();
        s.volume = level;
        let status = s.receiver_status(Value::from(0));
        s.push.push(CastMessage {
            source: RECEIVER.into(),
            destination: "*".into(),
            namespace: NS_RECEIVER.into(),
            payload: status.to_string(),
        });
    }

    pub fn volume(&self) -> f32 {
        self.state.lock().unwrap().volume
    }
}

impl Drop for FakeChromecast {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn server_config() -> ServerConfig {
    let ck = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let cert = ck.cert.der().clone();
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(ck.key_pair.serialize_der()));
    ServerConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)
        .unwrap()
}

fn serve(
    sock: TcpStream,
    config: Arc<ServerConfig>,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
) {
    let _ = sock.set_nonblocking(false);
    if sock
        .set_read_timeout(Some(Duration::from_millis(20)))
        .is_err()
    {
        return;
    }
    let Ok(conn) = ServerConnection::new(config) else {
        return;
    };
    let mut s = StreamOwned::new(conn, sock);
    let deadline = Instant::now() + Duration::from_secs(5);
    while s.conn.is_handshaking() {
        match s.conn.complete_io(&mut s.sock) {
            Ok(_) => {}
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                if Instant::now() > deadline {
                    return;
                }
            }
            Err(_) => return,
        }
    }
    let mut frames = Frames::default();
    let flush = |s: &mut StreamOwned<ServerConnection, TcpStream>| -> Result<(), String> {
        let (push, silent) = {
            let mut st = state.lock().unwrap();
            (std::mem::take(&mut st.push), st.silent)
        };
        if !silent {
            for m in &push {
                write_msg(s, m)?;
            }
        }
        Ok(())
    };
    while !stop.load(Ordering::SeqCst) {
        if flush(&mut s).is_err() {
            return;
        }
        match read_available(&mut s, &mut frames) {
            Ok(true) => {}
            _ => return,
        }
        loop {
            let m = match frames.next_message() {
                Ok(Some(m)) => m,
                Ok(None) => break,
                Err(_) => return,
            };
            // Les messages spontanés précèdent la réponse.
            if flush(&mut s).is_err() {
                return;
            }
            let (replies, silent) = {
                let mut st = state.lock().unwrap();
                (st.handle(&m), st.silent)
            };
            if silent {
                continue;
            }
            for r in &replies {
                if write_msg(&mut s, r).is_err() {
                    return;
                }
            }
        }
    }
}

impl State {
    /// Annonce spontanée du statut courant, puis fin de la session multimédia.
    fn end_media_session(&mut self) {
        let status = self.media_status(Value::from(0));
        self.push.push(CastMessage {
            source: TRANSPORT.into(),
            destination: "*".into(),
            namespace: NS_MEDIA.into(),
            payload: status.to_string(),
        });
        self.loaded = false;
    }

    fn handle(&mut self, m: &CastMessage) -> Vec<CastMessage> {
        let v: Value = serde_json::from_str(&m.payload).unwrap_or(Value::Null);
        let kind = v["type"].as_str().unwrap_or("").to_string();
        let reply = |ns: &str, payload: Value| {
            vec![CastMessage {
                source: m.destination.clone(),
                destination: m.source.clone(),
                namespace: ns.into(),
                payload: payload.to_string(),
            }]
        };
        if m.namespace == NS_HEARTBEAT {
            return if kind == "PING" {
                reply(NS_HEARTBEAT, json!({ "type": "PONG" }))
            } else {
                Vec::new()
            };
        }
        self.received.push(v.clone());
        let rid = v["requestId"].clone();
        match (m.namespace.as_str(), kind.as_str()) {
            (NS_RECEIVER, "GET_STATUS") => reply(NS_RECEIVER, self.receiver_status(rid)),
            (NS_RECEIVER, "LAUNCH") => {
                let app = v["appId"].as_str().unwrap_or_default().to_string();
                self.app = Some((app, SESSION.into(), TRANSPORT.into()));
                reply(NS_RECEIVER, self.receiver_status(rid))
            }
            (NS_RECEIVER, "SET_VOLUME") => {
                if let Some(l) = v["volume"]["level"].as_f64() {
                    self.volume = l as f32;
                }
                reply(NS_RECEIVER, self.receiver_status(rid))
            }
            (NS_RECEIVER, "STOP") => {
                self.app = None;
                self.loaded = false;
                self.items.clear();
                self.current = None;
                reply(NS_RECEIVER, self.receiver_status(rid))
            }
            (NS_MEDIA, _) if self.failing.contains(&kind) => {
                reply(NS_MEDIA, json!({ "type": "ERROR", "requestId": rid }))
            }
            (NS_MEDIA, _) => reply(NS_MEDIA, self.media(&kind, &v, rid)),
            _ => Vec::new(),
        }
    }

    fn receiver_status(&self, rid: Value) -> Value {
        let apps: Vec<Value> = self
            .app
            .iter()
            .map(|(id, s, t)| {
                json!({
                    "appId": id,
                    "sessionId": s,
                    "transportId": t,
                    "displayName": "Default Media Receiver",
                })
            })
            .collect();
        json!({
            "type": "RECEIVER_STATUS",
            "requestId": rid,
            "status": {
                "applications": apps,
                "volume": { "level": self.volume, "muted": false },
            },
        })
    }

    fn media(&mut self, kind: &str, v: &Value, rid: Value) -> Value {
        let invalid =
            json!({ "type": "INVALID_REQUEST", "requestId": rid, "reason": "INVALID_PARAMS" });
        match kind {
            "LOAD" => {
                if self.fail_load {
                    self.loaded = false;
                    self.items.clear();
                    self.current = None;
                    return json!({ "type": "LOAD_FAILED", "requestId": rid });
                }
                if v.get("queueData").is_some() && self.refuse_queue {
                    return invalid;
                }
                let medias: Vec<Value> = match v["queueData"]["items"].as_array() {
                    Some(items) => items.iter().map(|i| i["media"].clone()).collect(),
                    None => vec![v["media"].clone()],
                };
                self.items = medias
                    .into_iter()
                    .map(|media| {
                        let id = self.next_item_id;
                        self.next_item_id += 1;
                        Item { id, media }
                    })
                    .collect();
                self.current = self.items.first().map(|i| i.id);
                self.media_session_id += 1;
                self.loaded = true;
                self.player_state = if v["autoplay"] == false {
                    "PAUSED"
                } else {
                    "PLAYING"
                }
                .into();
                self.idle_reason = None;
                self.current_time = v["currentTime"].as_f64().unwrap_or(0.0);
            }
            "GET_STATUS" => {}
            "QUEUE_GET_ITEM_IDS" => {
                let ids: Vec<i64> = self.items.iter().map(|i| i.id).collect();
                return json!({ "type": "QUEUE_ITEM_IDS", "requestId": rid, "itemIds": ids });
            }
            "QUEUE_REMOVE" => {
                let gone: Vec<i64> = v["itemIds"]
                    .as_array()
                    .map(|a| a.iter().filter_map(Value::as_i64).collect())
                    .unwrap_or_default();
                self.items.retain(|i| !gone.contains(&i.id));
            }
            "QUEUE_INSERT" => {
                if self.refuse_queue {
                    return invalid;
                }
                for item in v["items"].as_array().into_iter().flatten() {
                    let id = self.next_item_id;
                    self.next_item_id += 1;
                    self.items.push(Item {
                        id,
                        media: item["media"].clone(),
                    });
                }
            }
            "PLAY" => self.player_state = "PLAYING".into(),
            "PAUSE" => self.player_state = "PAUSED".into(),
            "SEEK" => self.current_time = v["currentTime"].as_f64().unwrap_or(0.0),
            _ => return invalid,
        }
        self.media_status(rid)
    }

    fn media_status(&self, rid: Value) -> Value {
        if !self.loaded {
            return json!({ "type": "MEDIA_STATUS", "requestId": rid, "status": [] });
        }
        let mut st = json!({
            "mediaSessionId": self.media_session_id,
            "playerState": self.player_state,
            "currentTime": self.current_time,
            "items": self.items.iter().map(|i| json!({ "itemId": i.id, "media": i.media })).collect::<Vec<_>>(),
            "volume": { "level": self.volume, "muted": false },
        });
        if let Some(r) = &self.idle_reason {
            st["idleReason"] = json!(r);
        }
        if let Some(item) = self
            .current
            .and_then(|c| self.items.iter().find(|i| i.id == c))
        {
            st["currentItemId"] = json!(item.id);
            st["media"] = item.media.clone();
        }
        json!({ "type": "MEDIA_STATUS", "requestId": rid, "status": [st] })
    }
}
