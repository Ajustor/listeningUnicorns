//! Client du protocole Cast : parle au récepteur multimédia par défaut d'un Chromecast.

pub use super::channel::Timing;
use super::channel::{Channel, NS_CONNECTION, NS_MEDIA, NS_RECEIVER, RECEIVER};
use super::codec::CastMessage;
use application::ports::cast_port::{CastClientPort, DEVICE_REFUSAL};
use domain::entities::cast::{
    CastControl, CastDevice, CastMedia, CastState, CastStatus, ControlAction,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Récepteur multimédia par défaut de Google.
pub const APP_ID: &str = "CC1AD845";

const MEDIA_STATUS: &str = "MEDIA_STATUS";
const RECEIVER_STATUS: &str = "RECEIVER_STATUS";

/// Ce que l'on sait de la session, tenu à jour par chaque message reçu
/// (réponses et annonces spontanées).
#[derive(Default)]
struct Session {
    transport_id: Option<String>,
    session_id: Option<String>,
    volume: f32,
    taken_over: bool,
    media_session_id: Option<i64>,
    /// `contentId` de chaque élément de file vu passer.
    items: HashMap<i64, String>,
    /// `contentId` de l'élément courant (dernier connu).
    current: Option<String>,
    /// Fin annoncée (`Ended` ou `Error`) : l'appareil ne l'annonce qu'une fois,
    /// puis sa session multimédia disparaît (`status: []`).
    ended: Option<CastState>,
}

impl Session {
    fn on_message(&mut self, m: &CastMessage, v: &Value) {
        match (m.namespace.as_str(), v["type"].as_str()) {
            (NS_RECEIVER, Some(RECEIVER_STATUS)) => self.on_receiver(&v["status"]),
            (NS_CONNECTION, Some("CLOSE")) => {
                if self.transport_id.as_deref() == Some(m.source.as_str()) {
                    self.taken_over = true;
                }
            }
            (NS_MEDIA, Some(MEDIA_STATUS)) => match v["status"].get(0) {
                Some(st) => self.on_media(st),
                None => self.media_session_id = None,
            },
            _ => {}
        }
    }

    fn on_receiver(&mut self, st: &Value) {
        if let Some(level) = st["volume"]["level"].as_f64() {
            self.volume = level as f32;
        }
        let Some(ours) = &self.session_id else {
            return;
        };
        let apps = st["applications"].as_array();
        let still_ours = apps.is_some_and(|a| a.iter().any(|app| app["sessionId"] == **ours));
        if !still_ours {
            self.taken_over = true;
        }
    }

    fn on_media(&mut self, st: &Value) {
        self.media_session_id = st["mediaSessionId"].as_i64();
        for item in st["items"].as_array().into_iter().flatten() {
            if let (Some(id), Some(url)) =
                (item["itemId"].as_i64(), item["media"]["contentId"].as_str())
            {
                self.items.insert(id, url.to_string());
            }
        }
        let current_id = st["currentItemId"].as_i64();
        if let Some(url) = st["media"]["contentId"].as_str() {
            if let Some(id) = current_id {
                self.items.insert(id, url.to_string());
            }
            self.current = Some(url.to_string());
        } else if let Some(url) = current_id.and_then(|id| self.items.get(&id)) {
            self.current = Some(url.clone());
        }
        self.ended = match player_state(st) {
            s @ (CastState::Ended | CastState::Error) => Some(s),
            _ => None,
        };
    }
}

pub struct ChromecastClient {
    channel: Channel,
    session: Arc<Mutex<Session>>,
}

impl ChromecastClient {
    /// TLS, CONNECT au récepteur, LAUNCH du récepteur multimédia (ou reprise
    /// s'il tourne déjà), CONNECT à son transport.
    pub fn connect(
        device: &CastDevice,
        timeout: Duration,
    ) -> Result<Arc<ChromecastClient>, String> {
        Self::connect_with(device, timeout, Timing::PRODUCTION)
    }

    /// Comme `connect`, avec des délais choisis (tests).
    pub fn connect_with(
        device: &CastDevice,
        timeout: Duration,
        timing: Timing,
    ) -> Result<Arc<ChromecastClient>, String> {
        let session = Arc::new(Mutex::new(Session {
            volume: 1.0,
            ..Session::default()
        }));
        let s = session.clone();
        let channel = Channel::open(
            &device.host,
            device.port,
            timeout,
            timing,
            Box::new(move |m, v| s.lock().unwrap().on_message(m, v)),
        )?;
        channel.send(RECEIVER, NS_CONNECTION, &json!({ "type": "CONNECT" }))?;
        let deadline = Instant::now() + timeout;
        let mut launched = false;
        let (session_id, transport_id) = loop {
            let v = channel.request(RECEIVER, NS_RECEIVER, json!({ "type": "GET_STATUS" }))?;
            expect(&v, RECEIVER_STATUS)?;
            if let Some(app) = our_app(&v) {
                break app;
            }
            if Instant::now() >= deadline {
                return Err("le récepteur ne démarre pas".into());
            }
            if launched {
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }
            launched = true;
            // La réponse peut tarder le temps du démarrage : on interroge ensuite.
            if let Ok(v) = channel.slow_request(
                RECEIVER,
                NS_RECEIVER,
                json!({ "type": "LAUNCH", "appId": APP_ID }),
            ) {
                expect(&v, RECEIVER_STATUS)?;
                if let Some(app) = our_app(&v) {
                    break app;
                }
            }
        };
        channel.send(&transport_id, NS_CONNECTION, &json!({ "type": "CONNECT" }))?;
        {
            let mut s = session.lock().unwrap();
            s.session_id = Some(session_id);
            s.transport_id = Some(transport_id);
        }
        Ok(Arc::new(ChromecastClient { channel, session }))
    }

    /// CLOSE sur le transport puis fin du fil du canal.
    pub fn close(&self) {
        if let Some(t) = self.session.lock().unwrap().transport_id.clone() {
            let _ = self
                .channel
                .send(&t, NS_CONNECTION, &json!({ "type": "CLOSE" }));
        }
        self.channel.shutdown();
    }

    fn transport(&self) -> Result<String, String> {
        self.session
            .lock()
            .unwrap()
            .transport_id
            .clone()
            .ok_or_else(|| "pas de session".into())
    }

    /// Requête multimédia ; la réponse doit être de type `expected`.
    fn media_request(&self, payload: Value, expected: &str, slow: bool) -> Result<Value, String> {
        let transport = self.transport()?;
        let v = if slow {
            self.channel.slow_request(&transport, NS_MEDIA, payload)?
        } else {
            self.channel.request(&transport, NS_MEDIA, payload)?
        };
        expect(&v, expected)?;
        Ok(v)
    }

    fn media_session_id(&self) -> Result<i64, String> {
        if let Some(id) = self.session.lock().unwrap().media_session_id {
            return Ok(id);
        }
        let v = self.media_request(json!({ "type": "GET_STATUS" }), MEDIA_STATUS, false)?;
        v["status"][0]["mediaSessionId"]
            .as_i64()
            .ok_or_else(|| "aucun média en cours".into())
    }

    fn media_command(&self, kind: &str, extra: Value) -> Result<(), String> {
        let mut payload = json!({ "type": kind, "mediaSessionId": self.media_session_id()? });
        if let (Some(p), Some(e)) = (payload.as_object_mut(), extra.as_object()) {
            p.extend(e.clone());
        }
        self.media_request(payload, MEDIA_STATUS, false).map(|_| ())
    }

    fn receiver_request(&self, payload: Value) -> Result<(), String> {
        let v = self.channel.request(RECEIVER, NS_RECEIVER, payload)?;
        expect(&v, RECEIVER_STATUS)
    }

    fn taken_over_status(&self, volume: f32) -> CastStatus {
        CastStatus {
            state: CastState::TakenOver,
            position_ms: 0,
            volume,
            track_url: None,
            error: None,
        }
    }
}

impl Drop for ChromecastClient {
    fn drop(&mut self) {
        self.channel.shutdown();
    }
}

impl CastClientPort for ChromecastClient {
    fn cast(&self, media: &CastMedia) -> Result<(), String> {
        {
            let mut s = self.session.lock().unwrap();
            s.ended = None;
            s.current = None;
        }
        let current = media_json(media);
        let start = media.position_ms as f64 / 1000.0;
        let load = json!({
            "type": "LOAD",
            "media": current,
            "currentTime": start,
            "autoplay": media.playing,
        });
        // Une file seulement si le type du suivant est connu.
        if let (Some(next), Some(next_type)) = (&media.next_url, &media.next_content_type) {
            let mut queued = load.clone();
            queued["queueData"] = json!({
                "items": [
                    { "media": current, "autoplay": true, "startTime": start },
                    { "media": next_json(next, next_type), "autoplay": true },
                ],
                "startIndex": 0,
            });
            let transport = self.transport()?;
            let v = self.channel.slow_request(&transport, NS_MEDIA, queued)?;
            match v["type"].as_str() {
                Some(MEDIA_STATUS) => return Ok(()),
                // File refusée : une LOAD simple suit.
                Some("INVALID_REQUEST") => {}
                _ => return Err(refused(&v)),
            }
        }
        self.media_request(load, MEDIA_STATUS, true).map(|_| ())
    }

    fn set_next(&self, next: Option<&CastMedia>) -> Result<(), String> {
        let st = self.media_request(json!({ "type": "GET_STATUS" }), MEDIA_STATUS, false)?;
        let msid = st["status"][0]["mediaSessionId"]
            .as_i64()
            .ok_or("aucun média en cours")?;
        let current = st["status"][0]["currentItemId"].as_i64();
        let ids = self.media_request(
            json!({ "type": "QUEUE_GET_ITEM_IDS", "mediaSessionId": msid }),
            "QUEUE_ITEM_IDS",
            false,
        )?;
        let ids: Vec<i64> = ids["itemIds"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_i64).collect())
            .unwrap_or_default();
        let after: Vec<i64> = current
            .and_then(|c| ids.iter().position(|&i| i == c))
            .map(|p| ids[p + 1..].to_vec())
            .unwrap_or_default();
        if !after.is_empty() {
            self.media_request(
                json!({ "type": "QUEUE_REMOVE", "mediaSessionId": msid, "itemIds": after }),
                MEDIA_STATUS,
                true,
            )?;
        }
        if let Some(m) = next {
            self.media_request(
                json!({
                    "type": "QUEUE_INSERT",
                    "mediaSessionId": msid,
                    "items": [{ "media": media_json(m), "autoplay": true }],
                }),
                MEDIA_STATUS,
                true,
            )?;
        }
        Ok(())
    }

    fn control(&self, c: &CastControl) -> Result<(), String> {
        match c.action {
            ControlAction::Play => self.media_command("PLAY", json!({})),
            ControlAction::Pause => self.media_command("PAUSE", json!({})),
            ControlAction::Seek => self.media_command(
                "SEEK",
                json!({ "currentTime": c.value.unwrap_or(0.0) / 1000.0 }),
            ),
            ControlAction::Volume => self.receiver_request(json!({
                "type": "SET_VOLUME",
                "volume": { "level": c.value.unwrap_or(1.0).clamp(0.0, 1.0) },
            })),
            ControlAction::Stop => {
                // Plus notre session : son départ n'est pas une prise par une autre app.
                let sid = self.session.lock().unwrap().session_id.take();
                let Some(sid) = sid else {
                    return Ok(());
                };
                self.receiver_request(json!({ "type": "STOP", "sessionId": sid }))
            }
        }
    }

    fn status(&self) -> Result<CastStatus, String> {
        if self.channel.is_dead() {
            return Err("connexion perdue".into());
        }
        {
            let s = self.session.lock().unwrap();
            if s.taken_over {
                return Ok(self.taken_over_status(s.volume));
            }
        }
        let v = self.media_request(json!({ "type": "GET_STATUS" }), MEDIA_STATUS, false)?;
        // Le fil du canal a déjà traité ce statut (et ce qui l'a précédé).
        let s = self.session.lock().unwrap();
        if s.taken_over {
            return Ok(self.taken_over_status(s.volume));
        }
        let error = |state| {
            (state == CastState::Error).then(|| "lecture impossible sur l'appareil".to_string())
        };
        let Some(st) = v["status"].get(0) else {
            // Session multimédia terminée : une fin annoncée reste une fin.
            let (state, track_url) = match s.ended {
                Some(e) => (e, s.current.clone()),
                None => (CastState::Stopped, None),
            };
            return Ok(CastStatus {
                state,
                position_ms: 0,
                volume: s.volume,
                track_url,
                error: error(state),
            });
        };
        let state = player_state(st);
        Ok(CastStatus {
            state,
            position_ms: (st["currentTime"].as_f64().unwrap_or(0.0).max(0.0) * 1000.0) as u64,
            volume: s.volume,
            track_url: s.current.clone(),
            error: error(state),
        })
    }
}

