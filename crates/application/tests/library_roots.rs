use application::ports::library_port::LibraryScannerPort;
use application::usecases::library_usecase::LibraryUseCase;
use domain::entities::track::{Track, TrackId};
use domain::errors::DomainError;
use domain::repositories::track_repository::TrackRepository;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

/// Scanner that treats every `.mp3` file as a track.
struct FakeScanner;

impl FakeScanner {
    fn track(path: &Path) -> Track {
        Track::new("t", "a", "b", path.to_path_buf())
    }
}

impl LibraryScannerPort for FakeScanner {
    fn scan_directory(&self, path: &Path) -> Result<Vec<Track>, DomainError> {
        let mut out = Vec::new();
        let mut stack = vec![path.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(&dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "mp3") {
                    out.push(Self::track(&p));
                }
            }
        }
        Ok(out)
    }

    fn supported_extensions(&self) -> &[&str] {
        &["mp3"]
    }

    fn read_track(&self, path: &Path) -> Option<Track> {
        (path.extension()? == "mp3").then(|| Self::track(path))
    }
}

#[derive(Default)]
struct FakeRepo(Vec<Track>);

impl TrackRepository for FakeRepo {
    fn find_by_id(&self, id: &TrackId) -> Result<Option<Track>, DomainError> {
        Ok(self.0.iter().find(|t| &t.id == id).cloned())
    }
    fn find_all(&self) -> Result<Vec<Track>, DomainError> {
        Ok(self.0.clone())
    }
    fn search(&self, _query: &str) -> Result<Vec<Track>, DomainError> {
        Ok(self.0.clone())
    }
    fn save(&mut self, track: Track) -> Result<(), DomainError> {
        self.0.retain(|t| t.id != track.id);
        self.0.push(track);
        Ok(())
    }
    fn save_many(&mut self, tracks: Vec<Track>) -> Result<(), DomainError> {
        for t in tracks {
            self.save(t)?;
        }
        Ok(())
    }
    fn delete(&mut self, id: &TrackId) -> Result<(), DomainError> {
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

fn usecase() -> LibraryUseCase {
    LibraryUseCase::new(
        Arc::new(FakeScanner),
        Arc::new(RwLock::new(FakeRepo::default())),
    )
}

fn touch(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, b"x").unwrap();
}

#[test]
fn missing_extra_root_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    touch(&dir.path().join("a.mp3"));
    let uc = usecase();
    let n = uc
        .scan_and_index_roots(dir.path(), &[dir.path().join("absent")])
        .unwrap();
    assert_eq!(n, 1);
}

#[test]
fn missing_primary_root_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let err = usecase()
        .scan_and_index_roots(&dir.path().join("absent"), &[])
        .unwrap_err();
    assert!(err.to_string().contains("dossier introuvable"));
}

#[test]
fn same_file_under_two_roots_is_indexed_once() {
    let dir = tempfile::tempdir().unwrap();
    let extra = dir.path().join("sub");
    touch(&extra.join("a.mp3"));
    touch(&dir.path().join("b.mp3"));
    let uc = usecase();
    let n = uc.scan_and_index_roots(dir.path(), &[extra]).unwrap();
    assert_eq!(n, 2);
    assert_eq!(uc.get_all_tracks().unwrap().len(), 2);
}

#[test]
fn leftover_part_files_are_deleted_from_extra_roots() {
    let primary = tempfile::tempdir().unwrap();
    let extra = tempfile::tempdir().unwrap();
    let in_extra = extra.path().join("Serveurs/s/A/a.mp3.part");
    let in_primary = primary.path().join("b.part");
    touch(&in_extra);
    touch(&in_primary);
    usecase()
        .scan_and_index_roots(primary.path(), &[extra.path().to_path_buf()])
        .unwrap();
    assert!(!in_extra.exists());
    assert!(in_primary.exists());
}

#[test]
fn index_file_adds_one_track_without_rescan() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("a.mp3");
    touch(&f);
    let uc = usecase();
    let t = uc.index_file(&f).unwrap();
    assert_eq!(t.id, TrackId::from_path(&f));
    assert_eq!(uc.track_count(), 1);
    assert!(matches!(
        uc.index_file(&dir.path().join("x.txt")),
        Err(DomainError::Metadata(_))
    ));
}

#[test]
fn remove_file_deletes_file_and_track() {
    let dir = tempfile::tempdir().unwrap();
    let f: PathBuf = dir.path().join("a.mp3");
    touch(&f);
    let uc = usecase();
    uc.index_file(&f).unwrap();
    uc.remove_file(&f).unwrap();
    assert!(!f.exists());
    assert_eq!(uc.track_count(), 0);
}

#[test]
fn remove_file_already_gone_still_drops_the_track() {
    let dir = tempfile::tempdir().unwrap();
    let f: PathBuf = dir.path().join("a.mp3");
    touch(&f);
    let uc = usecase();
    uc.index_file(&f).unwrap();
    std::fs::remove_file(&f).unwrap();
    uc.remove_file(&f).unwrap();
    assert_eq!(uc.track_count(), 0);
}

#[test]
fn missing_primary_root_still_indexes_and_cleans_extra_roots() {
    let dir = tempfile::tempdir().unwrap();
    let extra = dir.path().join("Hors ligne");
    let song = extra.join("Serveurs/s/A/B/01 - a.mp3");
    let part = extra.join("Serveurs/s/A/B/02 - b.mp3.part");
    touch(&song);
    touch(&part);
    let uc = usecase();
    let err = uc
        .scan_and_index_roots(&dir.path().join("absent"), &[extra])
        .unwrap_err();
    assert!(err.to_string().contains("dossier introuvable"));
    let tracks = uc.get_all_tracks().unwrap();
    assert_eq!(tracks.len(), 1, "the downloads stay in the library");
    assert_eq!(tracks[0].path, song);
    assert!(!part.exists(), "interrupted downloads are still removed");
}
