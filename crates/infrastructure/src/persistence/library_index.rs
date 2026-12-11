use application::ports::library_port::LibraryIndexPort;
use domain::entities::track::IndexedTrack;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Bumped when the format changes: an older index is then ignored (one full
/// scan rebuilds it).
const VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct File {
    version: u32,
    entries: Vec<IndexedTrack>,
}

/// The library index as a JSON file.
pub struct JsonLibraryIndex {
    path: PathBuf,
}

impl JsonLibraryIndex {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

impl LibraryIndexPort for JsonLibraryIndex {
    fn load(&self) -> Vec<IndexedTrack> {
        std::fs::read(&self.path)
            .ok()
            .and_then(|b| serde_json::from_slice::<File>(&b).ok())
            .filter(|f| f.version == VERSION)
            .map(|f| f.entries)
            .unwrap_or_default()
    }

    fn save(&self, entries: &[IndexedTrack]) {
        let file = File {
            version: VERSION,
            entries: entries.to_vec(),
        };
        let Ok(bytes) = serde_json::to_vec(&file) else {
            return;
        };
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        // Written aside then renamed: a crash never leaves half an index.
        let tmp = self.path.with_extension("json.tmp");
        if std::fs::write(&tmp, bytes).is_ok() {
            let _ = std::fs::rename(&tmp, &self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::entities::track::Track;

    #[test]
    fn index_round_trips_and_ignores_garbage() {
        let dir = std::env::temp_dir().join(format!("lu-libindex-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let index = JsonLibraryIndex::new(dir.join("sub").join("library-index.json"));
        assert!(index.load().is_empty(), "missing file");

        let e = IndexedTrack {
            track: Track::new("T", "A", "B", PathBuf::from("/m/t.mp3")),
            modified_ns: 42,
            size: 7,
        };
        index.save(std::slice::from_ref(&e));
        let back = index.load();
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].track.title, "T");
        assert_eq!((back[0].modified_ns, back[0].size), (42, 7));

        std::fs::write(dir.join("sub").join("library-index.json"), b"\"nope\"").unwrap();
        assert!(index.load().is_empty(), "garbage");
        std::fs::remove_dir_all(&dir).ok();
    }
}
