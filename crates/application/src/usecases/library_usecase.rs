use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use domain::entities::album::Album;
use domain::entities::track::{Track, TrackId, TrackOverride, TrackSource};
use domain::errors::DomainError;
use domain::repositories::track_repository::TrackRepository;
use crate::albums::group_albums;
use crate::library_organizer;
use crate::playlist;
use crate::ports::file_import_port::FileImportPort;
use crate::ports::library_port::LibraryScannerPort;

pub struct LibraryUseCase {
    scanner: Arc<dyn LibraryScannerPort>,
    repository: Arc<RwLock<dyn TrackRepository>>,
    importer: Arc<dyn FileImportPort>,
    covers_dir: PathBuf,
}

impl LibraryUseCase {
    pub fn new(
        scanner: Arc<dyn LibraryScannerPort>,
        repository: Arc<RwLock<dyn TrackRepository>>,
        importer: Arc<dyn FileImportPort>,
        covers_dir: PathBuf,
    ) -> Self {
        Self { scanner, repository, importer, covers_dir }
    }

    /// Surcharge non destructive d'une piste (appliquée à la lecture).
    pub fn update_track_info(&self, id: &TrackId, ov: TrackOverride) -> Result<(), DomainError> {
        self.repository.write().unwrap().set_override(id, ov)
    }

    /// Applique la même surcharge à plusieurs pistes (toutes les pistes d'un album).
    pub fn update_album_info(&self, ids: &[TrackId], ov: TrackOverride) -> Result<(), DomainError> {
        let mut repo = self.repository.write().unwrap();
        for id in ids {
            repo.set_override(id, ov.clone())?;
        }
        Ok(())
    }

    /// Supprime durablement des pistes de la bibliothèque (liste d'exclusion appliquée à la
    /// lecture). Non destructif : les fichiers sont conservés et l'exclusion survit à un re-scan.
    pub fn delete_tracks(&self, ids: &[TrackId]) -> Result<(), DomainError> {
        let mut repo = self.repository.write().unwrap();
        for id in ids {
            repo.exclude(id)?;
        }
        Ok(())
    }

    /// Copie une image comme pochette d'album (clé dérivée du dossier de l'album).
    pub fn set_album_cover(&self, album_dir: &Path, source_image: &Path) -> Result<(), DomainError> {
        self.importer.ensure_dir(&self.covers_dir)?;
        let key = TrackId::from_path(album_dir).to_string();
        self.importer.copy_file(source_image, &self.covers_dir.join(key))
    }

    pub fn scan_and_index(&self, path: &Path) -> Result<usize, DomainError> {
        let tracks = self.scanner.scan_directory(path)?;
        let count = tracks.len();
        self.repository.write().unwrap().save_many(tracks)?;
        Ok(count)
    }

    pub fn get_all_tracks(&self) -> Result<Vec<Track>, DomainError> {
        self.repository.read().unwrap().find_all()
    }

    /// Renvoie la bibliothèque regroupée en albums.
    pub fn albums(&self) -> Result<Vec<Album>, DomainError> {
        Ok(group_albums(self.get_all_tracks()?))
    }

    pub fn search(&self, query: &str) -> Result<Vec<Track>, DomainError> {
        if query.is_empty() {
            return self.get_all_tracks();
        }
        self.repository.read().unwrap().search(query)
    }

    pub fn track_count(&self) -> usize {
        self.repository.read().unwrap().count().unwrap_or(0)
    }

    /// Ajoute des fichiers/dossiers à la bibliothèque (sans déplacer les fichiers).
    pub fn add_paths(&self, paths: &[PathBuf]) -> Result<usize, DomainError> {
        let tracks = self.scanner.scan_paths(paths)?;
        let count = tracks.len();
        self.repository.write().unwrap().save_many(tracks)?;
        Ok(count)
    }

    /// Copie un fichier de piste dans la racine gérée et renvoie son chemin cible.
    fn copy_track_into(&self, track: &Track, root: &Path) -> Result<PathBuf, DomainError> {
        let desired = root.join(library_organizer::target_relative_path(track));
        if let Some(parent) = desired.parent() {
            self.importer.ensure_dir(parent)?;
        }
        let target = library_organizer::unique_path(desired, |p| self.importer.path_exists(p));
        self.importer.copy_file(&track.path, &target)?;
        Ok(target)
    }

