use application::ports::library_port::LibraryScannerPort;
use domain::entities::track::Track;
use domain::errors::DomainError;
use std::path::Path;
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

        let mut track = Track::new(stem.clone(), "Unknown Artist", "Unknown Album", path.to_path_buf());

        // Best-effort metadata reading with lofty
        if let Some(tagged) = Self::try_read_lofty(path) {
            track = tagged;
        }

        track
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
        let exts = self.supported_extensions();
        let tracks = WalkDir::new(path)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file())
            .filter(|e| {
                e.path()
                    .extension()
                    .and_then(|x| x.to_str())
                    .map(|x| exts.contains(&x.to_lowercase().as_str()))
                    .unwrap_or(false)
            })
            .map(|e| Self::read_metadata(e.path()))
            .collect();
        Ok(tracks)
    }

    fn supported_extensions(&self) -> &[&str] {
        &[
            "mp3", "flac", "ogg", "wav", "m4a", "aac", "opus", "wma", "ape", "mpc",
        ]
    }
}
