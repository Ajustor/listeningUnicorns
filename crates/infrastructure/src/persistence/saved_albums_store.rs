//! Albums ajoutés à la bibliothèque depuis une source : un fichier JSON par source.

use std::fs;
use std::io;
use std::path::PathBuf;

use domain::entities::source::{RemoteAlbum, SourceId};

#[derive(Clone)]
pub struct SavedAlbumsStore {
    dir: PathBuf,
}

impl SavedAlbumsStore {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// Vide si le fichier est absent ou illisible.
    pub fn load(&self, source: &SourceId) -> Vec<RemoteAlbum> {
        fs::read_to_string(self.file(source))
            .ok()
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default()
    }

    /// Écrit dans `.part`, puis renomme : jamais de fichier à moitié écrit.
    pub fn save(&self, source: &SourceId, albums: &[RemoteAlbum]) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let json = serde_json::to_vec(albums).map_err(io::Error::other)?;
        let file = self.file(source);
        let part = file.with_extension("json.part");
        fs::write(&part, json)?;
        fs::rename(&part, &file)
    }

    pub fn remove(&self, source: &SourceId) {
        let _ = fs::remove_file(self.file(source));
    }

    /// Nommé d'après l'UUID complet : deux sources ne partagent jamais un fichier.
    fn file(&self, source: &SourceId) -> PathBuf {
        self.dir
            .join(format!("saved-{}.json", source.0.hyphenated()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::entities::source::RemoteRef;

    fn album(source: &SourceId, item: &str) -> RemoteAlbum {
        RemoteAlbum {
            r#ref: RemoteRef {
                source: source.clone(),
                item: item.into(),
            },
            title: format!("Album {item}"),
            artist: "Artiste".into(),
            year: Some(2020),
            cover: Some("co".into()),
            track_count: 9,
        }
    }

    #[test]
    fn saved_albums_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let store = SavedAlbumsStore::new(dir.path().to_path_buf());
        let id = SourceId::new();
        let albums = vec![album(&id, "a"), album(&id, "b")];
        store.save(&id, &albums).unwrap();
        assert_eq!(store.load(&id), albums);
        assert!(store.load(&SourceId::new()).is_empty());
        let file = dir.path().join(format!("saved-{}.json", id.0.hyphenated()));
        assert!(file.exists());
        assert!(!file.with_extension("json.part").exists());
        store.remove(&id);
        assert!(!file.exists());
        assert!(store.load(&id).is_empty());
        store.remove(&id);
    }
}
