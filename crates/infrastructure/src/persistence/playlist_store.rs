//! Les playlists, dans `playlists.json`.

use std::fs;
use std::io::{self, Write};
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

    /// Les playlists, et si le fichier était illisible : il est alors mis de
    /// côté (`playlists.json.bad`) au lieu d'être écrasé au prochain
    /// enregistrement. Absent : aucune playlist.
    pub fn load(&self) -> (Playlists, bool) {
        let file = self.file();
        let parsed = match fs::read_to_string(&file) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return (Playlists::default(), false),
            Err(_) => None,
            Ok(json) => serde_json::from_str(&json).ok(),
        };
        match parsed {
            Some(p) => (p, false),
            None => {
                let _ = fs::rename(&file, file.with_extension("json.bad"));
                (Playlists::default(), true)
            }
        }
    }

    /// Écrit dans `.part` (jusqu'au disque), puis renomme : jamais de fichier
    /// à moitié écrit.
    pub fn save(&self, playlists: &Playlists) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let json = serde_json::to_vec(playlists).map_err(io::Error::other)?;
        let file = self.file();
        let part = file.with_extension("json.part");
        {
            let mut f = fs::File::create(&part)?;
            f.write_all(&json)?;
            f.sync_all()?;
        }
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
        assert_eq!(store.load(), (p, false));
    }

    #[test]
    fn missing_file_loads_empty() {
        let dir = tempfile::tempdir().unwrap();
        let store = PlaylistStore::new(dir.path().to_path_buf());
        let (p, set_aside) = store.load();
        assert!(p.all().is_empty());
        assert!(!set_aside);
    }

    #[test]
    fn corrupt_file_is_set_aside() {
        let dir = tempfile::tempdir().unwrap();
        let store = PlaylistStore::new(dir.path().to_path_buf());
        fs::write(dir.path().join("playlists.json"), "[{oups").unwrap();
        let (p, set_aside) = store.load();
        assert!(p.all().is_empty());
        assert!(set_aside);
        assert!(!dir.path().join("playlists.json").exists());
        assert_eq!(
            fs::read_to_string(dir.path().join("playlists.json.bad")).unwrap(),
            "[{oups"
        );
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