    /// Copie les fichiers dans la bibliothèque gérée (`Artiste/Album/NN - Titre.ext`) puis indexe.
    pub fn import_into_library(&self, paths: &[PathBuf], root: &Path) -> Result<usize, DomainError> {
        let sources = self.scanner.scan_paths(paths)?;
        let mut copied = Vec::new();
        for track in &sources {
            copied.push(self.copy_track_into(track, root)?);
        }
        self.add_paths(&copied)
    }

    /// Importe un dossier comme un album : force `album` = nom du dossier (artiste conservé par
    /// fichier), copie les fichiers dans la racine gérée et copie la pochette du dossier.
    /// N'indexe PAS par re-scan (un re-scan relirait le tag d'album d'origine).
    pub fn import_folder_as_album(&self, folder: &Path, root: &Path) -> Result<usize, DomainError> {
        let album = folder
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Album")
            .to_string();
        let sources = self.scanner.scan_paths(&[folder.to_path_buf()])?;
        let cover_src = self.importer.find_cover_in(folder);

        let mut finals: Vec<Track> = Vec::new();
        let mut album_dirs: Vec<PathBuf> = Vec::new();
        for src in &sources {
            let mut track = src.clone();
            track.album = album.clone();
            let target = self.copy_track_into(&track, root)?;
            if let Some(dir) = target.parent() {
                if !album_dirs.iter().any(|d| d == dir) {
                    album_dirs.push(dir.to_path_buf());
                }
            }
            track.path = target.clone();
            track.id = TrackId::from_path(&target);
            track.source = TrackSource::Local(target);
            track.has_artwork = track.has_artwork || cover_src.is_some();
            finals.push(track);
        }

        if let Some(src) = &cover_src {
            let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("jpg");
            for dir in &album_dirs {
                let dest = dir.join(format!("cover.{ext}"));
                if !self.importer.path_exists(&dest) {
                    self.importer.copy_file(src, &dest)?;
                }
            }
        }

        let count = finals.len();
        self.repository.write().unwrap().save_many(finals)?;
        Ok(count)
    }