fn player_state(st: &Value) -> CastState {
    match (st["playerState"].as_str(), st["idleReason"].as_str()) {
        (Some("PLAYING" | "BUFFERING"), _) => CastState::Playing,
        (Some("PAUSED"), _) => CastState::Paused,
        (Some("IDLE"), Some("FINISHED")) => CastState::Ended,
        (Some("IDLE"), Some("ERROR")) => CastState::Error,
        (Some("IDLE"), Some(_)) => CastState::Stopped,
        // IDLE sans motif : le média est encore en cours de chargement.
        (Some("IDLE" | "LOADING"), None) => CastState::Loading,
        _ => CastState::Stopped,
    }
}

/// `(sessionId, transportId)` de notre app si elle tourne.
fn our_app(v: &Value) -> Option<(String, String)> {
    v["status"]["applications"]
        .as_array()?
        .iter()
        .find(|a| a["appId"] == APP_ID)
        .and_then(|a| {
            Some((
                a["sessionId"].as_str()?.to_string(),
                a["transportId"].as_str()?.to_string(),
            ))
        })
}

/// Message d'erreur d'une réponse inattendue (type seulement : ni URL ni jeton).
fn refused(v: &Value) -> String {
    let kind: String = v["type"]
        .as_str()
        .unwrap_or("?")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .take(40)
        .collect();
    format!("{DEVICE_REFUSAL} ({kind})")
}

