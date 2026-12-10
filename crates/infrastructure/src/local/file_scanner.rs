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

    /// Track from the file's tags, best effort: a file without tags (or
    /// one lofty can't read) still gets its duration when readable, the file
    /// name as title and its folder as album.
    fn read_metadata(path: &Path) -> Track {
        use lofty::{AudioFile, Probe, TaggedFileExt};

        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Unknown")
            .to_string();
        let folder = path
            .parent()
            .and_then(|d| d.file_name())
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Unknown Album")
            .to_string();
        let mut track = Track::new(stem, "Unknown Artist", folder, path.to_path_buf());

        let Some(tagged) = Probe::open(path).ok().and_then(|p| p.read().ok()) else {
            return track;
        };
        let duration = tagged.properties().duration();
        if !duration.is_zero() {
            track.duration = Some(duration);
        }
        if let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
            Self::apply_tag(&mut track, tag);
        }
        track
    }

    fn apply_tag(track: &mut Track, tag: &lofty::Tag) {
        use lofty::ItemKey;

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

    fn read_track(&self, path: &Path) -> Option<Track> {
        let supported = path
            .extension()
            .and_then(|x| x.to_str())
            .map(|x| {
                self.supported_extensions()
                    .contains(&x.to_lowercase().as_str())
            })
            .unwrap_or(false);
        (supported && path.is_file()).then(|| Self::read_metadata(path))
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

    /// One second of 8 kHz mono 16-bit silence, without any tag.
    fn untagged_wav(path: &Path) {
        let rate: u32 = 8000;
        let data_len: u32 = rate * 2;
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data_len).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes()); // PCM
        b.extend_from_slice(&1u16.to_le_bytes()); // mono
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&(rate * 2).to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&data_len.to_le_bytes());
        b.resize(b.len() + data_len as usize, 0);
        std::fs::write(path, b).unwrap();
    }

    #[test]
    fn untagged_file_keeps_duration_and_takes_folder_as_album() {
        let root = std::env::temp_dir().join(format!("lu-scan-{}", std::process::id()));
        let dir = root.join("Mon Album");
        std::fs::create_dir_all(&dir).unwrap();
        untagged_wav(&dir.join("01 Intro.wav"));

        let tracks = LocalFileScanner::new().scan_directory(&root).unwrap();
        std::fs::remove_dir_all(&root).ok();

        assert_eq!(tracks.len(), 1);
        let t = &tracks[0];
        assert_eq!(t.title, "01 Intro");
        assert_eq!(t.album, "Mon Album");
        let d = t.duration.expect("duration read without tags");
        assert!((d.as_secs_f64() - 1.0).abs() < 0.05, "{d:?}");
    }

    #[test]
    fn read_track_requires_supported_existing_file() {
        let dir = std::env::temp_dir().join(format!("lu-read-track-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("a.wav");
        untagged_wav(&wav);
        std::fs::write(dir.join("n.txt"), b"x").unwrap();

        let s = LocalFileScanner::new();
        assert!(s.read_track(&wav).is_some());
        assert!(s.read_track(&dir.join("n.txt")).is_none());
        assert!(s.read_track(&dir.join("absent.wav")).is_none());
        std::fs::remove_dir_all(&dir).ok();
    }
}
