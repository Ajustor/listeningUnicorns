use application::ports::library_port::{LibraryIndexPort, LibraryScannerPort};
use application::usecases::library_usecase::LibraryUseCase;
use domain::entities::track::{IndexedTrack, Track};
use domain::errors::DomainError;
use domain::repositories::track_repository::TrackRepository;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

/// Scanner that finds the `.mp3` files of a real folder and records the
/// entries it was given as known.
#[derive(Default)]
struct FakeScanner {
    known_seen: Mutex<usize>,
}

impl LibraryScannerPort for FakeScanner {
    fn scan_directory(&self, path: &Path) -> Result<Vec<Track>, DomainError> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(path).unwrap().flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "mp3") {
                out.push(Track::new("lu", "a", "b", p));
            }
        }
        Ok(out)
    }

    fn supported_extensions(&self) -> &[&str] {
        &["mp3"]
    }

    fn scan_directory_indexed(
        &self,
        path: &Path,
        known: &HashMap<PathBuf, IndexedTrack>,
    ) -> Result<Vec<IndexedTrack>, DomainError> {
        *self.known_seen.lock().unwrap() = known.len();
        Ok(self
            .scan_directory(path)?
            .into_iter()
            .map(|t| IndexedTrack {
                track: t,
                modified_ns: 1,
                size: 1,
            })
            .collect())
    }
}

#[derive(Default)]
struct MemIndex {
    entries: Mutex<Vec<IndexedTrack>>,
}

impl LibraryIndexPort for MemIndex {
    fn load(&self) -> Vec<IndexedTrack> {
        self.entries.lock().unwrap().clone()
    }
    fn save(&self, entries: &[IndexedTrack]) {
        *self.entries.lock().unwrap() = entries.to_vec();
    }
}

struct Repo(Vec<Track>);

impl TrackRepository for Repo {
    fn save(&mut self, t: Track) -> Result<(), DomainError> {
        self.0.retain(|x| x.id != t.id);
        self.0.push(t);
        Ok(())
    }
    fn save_many(&mut self, ts: Vec<Track>) -> Result<(), DomainError> {
        for t in ts {
            self.save(t)?;
        }
        Ok(())
    }
    fn find_by_id(
        &self,
        id: &domain::entities::track::TrackId,
    ) -> Result<Option<Track>, DomainError> {
        Ok(self.0.iter().find(|t| &t.id == id).cloned())
    }
    fn find_all(&self) -> Result<Vec<Track>, DomainError> {
        Ok(self.0.clone())
    }
    fn search(&self, _q: &str) -> Result<Vec<Track>, DomainError> {
        Ok(self.0.clone())
    }
    fn delete(&mut self, id: &domain::entities::track::TrackId) -> Result<(), DomainError> {
        self.0.retain(|t| &t.id != id);
        Ok(())
    }
    fn clear(&mut self) -> Result<(), DomainError> {
        self.0.clear();
        Ok(())
    }
    fn count(&self) -> Result<usize, DomainError> {
        Ok(self.0.len())
    }
}

fn entry(path: &str, title: &str) -> IndexedTrack {
    IndexedTrack {
        track: Track::new(title, "a", "b", PathBuf::from(path)),
        modified_ns: 5,
        size: 5,
    }
}

fn usecase(scanner: Arc<FakeScanner>) -> (LibraryUseCase, Arc<RwLock<Repo>>) {
    let repo = Arc::new(RwLock::new(Repo(Vec::new())));
    (LibraryUseCase::new(scanner, repo.clone()), repo)
}

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("lu-index-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn cached_tracks_keep_only_entries_under_the_roots() {
    let index = MemIndex::default();
    index.save(&[entry("/m/a.mp3", "A"), entry("/old/b.mp3", "B")]);
    let (lib, repo) = usecase(Arc::new(FakeScanner::default()));

    let tracks = lib.cached_tracks(&index, Path::new("/m"), &[PathBuf::from("/offline")]);

    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0].title, "A");
    assert_eq!(repo.read().unwrap().0.len(), 1);
}

#[test]
fn unreadable_primary_keeps_its_index_entries() {
    let offline = temp_dir("offline-keep");
    std::fs::write(offline.join("d.mp3"), b"x").unwrap();
    let index = MemIndex::default();
    index.save(&[entry("/absent-music/x.mp3", "X")]);
    let (lib, _) = usecase(Arc::new(FakeScanner::default()));

    let res = lib.scan_and_index_roots_indexed(
        Path::new("/absent-music"),
        std::slice::from_ref(&offline),
        Some(&index),
    );

    assert!(res.is_err());
    let saved = index.load();
    assert!(saved.iter().any(|e| e.track.title == "X"), "{saved:?}");
    assert!(saved.iter().any(|e| e.track.path == offline.join("d.mp3")));
    std::fs::remove_dir_all(&offline).ok();
}

#[test]
fn scan_passes_known_entries_and_saves_results() {
    let music = temp_dir("music-scan");
    std::fs::write(music.join("a.mp3"), b"x").unwrap();
    let stale = music.join("gone.mp3").to_string_lossy().into_owned();
    let index = MemIndex::default();
    index.save(&[entry(&stale, "Gone")]);
    let scanner = Arc::new(FakeScanner::default());
    let (lib, repo) = usecase(scanner.clone());

    let n = lib
        .scan_and_index_roots_indexed(&music, &[], Some(&index))
        .unwrap();

    assert_eq!(n, 1);
    assert_eq!(*scanner.known_seen.lock().unwrap(), 1);
    let saved = index.load();
    assert_eq!(saved.len(), 1, "a vanished file leaves the index");
    assert_eq!(saved[0].track.path, music.join("a.mp3"));
    assert_eq!(repo.read().unwrap().0.len(), 1);
    std::fs::remove_dir_all(&music).ok();
}
