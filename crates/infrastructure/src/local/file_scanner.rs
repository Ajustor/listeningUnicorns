use application::ports::library_port::{Artwork, LibraryScannerPort};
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

        let mut track = Track::new(
            stem.clone(),
            "Unknown Artist",
            "Unknown Album",
            path.to_path_buf(),
        );

        // Best-effort metadata reading with lofty
        if let Some(tagged) = Self::try_read_lofty(path) {
            track = tagged;
        }

        track
    }

    fn try_read_lofty(path: &Path) -> Option<Track> {
        use lofty::{AudioFile, ItemKey, Probe, TaggedFileExt};

        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Unknown")
            .to_string();
        let mut track = Track::new(stem, "Unknown Artist", "Unknown Album", path.to_path_buf());

        let tagged = Probe::open(path).ok()?.read().ok()?;

        // Get audio properties (duration)
        let duration = tagged.properties().duration();
        track.duration = Some(duration);

        // Get tags
        let tag = tagged.primary_tag().or_else(|| tagged.first_tag())?;

        if let Some(v) = tag.get_string(&ItemKey::TrackTitle) {
            if !v.is_empty() {
                track.title = v.to_string();
            }
        }
        if let Some(v) = tag
            .get_string(&ItemKey::TrackArtist)
            .or_else(|| tag.get_string(&ItemKey::AlbumArtist))
        {
            if !v.is_empty() {
                track.artist = v.to_string();
            }
        }
        if let Some(v) = tag.get_string(&ItemKey::AlbumTitle) {
            if !v.is_empty() {
                track.album = v.to_string();
            }
        }

        if let Some(v) = tag.get_string(&ItemKey::TrackNumber) {
            // Handle "3/12" style numbers.
            track.track_number = v
                .split('/')
                .next()
                .and_then(|n| n.trim().parse::<u32>().ok());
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

impl LocalFileScanner {
    fn embedded_artwork(path: &Path) -> Option<Artwork> {
        use lofty::{PictureType, Probe, TaggedFileExt};

        let tagged = Probe::open(path).ok()?.read().ok()?;
        let pictures: Vec<_> = tagged.tags().iter().flat_map(|t| t.pictures()).collect();
        let pic = pictures
            .iter()
            .find(|p| p.pic_type() == PictureType::CoverFront)
            .or_else(|| pictures.first())?;
        let mime_type = pic.mime_type().as_str().to_string();
        Some(Artwork {
            mime_type,
            data: pic.data().to_vec(),
        })
    }

    fn sidecar_artwork(path: &Path) -> Option<Artwork> {
        let dir = path.parent()?;
        const NAMES: [&str; 4] = ["cover", "folder", "front", "album"];
        let entries = std::fs::read_dir(dir).ok()?;
        for entry in entries.flatten() {
            let p = entry.path();
            let stem = p
                .file_stem()
                .and_then(|s| s.to_str())
                .map(|s| s.to_lowercase());
            let ext = p
                .extension()
                .and_then(|s| s.to_str())
                .map(|s| s.to_lowercase());
            let (Some(stem), Some(ext)) = (stem, ext) else {
                continue;
            };
            if !NAMES.contains(&stem.as_str()) {
                continue;
            }
            let mime_type = match ext.as_str() {
                "jpg" | "jpeg" => "image/jpeg",
                "png" => "image/png",
                "webp" => "image/webp",
                _ => continue,
            };
            if let Ok(data) = std::fs::read(&p) {
                return Some(Artwork {
                    mime_type: mime_type.to_string(),
                    data,
                });
            }
        }
        None
    }
}

fn is_hidden(name: &std::ffi::OsStr) -> bool {
    name.to_string_lossy().starts_with('.')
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
            // Skip hidden files and folders (".Trash", macOS "._song.mp3"
            // resource forks…), but not the chosen folder itself.
            .filter_entry(|e| e.depth() == 0 || !is_hidden(e.file_name()))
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

    fn read_artwork(&self, path: &Path) -> Option<Artwork> {
        Self::embedded_artwork(path).or_else(|| Self::sidecar_artwork(path))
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

    #[test]
    fn hidden_files_and_folders_are_skipped() {
        let root = std::env::temp_dir().join(format!("mp-scan-hidden-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Album")).unwrap();
        std::fs::create_dir_all(root.join(".Trash")).unwrap();
        for f in [
            "Album/01 Song.mp3",
            "Album/._01 Song.mp3",
            ".Trash/old.mp3",
            ".hidden.mp3",
        ] {
            std::fs::write(root.join(f), b"").unwrap();
        }
        let tracks = LocalFileScanner::new().scan_directory(&root).unwrap();
        let names: Vec<_> = tracks
            .iter()
            .map(|t| t.path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["01 Song.mp3"]);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
