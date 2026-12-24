use serde::{Deserialize, Serialize};
use std::time::Duration;
use uuid::Uuid;

/// Identifiant d'une source distante (ex. un serveur Subsonic).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SourceId(pub Uuid);

impl SourceId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for SourceId {
    fn default() -> Self {
        Self::new()
    }
}

/// Forme courte (8 premiers caractères hexadécimaux), utilisée dans les chemins.
impl std::fmt::Display for SourceId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let simple = self.0.simple().to_string();
        write!(f, "{}", &simple[..8])
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SourceKind {
    Subsonic,
    Bandcamp,
    Jamendo,
    InternetArchive,
    YouTubeMusic,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub id: SourceId,
    pub kind: SourceKind,
    pub name: String,
    pub base_url: String,
    pub user: String,
    /// Format de téléchargement préféré (clé propre à la source) ; `None` = défaut de la source.
    #[serde(default)]
    pub format: Option<String>,
}

/// Référence stable vers un élément distant : source + identifiant côté serveur.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RemoteRef {
    pub source: SourceId,
    pub item: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemoteArtist {
    pub r#ref: RemoteRef,
    pub name: String,
    pub album_count: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemoteAlbum {
    pub r#ref: RemoteRef,
    pub title: String,
    pub artist: String,
    pub year: Option<u32>,
    pub cover: Option<String>,
    pub track_count: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemoteTrack {
    pub r#ref: RemoteRef,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// Identifiant de l'album chez la source, quand elle le donne : range les titres
    /// d'un même album dans un même dossier.
    #[serde(default)]
    pub album_id: Option<String>,
    pub track_number: Option<u32>,
    pub duration: Option<Duration>,
    pub size: Option<u64>,
    pub suffix: String,
    pub cover: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchResults {
    pub artists: Vec<RemoteArtist>,
    pub albums: Vec<RemoteAlbum>,
    pub tracks: Vec<RemoteTrack>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_kinds_round_trip() {
        for (kind, text) in [
            (SourceKind::Jamendo, "\"Jamendo\""),
            (SourceKind::InternetArchive, "\"InternetArchive\""),
            (SourceKind::YouTubeMusic, "\"YouTubeMusic\""),
        ] {
            assert_eq!(serde_json::to_string(&kind).unwrap(), text);
            assert_eq!(serde_json::from_str::<SourceKind>(text).unwrap(), kind);
        }
    }

    #[test]
    fn source_id_short_display_is_8_hex() {
        let id = SourceId::new();
        let short = id.to_string();
        assert_eq!(short.len(), 8);
        assert!(short.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn remote_ref_roundtrips_json() {
        let remote = RemoteRef {
            source: SourceId::new(),
            item: "song-42".to_string(),
        };
        let json = serde_json::to_string(&remote).unwrap();
        let back: RemoteRef = serde_json::from_str(&json).unwrap();
        assert_eq!(back, remote);
    }

    #[test]
    fn old_subsonic_json_reads_without_format() {
        let id = SourceId::new();
        let json = format!(
            r#"{{"id":"{}","kind":"Subsonic","name":"n","base_url":"u","user":"x"}}"#,
            id.0
        );
        let source: Source = serde_json::from_str(&json).unwrap();
        assert_eq!(source.format, None);
        let kind = serde_json::to_string(&SourceKind::Bandcamp).unwrap();
        assert_eq!(
            serde_json::from_str::<SourceKind>(&kind).unwrap(),
            SourceKind::Bandcamp
        );
    }
}
