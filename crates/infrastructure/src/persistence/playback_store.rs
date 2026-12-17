//! La file de lecture gardée entre deux lancements : `playback.json`.

use std::fs;
use std::io;
use std::path::PathBuf;

use domain::entities::playback::SavedPlayback;

#[derive(Clone)]
pub struct PlaybackStore {
    dir: PathBuf,
}

impl PlaybackStore {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// Rien si le fichier est absent ou illisible.
    pub fn load(&self) -> Option<SavedPlayback> {
        fs::read_to_string(self.file())
            .ok()
            .and_then(|json| serde_json::from_str(&json).ok())
    }

    /// Écrit dans `.part`, puis renomme : jamais de fichier à moitié écrit.
    pub fn save(&self, playback: &SavedPlayback) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let json = serde_json::to_vec(playback).map_err(io::Error::other)?;
        let file = self.file();
        let part = file.with_extension("json.part");
        fs::write(&part, json)?;
        fs::rename(&part, &file)
    }

    pub fn clear(&self) {
        let _ = fs::remove_file(self.file());
    }

    fn file(&self) -> PathBuf {
        self.dir.join("playback.json")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::entities::player_state::RepeatMode;
    use domain::entities::source::{RemoteRef, RemoteTrack, SourceId};
    use domain::entities::track::TrackId;

    fn saved() -> SavedPlayback {
        let ids: Vec<TrackId> = (0..3).map(|_| TrackId::new()).collect();
        let mut played = ids.clone();
        played.reverse();
        SavedPlayback {
            tracks: played,
            original: ids,
            index: Some(1),
            shuffle: true,
            repeat: RepeatMode::One,
            position_secs: 61.5,
            explored: vec![RemoteTrack {
                r#ref: RemoteRef {
                    source: SourceId::new(),
                    item: "it/01.flac".into(),
                },
                title: "Titre".into(),
                artist: "Artiste".into(),
                album: "Album".into(),
                album_id: Some("it".into()),
                track_number: Some(1),
                duration: Some(std::time::Duration::from_secs(200)),
                size: None,
                suffix: "flac".into(),
                cover: None,
            }],
        }
    }

    #[test]
    fn save_then_load_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let store = PlaybackStore::new(dir.path().to_path_buf());
        let s = saved();
        store.save(&s).unwrap();
        assert_eq!(store.load(), Some(s));
    }

    #[test]
    fn missing_file_loads_none() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(PlaybackStore::new(dir.path().join("absent")).load(), None);
    }

    #[test]
    fn corrupt_file_loads_none() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("playback.json"), "{pas du json").unwrap();
        assert_eq!(PlaybackStore::new(dir.path().to_path_buf()).load(), None);
    }

    #[test]
    fn clear_removes_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = PlaybackStore::new(dir.path().to_path_buf());
        store.save(&saved()).unwrap();
        store.clear();
        assert!(!dir.path().join("playback.json").exists());
        assert_eq!(store.load(), None);
        store.clear();
    }

    #[test]
    fn save_leaves_no_part_file() {
        let dir = tempfile::tempdir().unwrap();
        let store = PlaybackStore::new(dir.path().join("sub"));
        store.save(&saved()).unwrap();
        assert!(dir.path().join("sub/playback.json").exists());
        assert!(!dir.path().join("sub/playback.json.part").exists());
    }
}
