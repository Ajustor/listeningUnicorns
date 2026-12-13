use crate::entities::source::RemoteRef;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TrackId(pub Uuid);

impl TrackId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }

    /// Stable identifier derived from the file path: rescanning the same
    /// library yields the same ids, so tracks are never duplicated.
    pub fn from_path(path: &std::path::Path) -> Self {
        Self::from_name(&path.to_string_lossy())
    }

    /// Identifiant stable (UUID v5, `NAMESPACE_URL`) dérivé d'un nom quelconque.
    pub fn from_name(name: &str) -> Self {
        Self(Uuid::new_v5(&Uuid::NAMESPACE_URL, name.as_bytes()))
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Track {
    pub id: TrackId,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: Option<Duration>,
    pub path: PathBuf,
    pub track_number: Option<u32>,
    pub year: Option<u32>,
    pub genre: Option<String>,
    /// Titre porté par un serveur : `path` est alors vide et la lecture passe par la source.
    #[serde(default)]
    pub remote: Option<RemoteRef>,
}

impl Track {
    pub fn new(
        title: impl Into<String>,
        artist: impl Into<String>,
        album: impl Into<String>,
        path: PathBuf,
    ) -> Self {
        Self {
            id: TrackId::from_path(&path),
            title: title.into(),
            artist: artist.into(),
            album: album.into(),
            duration: None,
            path,
            track_number: None,
            year: None,
            genre: None,
            remote: None,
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

/// A track as last read from its file, with the file's fingerprint: an
/// unchanged fingerprint means the tags need not be read again.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexedTrack {
    pub track: Track,
    /// Modification time, in nanoseconds since the Unix epoch (0: unknown).
    pub modified_ns: u64,
    /// File size in bytes (0: unknown).
    pub size: u64,
}

impl IndexedTrack {
    /// Entry without a fingerprint: never reused.
    pub fn unstamped(track: Track) -> Self {
        Self {
            track,
            modified_ns: 0,
            size: 0,
        }
    }
}
