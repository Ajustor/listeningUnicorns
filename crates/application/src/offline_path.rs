use domain::entities::source::{RemoteAlbum, RemoteTrack};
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

/// Dossier hors ligne d'un album : `root/Serveurs/<source>/<Artiste>/<Album>`,
/// le même que celui de `track_path` pour ses pistes.
pub fn album_dir(root: &Path, album: &RemoteAlbum) -> PathBuf {
    root.join("Serveurs")
        .join(album.r#ref.source.to_string())
        .join(sanitize(&album.artist))
        .join(sanitize(&album.title))
}

/// Chemin hors ligne d'une piste :
/// `root/Serveurs/<source>/<Artiste>/<Album>/<nn> - <Titre>.<ext>`.
/// `is_taken` indique qu'un chemin est occupé par un fichier d'une autre origine ;
/// on suffixe alors ` (2)`, ` (3)`… avant l'extension.
pub fn track_path(root: &Path, t: &RemoteTrack, is_taken: &dyn Fn(&Path) -> bool) -> PathBuf {
    let dir = root
        .join("Serveurs")
        .join(t.r#ref.source.to_string())
        .join(sanitize(&t.artist))
        .join(sanitize(&t.album));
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
    use domain::entities::source::{RemoteRef, SourceId};

    #[test]
    fn album_dir_matches_track_path_folder() {
        let source = SourceId::new();
        let r#ref = RemoteRef {
            source: source.clone(),
            item: "a1".into(),
        };
        let album = RemoteAlbum {
            r#ref: r#ref.clone(),
            title: "Mon: album".into(),
            artist: "Les/Artistes".into(),
            year: None,
            cover: None,
            track_count: 1,
        };
        let track = RemoteTrack {
            r#ref,
            title: "T".into(),
            artist: "Les/Artistes".into(),
            album: "Mon: album".into(),
            track_number: Some(1),
            duration: None,
            size: None,
            suffix: "flac".into(),
            cover: None,
        };
        let root = Path::new("/r");
        let path = track_path(root, &track, &|_| false);
        assert_eq!(path.parent(), Some(album_dir(root, &album).as_path()));
    }
}
