use domain::entities::source::{RemoteAlbum, RemoteTrack, SourceId};
use std::path::{Path, PathBuf};

const MAX_COMPONENT_CHARS: usize = 100;

/// Rend un nom utilisable comme composant de chemin sur tous les systèmes de fichiers.
pub fn sanitize(name: &str) -> String {
    let replaced: String = name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trim = |s: &str| s.trim_matches(|c| c == '.' || c == ' ').to_string();
    let truncated: String = trim(&replaced).chars().take(MAX_COMPONENT_CHARS).collect();
    let out = trim(&truncated);
    if out.is_empty() {
        "Sans titre".to_string()
    } else {
        out
    }
}

/// Fichier caché posé dans le dossier d'un album téléchargé : il porte la clé de
/// l'album (`album_key`), pour qu'un autre album du même nom aille ailleurs.
pub const ALBUM_MARKER: &str = ".listening-unicorns-album";

/// Qui occupe un dossier candidat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Holder {
    /// Le dossier n'existe pas.
    Nobody,
    /// Le dossier est déjà celui de cet album.
    This,
    /// Un autre album, ou un dossier qui n'est pas à nous.
    Other,
}

/// Clé d'un album : sa source et son identifiant chez elle, sinon son artiste et son titre.
pub fn album_key(source: &SourceId, album_id: Option<&str>, artist: &str, album: &str) -> String {
    match album_id.filter(|id| !id.is_empty()) {
        Some(id) => format!("{source}\nid:{id}"),
        None => format!("{source}\nnom:{artist}\n{album}"),
    }
}

/// Clé de l'album d'une piste (voir `album_key`).
pub fn track_album_key(t: &RemoteTrack) -> String {
    album_key(&t.r#ref.source, t.album_id.as_deref(), &t.artist, &t.album)
}

/// Clé d'un album distant (voir `album_key`).
pub fn remote_album_key(a: &RemoteAlbum) -> String {
    album_key(&a.r#ref.source, Some(&a.r#ref.item), &a.artist, &a.title)
}

/// Dossier hors ligne d'un album : `root/<Album>`, ou `root/<Album> (2)`, `(3)`…
/// quand le nom est pris par un autre album. `holder` dit qui occupe un candidat.
pub fn album_dir(root: &Path, title: &str, holder: &dyn Fn(&Path) -> Holder) -> PathBuf {
    let name = sanitize(title);
    std::iter::once(root.join(&name))
        .chain((2u32..).map(|n| root.join(format!("{name} ({n})"))))
        .find(|d| holder(d) != Holder::Other)
        .expect("suite infinie")
}

/// Chemin d'une piste dans le dossier de son album : `dir/<nn> - <Titre>.<ext>`.
/// `is_taken` indique qu'un chemin est occupé par un fichier d'une autre origine ;
/// on suffixe alors ` (2)`, ` (3)`… avant l'extension.
pub fn track_path(dir: &Path, t: &RemoteTrack, is_taken: &dyn Fn(&Path) -> bool) -> PathBuf {
    let title = sanitize(&t.title);
    let stem = match t.track_number {
        Some(n) => format!("{n:02} - {title}"),
        None => title,
    };
    let ext = t.suffix.trim().trim_start_matches('.');
    let file = |stem: &str| {
        if ext.is_empty() {
            stem.to_string()
        } else {
            format!("{stem}.{}", sanitize(ext))
        }
    };
    let first = dir.join(file(&stem));
    if !is_taken(&first) {
        return first;
    }
    (2u32..)
        .map(|n| dir.join(file(&format!("{stem} ({n})"))))
        .find(|p| !is_taken(p))
        .expect("suite infinie")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn album_dir_is_the_title_under_root() {
        let d = album_dir(Path::new("/r"), "Mon: album", &|_| Holder::Nobody);
        assert_eq!(d, PathBuf::from("/r/Mon_ album"));
    }

    #[test]
    fn album_dir_reuses_its_own_folder() {
        let d = album_dir(Path::new("/r"), "A", &|_| Holder::This);
        assert_eq!(d, PathBuf::from("/r/A"));
    }

    #[test]
    fn album_dir_skips_folders_of_other_albums() {
        let d = album_dir(Path::new("/r"), "A", &|p| {
            if p == Path::new("/r/A") || p == Path::new("/r/A (2)") {
                Holder::Other
            } else {
                Holder::Nobody
            }
        });
        assert_eq!(d, PathBuf::from("/r/A (3)"));
    }

    #[test]
    fn album_key_prefers_the_id() {
        let s = SourceId::new();
        assert_eq!(
            album_key(&s, Some("al1"), "X", "A"),
            album_key(&s, Some("al1"), "Y", "A")
        );
        assert_ne!(album_key(&s, None, "X", "A"), album_key(&s, None, "Y", "A"));
        assert_ne!(
            album_key(&s, Some("al1"), "X", "A"),
            album_key(&SourceId::new(), Some("al1"), "X", "A")
        );
    }
}