/// Toute réponse d'un autre type que celui attendu est un refus.
fn expect(v: &Value, expected: &str) -> Result<(), String> {
    if v["type"] == expected {
        Ok(())
    } else {
        Err(refused(v))
    }
}

fn media_json(m: &CastMedia) -> Value {
    let mut metadata = json!({
        "metadataType": 3,
        "title": m.title,
        "artist": m.artist,
        "albumName": m.album,
    });
    if let Some(cover) = &m.cover_url {
        metadata["images"] = json!([{ "url": cover }]);
    }
    json!({
        "contentId": m.url,
        "contentType": m.content_type.as_deref().unwrap_or("audio/mpeg"),
        "streamType": "BUFFERED",
        "metadata": metadata,
    })
}

/// Le suivant n'est connu que par son URL et son type.
fn next_json(url: &str, content_type: &str) -> Value {
    json!({
        "contentId": url,
        "contentType": content_type,
        "streamType": "BUFFERED",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cast::chromecast::fake::FakeChromecast;
    use application::ports::cast_port::CastClientPort;
    use domain::entities::cast::{CastControl, CastMedia, CastState, ControlAction};
    use serde_json::Value;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    const FAST: Timing = Timing {
        ping: Duration::from_millis(200),
        dead: Duration::from_secs(1),
        request: Duration::from_secs(1),
        slow: Duration::from_secs(1),
    };

    fn media(url: &str, next: Option<&str>) -> CastMedia {
        CastMedia {
            url: url.into(),
            next_url: next.map(Into::into),
            title: "Titre".into(),
            artist: "Artiste".into(),
            album: "Album".into(),
            duration_ms: 180_000,
            position_ms: 0,
            playing: true,
            cover_url: Some("http://h/cover".into()),
            content_type: Some("audio/flac".into()),
            next_content_type: next.map(|_| "audio/mpeg".into()),
        }
    }

    fn connect(fake: &FakeChromecast) -> Arc<ChromecastClient> {
        ChromecastClient::connect_with(&fake.device(), Duration::from_secs(2), FAST).unwrap()
    }

    fn of_type(fake: &FakeChromecast, t: &str) -> Vec<Value> {
        fake.received()
            .into_iter()
            .filter(|v| v["type"] == t)
            .collect()
    }

    fn position(fake: &FakeChromecast, t: &str) -> usize {
        fake.received()
            .iter()
            .position(|v| v["type"] == t)
            .unwrap_or_else(|| panic!("{t} non reçu"))
    }

    #[test]
    fn load_plays_with_metadata() {
        let fake = FakeChromecast::start();
        let c = connect(&fake);
        c.cast(&media("http://h/a", None)).unwrap();
        let loads = of_type(&fake, "LOAD");
        assert_eq!(loads.len(), 1);
        let l = &loads[0];
        assert_eq!(l["media"]["contentId"], "http://h/a");
        assert_eq!(l["media"]["contentType"], "audio/flac");
        assert_eq!(l["media"]["metadata"]["title"], "Titre");
        assert_eq!(l["autoplay"], true);
        assert!(l.get("queueData").is_none());
        let st = c.status().unwrap();
        assert_eq!(st.state, CastState::Playing);
        assert_eq!(st.track_url.as_deref(), Some("http://h/a"));
    }

    #[test]
    fn status_before_any_load_is_stopped() {
        let fake = FakeChromecast::start();
        let c = connect(&fake);
        let st = c.status().unwrap();
        assert_eq!(st.state, CastState::Stopped);
        assert_eq!(st.track_url, None);
    }

    #[test]
    fn load_with_next_sends_a_two_item_queue() {
        let fake = FakeChromecast::start();
        let c = connect(&fake);
        c.cast(&media("http://h/a", Some("http://h/b"))).unwrap();
        let loads = of_type(&fake, "LOAD");
        assert_eq!(loads.len(), 1);
        let items = loads[0]["queueData"]["items"].as_array().unwrap().clone();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["media"]["contentId"], "http://h/a");
        assert_eq!(items[1]["media"]["contentId"], "http://h/b");
        assert_eq!(items[1]["media"]["contentType"], "audio/mpeg");
        assert_eq!(c.status().unwrap().track_url.as_deref(), Some("http://h/a"));
    }

    #[test]
    fn next_of_unknown_type_is_not_queued() {
        let fake = FakeChromecast::start();
        let c = connect(&fake);
        let mut m = media("http://h/a", Some("http://h/b"));
        m.next_content_type = None;
        c.cast(&m).unwrap();
        let loads = of_type(&fake, "LOAD");
        assert_eq!(loads.len(), 1);
        assert!(loads[0].get("queueData").is_none());
    }

    #[test]
    fn error_reply_is_an_error() {
        let fake = FakeChromecast::start();
        let c = connect(&fake);
        c.cast(&media("http://h/a", None)).unwrap();
        fake.fail_command("PAUSE");
        let err = c
            .control(&CastControl {
                action: ControlAction::Pause,
                value: None,
            })
            .unwrap_err();
        assert!(!err.contains("http"), "{err}");
    }

    #[test]
    fn queue_refused_falls_back_to_plain_load() {
        let fake = FakeChromecast::start();
        fake.refuse_queue(true);
        let c = connect(&fake);
        c.cast(&media("http://h/a", Some("http://h/b"))).unwrap();
        let loads = of_type(&fake, "LOAD");
        assert_eq!(loads.len(), 2);
        assert!(loads[0].get("queueData").is_some());
        assert!(loads[1].get("queueData").is_none());
        let st = c.status().unwrap();
        assert_eq!(st.state, CastState::Playing);
        assert_eq!(st.track_url.as_deref(), Some("http://h/a"));
    }

    #[test]
    fn set_next_replaces_the_queued_item() {
        let fake = FakeChromecast::start();
        let c = connect(&fake);
        c.cast(&media("http://h/a", Some("http://h/b"))).unwrap();
        let b_id = fake.queue()[1].0;
        c.set_next(Some(&media("http://h/c", None))).unwrap();
        let remove = position(&fake, "QUEUE_REMOVE");
        let insert = position(&fake, "QUEUE_INSERT");
        assert!(remove < insert);
        let removed = &of_type(&fake, "QUEUE_REMOVE")[0];
        assert_eq!(removed["itemIds"], serde_json::json!([b_id]));
        let inserted = &of_type(&fake, "QUEUE_INSERT")[0];
        assert_eq!(inserted["items"][0]["media"]["contentId"], "http://h/c");
        fake.advance();
        assert_eq!(c.status().unwrap().track_url.as_deref(), Some("http://h/c"));
    }

    #[test]
    fn set_next_none_only_removes() {
        let fake = FakeChromecast::start();
        let c = connect(&fake);
        c.cast(&media("http://h/a", Some("http://h/b"))).unwrap();
        c.set_next(None).unwrap();
        assert_eq!(of_type(&fake, "QUEUE_REMOVE").len(), 1);
        assert!(of_type(&fake, "QUEUE_INSERT").is_empty());
        fake.advance();
        assert_eq!(c.status().unwrap().state, CastState::Ended);
    }

    #[test]
    fn load_failed_is_a_device_refusal() {
        let fake = FakeChromecast::start();
        let c = connect(&fake);
        fake.fail_load(true);
        for next in [None, Some("http://h/b")] {
            let err = c.cast(&media("http://h/a", next)).unwrap_err();
            assert!(err.starts_with(DEVICE_REFUSAL), "{err}");
            assert!(err.contains("LOAD_FAILED"), "{err}");
        }
        fake.fail_load(false);
        c.cast(&media("http://h/a", None)).unwrap();
    }

    #[test]
    fn silent_device_is_not_a_refusal() {
        let fake = FakeChromecast::start();
        let c = connect(&fake);
        fake.go_silent();
        let err = c.cast(&media("http://h/a", None)).unwrap_err();
        assert!(!err.starts_with(DEVICE_REFUSAL), "{err}");
    }

    #[test]
    fn refused_set_next_is_an_error() {
        let fake = FakeChromecast::start();
        let c = connect(&fake);
        c.cast(&media("http://h/a", None)).unwrap();
        fake.refuse_queue(true);
        assert!(c.set_next(Some(&media("http://h/c", None))).is_err());
    }

    #[test]
    fn advance_reports_the_next_url() {
        let fake = FakeChromecast::start();
        let c = connect(&fake);
        c.cast(&media("http://h/a", Some("http://h/b"))).unwrap();
        fake.advance();
        let st = c.status().unwrap();
        assert_eq!(st.state, CastState::Playing);
        assert_eq!(st.track_url.as_deref(), Some("http://h/b"));
    }

    #[test]
    fn finished_with_nothing_queued_is_ended() {
        let fake = FakeChromecast::start();
        let c = connect(&fake);
        c.cast(&media("http://h/a", None)).unwrap();
        fake.advance();
        let st = c.status().unwrap();
        assert_eq!(st.state, CastState::Ended);
        assert_eq!(st.track_url.as_deref(), Some("http://h/a"));
        // L'appareil ne l'annonce qu'une fois (`status: []` ensuite) : la fin reste.
        assert_eq!(c.status().unwrap().state, CastState::Ended);
    }

    #[test]
    fn idle_error_is_error() {
        let fake = FakeChromecast::start();
        let c = connect(&fake);
        c.cast(&media("http://h/a", None)).unwrap();
        fake.set_player_state("IDLE", Some("ERROR"));
        let st = c.status().unwrap();
        assert_eq!(st.state, CastState::Error);
        assert!(st.error.is_some());
        assert_eq!(st.track_url.as_deref(), Some("http://h/a"));
        assert_eq!(c.status().unwrap().state, CastState::Error);
    }

    #[test]
    fn controls_map_to_cast_commands() {
        let fake = FakeChromecast::start();
        let c = connect(&fake);
        c.cast(&media("http://h/a", None)).unwrap();
        let ctl = |action, value| c.control(&CastControl { action, value }).unwrap();
        ctl(ControlAction::Pause, None);
        assert_eq!(of_type(&fake, "PAUSE").len(), 1);
        assert_eq!(c.status().unwrap().state, CastState::Paused);
        ctl(ControlAction::Play, None);
        assert_eq!(of_type(&fake, "PLAY").len(), 1);
        assert_eq!(c.status().unwrap().state, CastState::Playing);
        ctl(ControlAction::Seek, Some(12_500.0));
        assert_eq!(of_type(&fake, "SEEK")[0]["currentTime"], 12.5);
        ctl(ControlAction::Volume, Some(0.4));
        assert!((fake.volume() - 0.4).abs() < 1e-6);
        assert!((c.status().unwrap().volume - 0.4).abs() < 1e-6);
        ctl(ControlAction::Stop, None);
        let stop = &of_type(&fake, "STOP")[0];
        assert_eq!(stop["sessionId"], fake.session_id());
    }

    #[test]
    fn another_app_reports_taken_over() {
        let fake = FakeChromecast::start();
        let c = connect(&fake);
        c.cast(&media("http://h/a", None)).unwrap();
        fake.take_over();
        assert_eq!(c.status().unwrap().state, CastState::TakenOver);
    }

    #[test]
    fn silent_device_fails_status() {
        let fake = FakeChromecast::start();
        let c = connect(&fake);
        c.cast(&media("http://h/a", None)).unwrap();
        fake.go_silent();
        let start = Instant::now();
        while c.status().is_ok() {
            assert!(start.elapsed() < Duration::from_secs(16), "toujours vivant");
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    #[test]
    fn close_sends_close_on_the_transport() {
        let fake = FakeChromecast::start();
        let c = connect(&fake);
        c.close();
        let start = Instant::now();
        while of_type(&fake, "CLOSE").is_empty() {
            assert!(start.elapsed() < Duration::from_secs(2), "CLOSE non reçu");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(c.status().is_err());
    }
}
