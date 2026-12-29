//! In-app folder browser: lists sub-folders and how many audio files each
//! holds, so the music folder can be picked without typing a path (Android
//! has no system folder picker that returns a plain path).

use std::path::{Path, PathBuf};

use crate::platform;
use crate::state::normalize;

const AUDIO: &[&str] = &[
    "mp3", "flac", "ogg", "oga", "opus", "wav", "m4a", "aac", "wma", "ape", "mpc",
];

pub fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| AUDIO.iter().any(|a| a.eq_ignore_ascii_case(e)))
}

#[derive(Clone, Debug)]
pub struct Dir {
    pub name: String,
    pub path: PathBuf,
    /// Audio files inside, sub-folders included (counted up to a budget).
    pub songs: usize,
    /// The count stopped early: there are at least `songs`.
    pub more: bool,
}

#[derive(Clone, Debug)]
pub struct Browser {
    pub path: PathBuf,
    pub dirs: Vec<Dir>,
    /// Audio files directly in `path`.
    pub songs: usize,
    pub error: Option<String>,
    /// Storage roots (label, path), as they were when the browser opened:
    /// asking for them is too slow to do on every frame.
    pub roots: Vec<(String, PathBuf)>,
}

impl Browser {
    /// Opens at `start`, or its closest existing parent, or the first root.
    pub fn open(start: &Path) -> Self {
        let roots = platform::roots();
        let mut path = start.to_path_buf();
        while !path.is_dir() {
            match path.parent() {
                Some(p) if !p.as_os_str().is_empty() => path = p.to_path_buf(),
                _ => {
                    path = roots
                        .first()
                        .map_or_else(|| PathBuf::from("/"), |(_, p)| p.clone());
                    break;
                }
            }
        }
        let mut b = Self {
            path,
            dirs: Vec::new(),
            songs: 0,
            error: None,
            roots,
        };
        b.refresh();
        b
    }

    pub fn enter(&mut self, path: PathBuf) {
        self.path = path;
        self.refresh();
    }

    /// Is the current folder one of the storage roots?
    pub fn at_root(&self) -> bool {
        self.roots.iter().any(|(_, r)| *r == self.path)
    }

    /// The folder above, unless this is a storage root (on Android the
    /// folders above the roots can't be read).
    pub fn parent(&self) -> Option<PathBuf> {
        if cfg!(target_os = "android") && self.at_root() {
            return None;
        }
        self.path.parent().map(Path::to_path_buf)
    }

    pub fn refresh(&mut self) {
        self.dirs.clear();
        self.songs = 0;
        self.error = None;
        let rd = match std::fs::read_dir(&self.path) {
            Ok(rd) => rd,
            Err(e) => {
                self.error = Some(match e.kind() {
                    std::io::ErrorKind::PermissionDenied => "Accès refusé à ce dossier".into(),
                    std::io::ErrorKind::NotFound => "Ce dossier n'existe plus".into(),
                    _ => e.to_string(),
                });
                return;
            }
        };
        let at_root = self.at_root();
        for entry in rd.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_dir() {
                // Hidden folders, and Android's per-app data.
                if name.starts_with('.')
                    || (cfg!(target_os = "android") && at_root && name == "Android")
                {
                    continue;
                }
                let mut budget = ENTRY_BUDGET;
                let songs = count_songs(&path, 3, &mut budget);
                self.dirs.push(Dir {
                    name,
                    path,
                    songs,
                    more: budget == 0,
                });
            } else if is_audio(&path) {
                self.songs += 1;
            }
        }
        self.dirs.sort_by_cached_key(|d| normalize(&d.name));
    }

    /// Display name of the current folder.
    pub fn title(&self) -> String {
        for (label, root) in &self.roots {
            if *root == self.path {
                return label.clone();
            }
        }
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.to_string_lossy().into_owned())
    }
}

/// Directory entries read per listed folder, so huge trees stay quick.
const ENTRY_BUDGET: usize = 1500;

fn count_songs(dir: &Path, depth: u32, budget: &mut usize) -> usize {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut n = 0;
    for entry in rd.flatten() {
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        let path = entry.path();
        if is_audio(&path) {
            n += 1;
        } else if depth > 0
            && !entry.file_name().to_string_lossy().starts_with('.')
            && path.is_dir()
        {
            n += count_songs(&path, depth - 1, budget);
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_folders_and_counts_songs() {
        let root = std::env::temp_dir().join(format!("mp-folders-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["Zèbre", "albums/a", ".cache"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        for f in ["one.mp3", "two.FLAC", "notes.txt"] {
            std::fs::write(root.join("albums").join(f), b"").unwrap();
        }
        std::fs::write(root.join("top.ogg"), b"").unwrap();

        let mut b = Browser::open(&root.join("missing/deeper"));
        assert_eq!(b.path, root);
        assert_eq!(b.songs, 1);
        let names: Vec<_> = b.dirs.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["albums", "Zèbre"]);
        assert_eq!(b.dirs[0].songs, 2);
        assert!(!b.dirs[0].more);

        b.enter(root.join("albums"));
        assert_eq!(b.songs, 2);
        assert_eq!(b.parent(), Some(root.clone()));
        assert_eq!(b.title(), "albums");
        assert!(!b.at_root());

        // A storage root shows its label.
        b.roots = vec![("Carte SD".into(), root.join("albums"))];
        assert_eq!(b.title(), "Carte SD");
        assert!(b.at_root());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
