use application::ports::library_port::LibraryScannerPort;
use crate::local::artwork_provider::find_cover_file;
use domain::entities::track::{Track, TrackId, TrackSource};
use domain::errors::DomainError;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

pub struct LocalFileScanner;

impl LocalFileScanner {
    pub fn new() -> Self {
        Self
    }

    fn read_metadata(path: &Path) -> Track {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Unknown")
            .to_string();

        let mut track = Self::try_read_lofty(path)
            .unwrap_or_else(|| Track::new(stem, "Unknown Artist", "Unknown Album", path.to_path_buf()));

        track.id = TrackId::from_path(path);
        track.source = TrackSource::Local(path.to_path_buf());
        if !track.has_artwork {
            if let Some(parent) = path.parent() {
                track.has_artwork = find_cover_file(parent).is_some();
            }
        }
        track
    }

    /// Lit les métadonnées en isolant les paniques : un fichier qui fait paniquer la lecture
    /// est ignoré (renvoie `None`) au lieu d'avorter tout le scan.
    fn read_metadata_safe(path: &Path) -> Option<Track> {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| Self::read_metadata(path))) {
            Ok(t) => Some(t),
            Err(_) => {
                log::warn!("Fichier ignoré (métadonnées illisibles) : {}", path.display());
                None
            }
        }
    }

    fn try_read_lofty(path: &Path) -> Option<Track> {
        use lofty::{Probe, TaggedFileExt, AudioFile, ItemKey};

        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Unknown").to_string();
        let mut track = Track::new(stem, "Unknown Artist", "Unknown Album", path.to_path_buf());

        let tagged = Probe::open(path).ok()?.read().ok()?;

        // Get audio properties (duration)
        let duration = tagged.properties().duration();
        track.duration = Some(duration);

        // Get tags
        let tag = tagged.primary_tag().or_else(|| tagged.first_tag())?;

        track.has_artwork = !tag.pictures().is_empty();

        if let Some(v) = tag.get_string(&ItemKey::TrackTitle) {
            if !v.is_empty() { track.title = v.to_string(); }
        }
        if let Some(v) = tag.get_string(&ItemKey::AlbumArtist)
            .or_else(|| tag.get_string(&ItemKey::TrackArtist)) {
            if !v.is_empty() { track.artist = v.to_string(); }
        }
        if let Some(v) = tag.get_string(&ItemKey::AlbumTitle) {
            if !v.is_empty() { track.album = v.to_string(); }
        }

        if let Some(v) = tag.get_string(&ItemKey::TrackNumber) {
            track.track_number = v.parse::<u32>().ok();
        }

        if let Some(v) = tag.get_string(&ItemKey::Year) {
            track.year = v.parse::<u32>().ok();
        }

        if let Some(v) = tag.get_string(&ItemKey::Genre) {
            track.genre = Some(v.to_string());
        }

        Some(track)
    }
}

impl Default for LocalFileScanner {
    fn default() -> Self {
        Self::new()
    }
}

impl LibraryScannerPort for LocalFileScanner {
    fn scan_directory(&self, path: &Path) -> Result<Vec<Track>, DomainError> {
        self.scan_paths(&[path.to_path_buf()])
    }

    fn scan_paths(&self, paths: &[PathBuf]) -> Result<Vec<Track>, DomainError> {
        let exts = self.supported_extensions();
        let is_audio = |p: &Path| {
            p.extension()
                .and_then(|x| x.to_str())
                .map(|x| exts.contains(&x.to_lowercase().as_str()))
                .unwrap_or(false)
        };

        let mut tracks = Vec::new();
        for path in paths {
            if path.is_dir() {
                // On NE jette PAS les erreurs de parcours en silence : on les logge, et on
                // isole chaque fichier pour qu'une piste illisible n'avorte pas tout le scan.
                for entry in WalkDir::new(path) {
                    match entry {
                        Ok(e) if e.file_type().is_file() && is_audio(e.path()) => {
                            if let Some(t) = Self::read_metadata_safe(e.path()) {
                                tracks.push(t);
                            }
                        }
                        Ok(_) => {}
                        Err(err) => log::warn!("Entrée ignorée pendant le scan : {err}"),
                    }
                }
            } else if path.is_file() && is_audio(path) {
                if let Some(t) = Self::read_metadata_safe(path) {
                    tracks.push(t);
                }
            }
        }
        Ok(tracks)
    }

    fn supported_extensions(&self) -> &[&str] {
        &[
            "mp3", "flac", "ogg", "wav", "m4a", "aac", "opus", "wma", "ape", "mpc",
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use application::ports::library_port::LibraryScannerPort;
    use std::io::Write;

    #[test]
    fn scan_paths_indexes_files_with_stable_ids() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("tune.mp3");
        let mut f = std::fs::File::create(&file).unwrap();
        f.write_all(b"not real audio").unwrap(); // lofty échoue => fallback nom de fichier

        let scanner = LocalFileScanner::new();
        let tracks = scanner.scan_paths(std::slice::from_ref(&file)).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].title, "tune");
        assert_eq!(tracks[0].id, domain::entities::track::TrackId::from_path(&file));
    }

    #[test]
    fn scan_paths_recurses_into_nested_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let deep = dir.path().join("artist").join("album").join("disc1");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(dir.path().join("artist").join("album").join("01.mp3"), b"x").unwrap();
        std::fs::write(deep.join("02.mp3"), b"x").unwrap();
        std::fs::write(deep.join("cover.jpg"), b"x").unwrap(); // non-audio : ignoré

        let scanner = LocalFileScanner::new();
        let tracks = scanner.scan_paths(&[dir.path().to_path_buf()]).unwrap();
        assert_eq!(tracks.len(), 2, "fichiers audio imbriqués trouvés récursivement");
    }
}
