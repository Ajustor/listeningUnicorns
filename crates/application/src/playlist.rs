use std::path::{Path, PathBuf};

/// Lignes utiles d'un `.m3u`/`.m3u8` : ni vides ni commentaires (`#`).
pub fn parse_m3u(content: &str) -> Vec<String> {
    content
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| l.to_string())
        .collect()
}

/// Entrées `FileN=...` d'un `.pls`.
pub fn parse_pls(content: &str) -> Vec<String> {
    content
        .lines()
        .map(str::trim)
        .filter(|l| l.to_ascii_lowercase().starts_with("file") && l.contains('='))
        .filter_map(|l| l.split_once('=').map(|(_, v)| v.trim().to_string()))
        .filter(|v| !v.is_empty())
        .collect()
}

/// Résout une entrée de playlist en chemin local. Les URLs (http/https) renvoient `None`
/// (sources distantes hors périmètre). Les chemins relatifs sont résolus par rapport à `base`.
pub fn resolve_entry(entry: &str, base: &Path) -> Option<PathBuf> {
    if entry.starts_with("http://") || entry.starts_with("https://") {
        return None;
    }
    let p = PathBuf::from(entry);
    Some(if p.is_absolute() { p } else { base.join(p) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn parse_m3u_skips_comments_and_blanks() {
        let content = "#EXTM3U\n\nsong1.mp3\n#EXTINF:123,Artist - Title\nsub/song2.flac\n";
        assert_eq!(parse_m3u(content), vec!["song1.mp3", "sub/song2.flac"]);
    }

    #[test]
    fn parse_pls_extracts_file_entries() {
        let content = "[playlist]\nNumberOfEntries=2\nFile1=a.mp3\nTitle1=A\nFile2=b/c.ogg\nVersion=2\n";
        assert_eq!(parse_pls(content), vec!["a.mp3", "b/c.ogg"]);
    }

    #[test]
    fn resolve_entry_handles_relative_absolute_and_urls() {
        let base = Path::new("/music/lists");
        assert_eq!(
            resolve_entry("song.mp3", base),
            Some(std::path::PathBuf::from("/music/lists/song.mp3"))
        );
        assert_eq!(resolve_entry("http://x/y.mp3", base), None);
        let abs = if cfg!(windows) { "C:\\m\\a.mp3" } else { "/m/a.mp3" };
        assert_eq!(resolve_entry(abs, base), Some(std::path::PathBuf::from(abs)));
    }
}
