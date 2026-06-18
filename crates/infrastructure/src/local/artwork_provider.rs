use application::ports::artwork_port::{ArtworkData, ArtworkPort};
use domain::entities::track::Track;
use lofty::{Probe, TaggedFileExt};
use std::path::{Path, PathBuf};

/// Cherche un fichier de pochette « voisin » dans un dossier (insensible à la casse).
pub fn find_cover_file(dir: &Path) -> Option<PathBuf> {
    const STEMS: [&str; 3] = ["cover", "folder", "front"];
    const EXTS: [&str; 3] = ["jpg", "jpeg", "png"];
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase());
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase());
        if let (Some(stem), Some(ext)) = (stem, ext) {
            if STEMS.contains(&stem.as_str()) && EXTS.contains(&ext.as_str()) {
                return Some(path);
            }
        }
    }
    None
}

pub struct LocalArtworkProvider {
    covers_dir: PathBuf,
}

impl LocalArtworkProvider {
    pub fn new(covers_dir: PathBuf) -> Self {
        Self { covers_dir }
    }

    fn embedded(path: &Path) -> Option<Vec<u8>> {
        let tagged = Probe::open(path).ok()?.read().ok()?;
        let tag = tagged.primary_tag().or_else(|| tagged.first_tag())?;
        let pic = tag.pictures().first()?;
        Some(pic.data().to_vec())
    }
}

impl ArtworkPort for LocalArtworkProvider {
    fn load(&self, track: &Track) -> Option<ArtworkData> {
        // Override de pochette d'album : prioritaire sur l'embarqué/voisin.
        if let Some(parent) = track.path.parent() {
            let key = domain::entities::track::TrackId::from_path(parent).to_string();
            let candidate = self.covers_dir.join(&key);
            if let Ok(bytes) = std::fs::read(&candidate) {
                return Some(ArtworkData { bytes });
            }
        }
        if let Some(bytes) = Self::embedded(&track.path) {
            return Some(ArtworkData { bytes });
        }
        let dir = track.path.parent()?;
        let cover = find_cover_file(dir)?;
        let bytes = std::fs::read(cover).ok()?;
        Some(ArtworkData { bytes })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn find_cover_file_detects_common_names() {
        let dir = tempfile::tempdir().unwrap();
        // pas de cover au départ
        assert!(find_cover_file(dir.path()).is_none());
        // crée un cover.jpg
        let p = dir.path().join("cover.jpg");
        let mut f = std::fs::File::create(&p).unwrap();
        f.write_all(b"\xFF\xD8\xFF").unwrap();
        let found = find_cover_file(dir.path()).unwrap();
        assert_eq!(found.file_name().unwrap(), "cover.jpg");
    }

    #[test]
    fn find_cover_file_is_case_insensitive() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::File::create(dir.path().join("Folder.PNG")).unwrap();
        assert!(find_cover_file(dir.path()).is_some());
    }
}