    /// Importe une playlist `.m3u`/`.pls`. Renvoie (ids des pistes dans l'ordre, nb d'entrées
    /// introuvables sur le disque).
    pub fn import_playlist(&self, playlist_path: &Path) -> Result<(Vec<TrackId>, usize), DomainError> {
        let content = self.importer.read_to_string(playlist_path)?;
        let base = playlist_path.parent().unwrap_or(Path::new("."));
        let ext = playlist_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase();
        let entries = if ext == "pls" {
            playlist::parse_pls(&content)
        } else {
            playlist::parse_m3u(&content)
        };
        let resolved: Vec<PathBuf> = entries
            .iter()
            .filter_map(|e| playlist::resolve_entry(e, base))
            .collect();
        let total = resolved.len();
        let paths: Vec<PathBuf> = resolved
            .into_iter()
            .filter(|p| self.importer.path_exists(p))
            .collect();
        let not_found = total - paths.len();
        let tracks = self.scanner.scan_paths(&paths)?;
        let ids: Vec<TrackId> = tracks.iter().map(|t| t.id.clone()).collect();
        self.repository.write().unwrap().save_many(tracks)?;
        Ok((ids, not_found))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::file_import_port::FileImportPort;
    use crate::ports::library_port::LibraryScannerPort;
    use domain::entities::track::{Track, TrackId, TrackOverride};
    use domain::repositories::track_repository::TrackRepository;
    use std::collections::{HashMap, HashSet};
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    struct FakeScanner;
    impl LibraryScannerPort for FakeScanner {
        fn scan_directory(&self, path: &Path) -> Result<Vec<Track>, DomainError> {
            self.scan_paths(&[path.to_path_buf()])
        }
        fn scan_paths(&self, paths: &[PathBuf]) -> Result<Vec<Track>, DomainError> {
            Ok(paths
                .iter()
                .map(|p| {
                    let mut t = Track::new(
                        p.file_stem().unwrap().to_string_lossy().to_string(),
                        "Artist",
                        "Album",
                        p.clone(),
                    );
                    t.id = TrackId::from_path(p);
                    t
                })
                .collect())
        }
        fn supported_extensions(&self) -> &[&str] {
            &["mp3"]
        }
    }

    #[derive(Default)]
    struct FakeImporter {
        copies: Mutex<Vec<(PathBuf, PathBuf)>>,
        files: Mutex<HashMap<PathBuf, String>>, // pour read_to_string
        cover: Option<PathBuf>,                 // renvoyé par find_cover_in
    }
    impl FileImportPort for FakeImporter {
        fn ensure_dir(&self, _dir: &Path) -> Result<(), DomainError> {
            Ok(())
        }
        fn copy_file(&self, from: &Path, to: &Path) -> Result<(), DomainError> {
            self.copies.lock().unwrap().push((from.to_path_buf(), to.to_path_buf()));
            Ok(())
        }
        fn path_exists(&self, _path: &Path) -> bool {
            false
        }
        fn read_to_string(&self, path: &Path) -> Result<String, DomainError> {
            self.files
                .lock()
                .unwrap()
                .get(path)
                .cloned()
                .ok_or_else(|| DomainError::Io("absent".into()))
        }
        fn find_cover_in(&self, _dir: &Path) -> Option<PathBuf> {
            self.cover.clone()
        }
    }

    fn repo() -> Arc<RwLock<dyn TrackRepository>> {
        use domain::entities::track::Track as T;
        #[derive(Default)]
        struct MemRepo {
            map: HashMap<TrackId, T>,
            overrides: HashMap<TrackId, TrackOverride>,
            excluded: HashSet<TrackId>,
        }
        impl MemRepo {
            fn apply(&self, mut t: T) -> T {
                if let Some(o) = self.overrides.get(&t.id) {
                    if let Some(v) = &o.title {
                        t.title = v.clone();
                    }
                    if let Some(v) = &o.artist {
                        t.artist = v.clone();
                    }
                    if let Some(v) = &o.album {
                        t.album = v.clone();
                    }
                    if o.track_number.is_some() {
                        t.track_number = o.track_number;
                    }
                    if o.year.is_some() {
                        t.year = o.year;
                    }
                    if let Some(v) = &o.genre {
                        t.genre = Some(v.clone());
                    }
                }
                t
            }
        }
        impl TrackRepository for MemRepo {
            fn find_by_id(&self, id: &TrackId) -> Result<Option<T>, DomainError> {
                if self.excluded.contains(id) {
                    return Ok(None);
                }
                Ok(self.map.get(id).cloned().map(|t| self.apply(t)))
            }
            fn find_all(&self) -> Result<Vec<T>, DomainError> {
                Ok(self
                    .map
                    .values()
                    .filter(|t| !self.excluded.contains(&t.id))
                    .cloned()
                    .map(|t| self.apply(t))
                    .collect())
            }
            fn search(&self, _q: &str) -> Result<Vec<T>, DomainError> {
                Ok(vec![])
            }
            fn save(&mut self, t: T) -> Result<(), DomainError> {
                self.map.insert(t.id.clone(), t);
                Ok(())
            }
            fn save_many(&mut self, tracks: Vec<T>) -> Result<(), DomainError> {
                for t in tracks {
                    self.map.insert(t.id.clone(), t);
                }
                Ok(())
            }
            fn delete(&mut self, id: &TrackId) -> Result<(), DomainError> {
                self.map.remove(id);
                Ok(())
            }
            fn count(&self) -> Result<usize, DomainError> {
                Ok(self.map.len())
            }
            fn set_override(&mut self, id: &TrackId, ov: TrackOverride) -> Result<(), DomainError> {
                self.overrides.insert(id.clone(), ov);
                Ok(())
            }
            fn exclude(&mut self, id: &TrackId) -> Result<(), DomainError> {
                self.excluded.insert(id.clone());
                Ok(())
            }
        }
        Arc::new(RwLock::new(MemRepo::default()))
    }

    #[test]
    fn import_into_library_copies_and_indexes() {
        let importer = Arc::new(FakeImporter::default());
        let uc = LibraryUseCase::new(
            Arc::new(FakeScanner),
            repo(),
            importer.clone(),
            PathBuf::from("/covers"),
        );
        let n = uc
            .import_into_library(&[PathBuf::from("/src/Song.mp3")], Path::new("/lib"))
            .unwrap();
        assert_eq!(n, 1);
        let copies = importer.copies.lock().unwrap();
        assert_eq!(copies.len(), 1);
        assert_eq!(copies[0].0, PathBuf::from("/src/Song.mp3"));
        assert_eq!(
            copies[0].1,
            PathBuf::from("/lib").join("Artist").join("Album").join("Song.mp3")
        );
        assert_eq!(uc.track_count(), 1);
    }

    #[test]
    fn import_playlist_returns_ordered_ids() {
        let importer = Arc::new(FakeImporter::default());
        importer.files.lock().unwrap().insert(
            PathBuf::from("/lists/p.m3u"),
            "a.mp3\nb.mp3\n".to_string(),
        );
        // path_exists renvoie false par défaut ; on l'accepte : on teste le passage
        // par scan_paths sur les chemins résolus. On surcharge donc l'existence :
        struct AlwaysExists(Arc<FakeImporter>);
        impl FileImportPort for AlwaysExists {
            fn ensure_dir(&self, d: &Path) -> Result<(), DomainError> {
                self.0.ensure_dir(d)
            }
            fn copy_file(&self, f: &Path, t: &Path) -> Result<(), DomainError> {
                self.0.copy_file(f, t)
            }
            fn path_exists(&self, _p: &Path) -> bool {
                true
            }
            fn read_to_string(&self, p: &Path) -> Result<String, DomainError> {
                self.0.read_to_string(p)
            }
            fn find_cover_in(&self, dir: &Path) -> Option<PathBuf> {
                self.0.find_cover_in(dir)
            }
        }
        let uc = LibraryUseCase::new(
            Arc::new(FakeScanner),
            repo(),
            Arc::new(AlwaysExists(importer)),
            PathBuf::from("/covers"),
        );
        let (ids, not_found) = uc.import_playlist(Path::new("/lists/p.m3u")).unwrap();
        assert_eq!(not_found, 0);
        assert_eq!(ids.len(), 2);
        // Les ids sont dérivés des chemins résolus comme dans le code (résolution
        // relative à `base`), ce qui rend l'assertion indépendante du séparateur de
        // chemin de la plateforme (`/` sous Unix, `\` sous Windows).
        let base = Path::new("/lists");
        assert_eq!(ids[0], TrackId::from_path(&base.join("a.mp3")));
        assert_eq!(ids[1], TrackId::from_path(&base.join("b.mp3")));
    }

    #[test]
    fn import_folder_as_album_forces_album_keeps_artist_and_copies_cover() {
        struct TwoTrackScanner;
        impl LibraryScannerPort for TwoTrackScanner {
            fn scan_directory(&self, p: &Path) -> Result<Vec<Track>, DomainError> {
                self.scan_paths(&[p.to_path_buf()])
            }
            fn scan_paths(&self, _paths: &[PathBuf]) -> Result<Vec<Track>, DomainError> {
                let mut a = Track::new("Song A", "Alice", "OldAlbum", PathBuf::from("/src/Best Of/a.mp3"));
                a.id = TrackId::from_path(&a.path);
                let mut b = Track::new("Song B", "Bob", "OldAlbum", PathBuf::from("/src/Best Of/b.mp3"));
                b.id = TrackId::from_path(&b.path);
                Ok(vec![a, b])
            }
            fn supported_extensions(&self) -> &[&str] {
                &["mp3"]
            }
        }

        let importer = Arc::new(FakeImporter {
            cover: Some(PathBuf::from("/src/Best Of/cover.jpg")),
            ..Default::default()
        });
        let uc = LibraryUseCase::new(
            Arc::new(TwoTrackScanner),
            repo(),
            importer.clone(),
            PathBuf::from("/covers"),
        );

        let n = uc
            .import_folder_as_album(Path::new("/src/Best Of"), Path::new("/lib"))
            .unwrap();
        assert_eq!(n, 2);

        let all = uc.get_all_tracks().unwrap();
        assert!(all.iter().all(|t| t.album == "Best Of"), "album forcé au nom du dossier");
        let mut artists: Vec<String> = all.iter().map(|t| t.artist.clone()).collect();
        artists.sort();
        assert_eq!(artists, vec!["Alice".to_string(), "Bob".to_string()], "artiste par fichier conservé");

        let copies = importer.copies.lock().unwrap();
        let cover_src = PathBuf::from("/src/Best Of/cover.jpg");
        assert!(copies.iter().any(|(from, _)| from == &cover_src), "pochette copiée");
        let audio: Vec<_> = copies.iter().filter(|(from, _)| from != &cover_src).collect();
        assert_eq!(audio.len(), 2, "deux fichiers audio copiés");
        assert!(
            audio.iter().all(|(_, to)| to.to_string_lossy().contains("Best Of")),
            "copiés sous l'album 'Best Of'"
        );
    }

    #[test]
    fn update_album_info_applies_to_all_tracks() {
        let repository = repo();
        let importer = Arc::new(FakeImporter::default());
        let uc = LibraryUseCase::new(
            Arc::new(FakeScanner),
            repository.clone(),
            importer,
            PathBuf::from("/covers"),
        );

        let mut a = Track::new("Song A", "Artist", "OldAlbum", PathBuf::from("/m/a.mp3"));
        a.id = TrackId::from_path(&a.path);
        let mut b = Track::new("Song B", "Artist", "OldAlbum", PathBuf::from("/m/b.mp3"));
        b.id = TrackId::from_path(&b.path);
        {
            let mut r = repository.write().unwrap();
            r.save(a.clone()).unwrap();
            r.save(b.clone()).unwrap();
        }

        let ov = TrackOverride {
            album: Some("X".into()),
            ..Default::default()
        };
        uc.update_album_info(&[a.id.clone(), b.id.clone()], ov).unwrap();

        let all = uc.get_all_tracks().unwrap();
        assert_eq!(all.len(), 2);
        assert!(all.iter().all(|t| t.album == "X"), "album surchargé pour les 2 pistes");
    }

    #[test]
    fn delete_tracks_excludes_and_survives_resave() {
        let repository = repo();
        let importer = Arc::new(FakeImporter::default());
        let uc = LibraryUseCase::new(
            Arc::new(FakeScanner),
            repository.clone(),
            importer,
            PathBuf::from("/covers"),
        );

        let mut a = Track::new("Song A", "Artist", "Album", PathBuf::from("/m/a.mp3"));
        a.id = TrackId::from_path(&a.path);
        let mut b = Track::new("Song B", "Artist", "Album", PathBuf::from("/m/b.mp3"));
        b.id = TrackId::from_path(&b.path);
        {
            let mut r = repository.write().unwrap();
            r.save(a.clone()).unwrap();
            r.save(b.clone()).unwrap();
        }

        uc.delete_tracks(&[a.id.clone()]).unwrap();
        let all = uc.get_all_tracks().unwrap();
        assert_eq!(all.len(), 1, "une piste masquée");
        assert!(all.iter().all(|t| t.id != a.id), "la piste supprimée est absente");

        // Re-save de la base (simule un re-scan) : l'exclusion doit survivre.
        repository.write().unwrap().save(a.clone()).unwrap();
        let all = uc.get_all_tracks().unwrap();
        assert!(
            all.iter().all(|t| t.id != a.id),
            "l'exclusion survit au re-scan"
        );
    }

    #[test]
    fn set_album_cover_copies_to_covers_dir() {
        let importer = Arc::new(FakeImporter::default());
        let uc = LibraryUseCase::new(
            Arc::new(FakeScanner),
            repo(),
            importer.clone(),
            PathBuf::from("/covers"),
        );

        let album_dir = Path::new("/m/Best Of");
        let source = Path::new("/pictures/art.jpg");
        uc.set_album_cover(album_dir, source).unwrap();

        let key = TrackId::from_path(album_dir).to_string();
        let expected_dest = PathBuf::from("/covers").join(key);
        let copies = importer.copies.lock().unwrap();
        assert_eq!(copies.len(), 1);
        assert_eq!(copies[0].0, source.to_path_buf());
        assert_eq!(copies[0].1, expected_dest);
    }
}
