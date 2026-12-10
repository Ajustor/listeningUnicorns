use domain::entities::source::RemoteTrack;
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
