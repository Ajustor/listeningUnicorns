//! Copie locale du catalogue d'une source distante : un fichier JSON par source,
//! lu au démarrage sans réseau.

use std::fs;
use std::io;
use std::path::PathBuf;

use domain::entities::source::{RemoteTrack, SourceId};
use serde::{Deserialize, Serialize};

/// Catalogue complet d'une source, tel qu'il était à la dernière synchronisation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Catalog {
    /// Date de la synchronisation, en secondes UNIX.
    pub synced_at: u64,
    pub tracks: Vec<RemoteTrack>,
}

#[derive(Clone)]
pub struct CatalogStore {
    dir: PathBuf,
}

impl CatalogStore {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// `None` si le fichier est absent ou illisible.
    pub fn load(&self, source: &SourceId) -> Option<Catalog> {
        let json = fs::read_to_string(self.file(source)).ok()?;
        serde_json::from_str(&json).ok()
    }

    /// Écrit dans `catalog-<source>.json.part`, puis renomme : jamais de fichier à moitié écrit.
    pub fn save(&self, source: &SourceId, catalog: &Catalog) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let json = serde_json::to_vec(catalog).map_err(io::Error::other)?;
        let file = self.file(source);
        let part = file.with_extension("json.part");
        fs::write(&part, json)?;
        fs::rename(&part, &file)
    }

    pub fn remove(&self, source: &SourceId) {
        let _ = fs::remove_file(self.file(source));
    }

    /// Nommé d'après l'UUID complet (et non la forme courte d'affichage) : deux sources
    /// ne partagent jamais un fichier.
    fn file(&self, source: &SourceId) -> PathBuf {
        self.dir
            .join(format!("catalog-{}.json", source.0.hyphenated()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::entities::source::RemoteRef;
    use std::time::Duration;

    fn track(source: &SourceId, item: &str) -> RemoteTrack {
        RemoteTrack {
            r#ref: RemoteRef {
                source: source.clone(),
                item: item.into(),
            },
            title: format!("Titre {item}"),
            artist: "Artiste".into(),
            album: "Album".into(),
            album_id: Some("al-1".into()),
            track_number: Some(3),
            duration: Some(Duration::from_secs(215)),
            size: Some(4_000_000),
            suffix: "flac".into(),
            cover: Some("co-1".into()),
        }
    }

    fn catalog(source: &SourceId) -> Catalog {
        Catalog {
            synced_at: 1_700_000_000,
            tracks: vec![track(source, "a"), track(source, "b")],
        }
    }

    #[test]
    fn roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let store = CatalogStore::new(dir.path().to_path_buf());
        let id = SourceId::new();
        let other = SourceId::new();
        let c = catalog(&id);
        store.save(&id, &c).unwrap();
        assert_eq!(store.load(&id), Some(c));
        assert_eq!(store.load(&other), None);
    }

    #[test]
    fn corrupt_file_reads_as_none() {
        let dir = tempfile::tempdir().unwrap();
        let store = CatalogStore::new(dir.path().to_path_buf());
        let id = SourceId::new();
        store.save(&id, &catalog(&id)).unwrap();
        let file = dir
            .path()
            .join(format!("catalog-{}.json", id.0.hyphenated()));
        fs::write(&file, "{ pas du json").unwrap();
        assert_eq!(store.load(&id), None);
    }

    #[test]
    fn remove_deletes_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = CatalogStore::new(dir.path().to_path_buf());
        let id = SourceId::new();
        store.save(&id, &catalog(&id)).unwrap();
        store.remove(&id);
        assert_eq!(store.load(&id), None);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        store.remove(&id); // absent : sans effet
    }

    #[test]
    fn save_is_atomic() {
        let dir = tempfile::tempdir().unwrap();
        let store = CatalogStore::new(dir.path().to_path_buf());
        let id = SourceId::new();
        // Une écriture interrompue laisse un .part : il n'est jamais lu.
        let part = dir
            .path()
            .join(format!("catalog-{}.json.part", id.0.hyphenated()));
        fs::write(&part, "{\"synced_at\":1,\"tracks\":[]}").unwrap();
        assert_eq!(store.load(&id), None);
        // Une sauvegarde réussie ne laisse pas de .part derrière elle.
        store.save(&id, &catalog(&id)).unwrap();
        assert!(!part.exists());
        assert!(store.load(&id).is_some());
    }
}
