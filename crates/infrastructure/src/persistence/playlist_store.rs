//! Les playlists, dans `playlists.json`.

use std::fs;
use std::io;
use std::path::PathBuf;

use domain::entities::playlist::Playlists;

#[derive(Clone)]
pub struct PlaylistStore {
    dir: PathBuf,
}

impl PlaylistStore {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// Aucune playlist si le fichier est absent ou illisible.
    pub fn load(&self) -> Playlists {
        fs::read_to_string(self.file())
            .ok()
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default()
    }

    /// Écrit dans `.part`, puis renomme : jamais de fichier à moitié écrit.
    pub fn save(&self, playlists: &Playlists) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let json = serde_json::to_vec(playlists).map_err(io::Error::other)?;
        let file = self.file();
        let part = file.with_extension("json.part");
        fs::write(&part, json)?;
        fs::rename(&part, &file)
    }

    fn file(&self) -> PathBuf {
        self.dir.join("playlists.json")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::entities::playlist::PlaylistEntry;
    use domain::entities::track::TrackId;

    fn some() -> Playlists {
        let mut p = Playlists::default();
        let id = p.create("Route").unwrap();
        p.add(
            &id,
            vec![PlaylistEntry {
                track: TrackId::new(),
                title: "Sel".into(),
                artist: "Nova Lune".into(),
            }],
        );
        p
    }

    #[test]
    fn save_then_load_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let store = PlaylistStore::new(dir.path().to_path_buf());
        let p = some();
        store.save(&p).unwrap();
        assert_eq!(store.load(), p);
    }

    #[test]
    fn missing_or_corrupt_file_loads_empty() {
        let dir = tempfile::tempdir().unwrap();
        let store = PlaylistStore::new(dir.path().to_path_buf());
        assert!(store.load().all().is_empty());
        fs::write(dir.path().join("playlists.json"), "[{oups").unwrap();
        assert!(store.load().all().is_empty());
    }

    #[test]
    fn save_leaves_no_part_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = PlaylistStore::new(dir.path().join("sub"));
        store.save(&some()).unwrap();
        assert!(dir.path().join("sub/playlists.json").exists());
        assert!(!dir.path().join("sub/playlists.json.part").exists());
    }
}
