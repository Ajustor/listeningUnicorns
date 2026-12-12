//! Protocole de cast entre appareils listeningUnicorns (types échangés en JSON).

use serde::{Deserialize, Serialize};

/// Version du protocole de cast.
pub const CAST_PROTO: u32 = 1;

/// Nature d'un appareil de diffusion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceKind {
    #[default]
    Unicorns,
    Chromecast,
}

/// Un appareil de diffusion découvert sur le réseau.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CastDevice {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub proto: u32,
    #[serde(default)]
    pub kind: DeviceKind,
}

/// Demande d'appairage envoyée par l'appareil émetteur.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PairRequest {
    pub id: String,
    pub name: String,
}

/// Réponse d'appairage : le jeton à présenter ensuite.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PairReply {
    pub token: String,
}

/// Le média à jouer sur l'appareil récepteur.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CastMedia {
    pub url: String,
    pub next_url: Option<String>,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: u64,
    pub position_ms: u64,
    pub playing: bool,
    pub cover_url: Option<String>,
    /// Type MIME du fichier (Chromecast) ; absent → `audio/mpeg`.
    #[serde(default)]
    pub content_type: Option<String>,
    /// Type MIME du suivant (`next_url`) ; absent → pas de file envoyée.
    #[serde(default)]
    pub next_content_type: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ControlAction {
    Play,
    Pause,
    Seek,
    Stop,
    Volume,
}

/// Une commande de lecture envoyée au récepteur.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CastControl {
    pub action: ControlAction,
    pub value: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CastState {
    Loading,
    Playing,
    Paused,
    Ended,
    Stopped,
    Error,
    /// L'appareil fait autre chose (autre app ou autre session).
    TakenOver,
}

/// État de lecture rapporté par le récepteur.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CastStatus {
    pub state: CastState,
    pub position_ms: u64,
    pub volume: f32,
    pub track_url: Option<String>,
    pub error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_without_kind_is_unicorns() {
        let d: CastDevice =
            serde_json::from_str(r#"{"id":"a","name":"n","host":"h","port":1,"proto":1}"#).unwrap();
        assert_eq!(d.kind, DeviceKind::Unicorns);
    }

    #[test]
    fn control_action_serializes_lowercase() {
        assert_eq!(
            serde_json::to_string(&ControlAction::Seek).unwrap(),
            "\"seek\""
        );
    }
}
