use domain::entities::track::Track;
use std::path::{Path, PathBuf};

/// Assainit un composant de chemin : caractères interdits → `_`, espaces/points en bord retirés.
pub fn sanitize_component(s: &str) -> String {
    let replaced: String = s
        .chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || (c as u32) < 0x20 {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = replaced.trim_matches(|c: char| c == '.' || c == ' ');
    if trimmed.is_empty() {
        "_".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Chemin relatif cible dans la bibliothèque gérée : `Artiste/Album/NN - Titre.ext`.
pub fn target_relative_path(track: &Track) -> PathBuf {
    let artist = sanitize_component(&track.artist);
    let album = sanitize_component(&track.album);
    let title = sanitize_component(&track.title);
    let ext = track
        .path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("mp3");
    let filename = match track.track_number {
        Some(n) => format!("{:02} - {}.{}", n, title, ext),
        None => format!("{}.{}", title, ext),
    };
    PathBuf::from(artist).join(album).join(filename)
}

/// Renvoie `desired` s'il est libre, sinon ajoute un suffixe ` (n)` jusqu'à trouver un chemin libre.
pub fn unique_path(desired: PathBuf, exists: impl Fn(&Path) -> bool) -> PathBuf {
    if !exists(&desired) {
        return desired;
    }
    let parent = desired.parent().map(Path::to_path_buf).unwrap_or_default();
    let stem = desired
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file")
        .to_string();
    let ext = desired.extension().and_then(|s| s.to_str()).map(|s| s.to_string());
    let mut n = 1;
    loop {
        let name = match &ext {
            Some(e) => format!("{} ({}).{}", stem, n, e),
            None => format!("{} ({})", stem, n),
        };
        let candidate = parent.join(name);
        if !exists(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::entities::track::Track;
    use std::path::{Path, PathBuf};

    #[test]
    fn sanitize_replaces_forbidden_and_trims() {
        assert_eq!(sanitize_component("AC/DC"), "AC_DC");
        assert_eq!(sanitize_component("Album:"), "Album_");
        assert_eq!(sanitize_component("   "), "_");
        assert_eq!(sanitize_component("a<b>c"), "a_b_c");
    }

    #[test]
    fn target_relative_path_uses_track_number_and_ext() {
        let mut t = Track::new("Song", "Artist", "Album", PathBuf::from("/src/x.flac"));
        t.track_number = Some(3);
        assert_eq!(
            target_relative_path(&t),
            PathBuf::from("Artist").join("Album").join("03 - Song.flac")
        );

        let t2 = Track::new("Solo", "A", "B", PathBuf::from("/src/y.mp3"));
        assert_eq!(
            target_relative_path(&t2),
            PathBuf::from("A").join("B").join("Solo.mp3")
        );
    }

    #[test]
    fn unique_path_suffixes_on_collision() {
        let taken: std::collections::HashSet<PathBuf> =
            [PathBuf::from("/m/a.mp3"), PathBuf::from("/m/a (1).mp3")]
                .into_iter()
                .collect();
        let exists = |p: &Path| taken.contains(p);
        assert_eq!(unique_path(PathBuf::from("/m/a.mp3"), exists), PathBuf::from("/m/a (2).mp3"));
        assert_eq!(unique_path(PathBuf::from("/m/free.mp3"), exists), PathBuf::from("/m/free.mp3"));
    }
}
