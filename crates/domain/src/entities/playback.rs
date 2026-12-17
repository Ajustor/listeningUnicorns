//! Ce que le lecteur garde entre deux lancements de l'app.

use serde::{Deserialize, Serialize};

use super::player_state::RepeatMode;
use super::source::RemoteTrack;
use super::track::TrackId;

/// La file, le titre en cours et sa position, l'aléatoire et la répétition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedPlayback {
    /// L'ordre joué.
    pub tracks: Vec<TrackId>,
    /// L'ordre d'origine (différent de `tracks` en aléatoire).
    pub original: Vec<TrackId>,
    /// Le titre en cours, dans `tracks`.
    pub index: Option<usize>,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub position_secs: f64,
    /// Les titres explorés de la file (hors bibliothèque), pour les retrouver.
    #[serde(default)]
    pub explored: Vec<RemoteTrack>,
}
