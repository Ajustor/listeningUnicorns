use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TrackId(pub Uuid);

impl TrackId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }

    /// Id déterministe dérivé du chemin : un re-scan du même fichier produit le même id
    /// (idempotence — évite les doublons en base).
    pub fn from_path(path: &Path) -> Self {
        let s = path.to_string_lossy();
        Self(Uuid::new_v5(&Uuid::NAMESPACE_URL, s.as_bytes()))
    }
}

impl Default for TrackId {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Display for TrackId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrackSource {
    /// Fichier local.
    Local(PathBuf),
    /// Piste distante (YouTube Music…). `url` identifie la ressource, `provider` la source.
    Remote { url: String, provider: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Track {
    pub id: TrackId,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: Option<Duration>,
    #[serde(default = "default_source")]
    pub source: TrackSource,
    pub path: PathBuf,
    pub track_number: Option<u32>,
    pub year: Option<u32>,
    pub genre: Option<String>,
    #[serde(default)]
    pub has_artwork: bool,
}

fn default_source() -> TrackSource {
    TrackSource::Local(PathBuf::new())
}

/// Surcharge non destructive des métadonnées d'une piste (appliquée à la lecture).
/// `None` = garder la valeur de base ; `Some` = valeur affichée.
#[derive(Debug, Clone, Default)]
pub struct TrackOverride {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub track_number: Option<u32>,
    pub year: Option<u32>,
    pub genre: Option<String>,
}

impl Track {
    pub fn new(
        title: impl Into<String>,
        artist: impl Into<String>,
        album: impl Into<String>,
        path: PathBuf,
    ) -> Self {
        Self {
            id: TrackId::new(),
            title: title.into(),
            artist: artist.into(),
            album: album.into(),
            duration: None,
            source: TrackSource::Local(path.clone()),
            path,
            track_number: None,
            year: None,
            genre: None,
            has_artwork: false,
        }
    }

    pub fn duration_str(&self) -> String {
        match self.duration {
            Some(d) => {
                let secs = d.as_secs();
                format!("{}:{:02}", secs / 60, secs % 60)
            }
            None => "--:--".to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn track_id_from_path_is_stable() {
        let a = TrackId::from_path(std::path::Path::new("/music/a.mp3"));
        let b = TrackId::from_path(std::path::Path::new("/music/a.mp3"));
        let c = TrackId::from_path(std::path::Path::new("/music/b.mp3"));
        assert_eq!(a, b, "même chemin => même id");
        assert_ne!(a, c, "chemin différent => id différent");
    }

    #[test]
    fn new_track_defaults_source_local_no_artwork() {
        let t = Track::new("T", "A", "Al", std::path::PathBuf::from("/m/x.mp3"));
        assert_eq!(t.source, TrackSource::Local(std::path::PathBuf::from("/m/x.mp3")));
        assert!(!t.has_artwork);
    }
}
