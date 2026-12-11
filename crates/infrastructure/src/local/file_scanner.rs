use application::ports::library_port::{Artwork, LibraryScannerPort};
use domain::entities::track::{IndexedTrack, Track};
use domain::errors::DomainError;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use walkdir::{DirEntry, WalkDir};

pub struct LocalFileScanner;

impl LocalFileScanner {
    pub fn new() -> Self {
        Self
    }

    /// The supported audio files under `root`, hidden ones (name starting
    /// with a dot, such as the "._" files macOS leaves next to each song)
    /// and those of hidden folders excepted.
    fn audio_files(&self, root: &Path) -> impl Iterator<Item = DirEntry> + '_ {
        let exts = self.supported_extensions();
        WalkDir::new(root)
            .into_iter()
            .filter_entry(|e| e.depth() == 0 || !e.file_name().to_string_lossy().starts_with('.'))
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file())
            .filter(move |e| {
                e.path()
                    .extension()
                    .and_then(|x| x.to_str())
                    .is_some_and(|x| exts.contains(&x.to_lowercase().as_str()))
            })
    }

    /// Modification time (ns since the epoch) and size of the file, 0 when
    /// unknown.
    fn fingerprint(entry: &DirEntry) -> (u64, u64) {
        let Ok(meta) = entry.metadata() else {
            return (0, 0);
        };
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX))
            .unwrap_or(0);
        (modified, meta.len())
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
        Ok(self
            .audio_files(path)
            .map(|e| Self::read_metadata(e.path()))
            .collect())
    }

    fn scan_directory_indexed(
        &self,
        path: &Path,
        known: &HashMap<PathBuf, IndexedTrack>,
    ) -> Result<Vec<IndexedTrack>, DomainError> {
        Ok(self
            .audio_files(path)
            .map(|e| {
                let (modified_ns, size) = Self::fingerprint(&e);
                match known.get(e.path()) {
                    Some(k)
                        if modified_ns != 0
                            && size != 0
                            && k.modified_ns == modified_ns
                            && k.size == size =>
                    {
                        k.clone()
                    }
                    _ => IndexedTrack {
                        track: Self::read_metadata(e.path()),
                        modified_ns,
                        size,
                    },
                }
            })
            .collect())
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
    use std::collections::HashMap;
    use std::path::PathBuf;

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
    #[test]
    fn hidden_files_and_folders_are_skipped() {
        let root = std::env::temp_dir().join(format!("lu-hidden-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".cache")).unwrap();
        untagged_wav(&root.join("._a.wav"));
        untagged_wav(&root.join(".cache").join("b.wav"));
        untagged_wav(&root.join("c.wav"));

        let s = LocalFileScanner::new();
        let plain = s.scan_directory(&root).unwrap();
        let indexed = s.scan_directory_indexed(&root, &HashMap::new()).unwrap();
        std::fs::remove_dir_all(&root).ok();

        assert_eq!(plain.len(), 1);
        assert_eq!(plain[0].title, "c");
        assert_eq!(indexed.len(), 1);
        assert_eq!(indexed[0].track.title, "c");
    }

    fn known_with(path: &Path, title: &str, bump_size: u64) -> HashMap<PathBuf, IndexedTrack> {
        let fresh = &LocalFileScanner::new()
            .scan_directory_indexed(path.parent().unwrap(), &HashMap::new())
            .unwrap()[0];
        assert!(fresh.modified_ns > 0 && fresh.size > 0);
        let mut track = fresh.track.clone();
        track.title = title.into();
        let entry = IndexedTrack {
            track,
            modified_ns: fresh.modified_ns,
            size: fresh.size + bump_size,
        };
        HashMap::from([(path.to_path_buf(), entry)])
    }

    #[test]
    fn unchanged_file_is_taken_from_the_index() {
        let dir = std::env::temp_dir().join(format!("lu-unchanged-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("x.wav");
        untagged_wav(&wav);

        let known = known_with(&wav, "Connu", 0);
        let found = LocalFileScanner::new()
            .scan_directory_indexed(&dir, &known)
            .unwrap();
        std::fs::remove_dir_all(&dir).ok();

        assert_eq!(found.len(), 1);
        assert_eq!(found[0].track.title, "Connu");
    }

    #[test]
    fn changed_file_is_read_again() {
        let dir = std::env::temp_dir().join(format!("lu-changed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("x.wav");
        untagged_wav(&wav);

        let known = known_with(&wav, "Connu", 1);
        let found = LocalFileScanner::new()
            .scan_directory_indexed(&dir, &known)
            .unwrap();
        std::fs::remove_dir_all(&dir).ok();

        assert_eq!(found[0].track.title, "x");
    }
}
