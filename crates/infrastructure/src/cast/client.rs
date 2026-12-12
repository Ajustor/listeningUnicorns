//! Client HTTP du cast (côté émetteur).

use application::ports::cast_port::CastClientPort;
use domain::entities::cast::{
    CastControl, CastDevice, CastMedia, CastStatus, PairReply, PairRequest,
};
use std::time::Duration;

pub struct HttpCastClient {
    base: String,
    auth: String,
    agent: ureq::Agent,
}

fn base_url(device: &CastDevice) -> String {
    if device.host.contains(':') {
        format!("http://[{}]:{}", device.host, device.port)
    } else {
        format!("http://{}:{}", device.host, device.port)
    }
}

/// Message d'erreur lisible : corps du refus pour un statut, texte sinon.
fn describe(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(code, resp) => {
            let body = resp.into_string().unwrap_or_default();
            if body.trim().is_empty() {
                format!("HTTP {code}")
            } else {
                body
            }
        }
        other => other.to_string(),
    }
}

impl HttpCastClient {
    pub fn new(device: &CastDevice, token: String) -> HttpCastClient {
        HttpCastClient {
            base: base_url(device),
            auth: format!("Bearer {token}"),
            agent: ureq::AgentBuilder::new()
                .timeout(Duration::from_secs(3))
                .build(),
        }
    }
}

impl CastClientPort for HttpCastClient {
    fn cast(&self, media: &CastMedia) -> Result<(), String> {
        self.agent
            .post(&format!("{}/cast", self.base))
            .set("Authorization", &self.auth)
            .send_json(media)
            .map(|_| ())
            .map_err(describe)
    }

    fn control(&self, c: &CastControl) -> Result<(), String> {
        self.agent
            .post(&format!("{}/control", self.base))
            .set("Authorization", &self.auth)
            .send_json(c)
            .map(|_| ())
            .map_err(describe)
    }

    fn status(&self) -> Result<CastStatus, String> {
        self.agent
            .get(&format!("{}/status", self.base))
            .set("Authorization", &self.auth)
            .call()
            .map_err(describe)?
            .into_json()
            .map_err(|e| e.to_string())
    }
}

/// Demande d'appairage : renvoie le jeton, ou le motif du refus.
pub fn pair(device: &CastDevice, me: PairRequest) -> Result<String, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(65))
        .build();
    let reply: PairReply = agent
        .post(&format!("{}/pair", base_url(device)))
        .send_json(&me)
        .map_err(describe)?
        .into_json()
        .map_err(|e| e.to_string())?;
    Ok(reply.token)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cast::server::{CastServer, MediaShare};
    use application::ports::cast_port::CastReceiverPort;
    use domain::entities::cast::{CastState, ControlAction, PairReply};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    #[derive(Default)]
    struct Fake {
        casts: AtomicUsize,
        controls: AtomicUsize,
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
        fn cast(&self, _: CastMedia) -> Result<(), String> {
            self.casts.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn control(&self, _: CastControl) {
            self.controls.fetch_add(1, Ordering::SeqCst);
        }
        fn status(&self) -> CastStatus {
            CastStatus {
                state: CastState::Paused,
                position_ms: 42,
                volume: 0.5,
                track_url: None,
                error: None,
            }
        }
    }

    fn setup(refuse: bool) -> (CastServer, Arc<Fake>, CastDevice) {
        let fake = Arc::new(Fake {
            refuse,
            ..Default::default()
        });
        let server = CastServer::start(fake.clone(), MediaShare::new()).unwrap();
        let dev = CastDevice {
            id: "d".into(),
            name: "Salon".into(),
            host: "127.0.0.1".into(),
            port: server.port(),
            proto: 1,
            kind: Default::default(),
        };
        (server, fake, dev)
    }

    #[test]
    fn client_talks_to_server() {
        let (_s, fake, dev) = setup(false);
        let c = HttpCastClient::new(&dev, "good".into());
        let st = c.status().unwrap();
        assert_eq!(st.state, CastState::Paused);
        assert_eq!(st.position_ms, 42);
        c.cast(&CastMedia {
            url: "u".into(),
            next_url: None,
            title: "t".into(),
            artist: "a".into(),
            album: "b".into(),
            duration_ms: 1,
            position_ms: 0,
            playing: true,
            cover_url: None,
            content_type: None,
            next_content_type: None,
        })
        .unwrap();
        c.control(&CastControl {
            action: ControlAction::Pause,
            value: None,
        })
        .unwrap();
        assert_eq!(fake.casts.load(Ordering::SeqCst), 1);
        assert_eq!(fake.controls.load(Ordering::SeqCst), 1);
        let bad = HttpCastClient::new(&dev, "bad".into());
        assert!(bad.status().is_err());
    }

    #[test]
    fn pair_returns_token_or_reason() {
        let me = PairRequest {
            id: "x".into(),
            name: "Tel".into(),
        };
        let (_s, _f, dev) = setup(false);
        assert_eq!(pair(&dev, me.clone()).unwrap(), "tok");
        let (_s2, _f2, dev2) = setup(true);
        assert_eq!(pair(&dev2, me).unwrap_err(), "refusé par l'utilisateur");
    }
}
