use domain::entities::source::{RemoteRef, SourceId};
use domain::errors::DomainError;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Une entrée du fichier JSON : chemin local + élément distant d'où il vient.
#[derive(Debug, Serialize, Deserialize)]
struct Entry {
    path: PathBuf,
    r#ref: RemoteRef,
}

/// Index persistant des téléchargements : chemin local -> élément distant.
#[derive(Debug)]
pub struct DownloadIndex {
    /// `None` : index gardé en mémoire seulement (pas de dossier de configuration).
    file: Option<PathBuf>,
    entries: HashMap<PathBuf, RemoteRef>,
}

impl DownloadIndex {
    /// Charge l'index depuis `file`. Un fichier absent ou invalide donne un index vide.
    pub fn load(file: PathBuf) -> Self {
        let entries = fs::read_to_string(&file)
            .ok()
            .and_then(|text| serde_json::from_str::<Vec<Entry>>(&text).ok())
            .map(|list| list.into_iter().map(|e| (e.path, e.r#ref)).collect())
            .unwrap_or_default();
        Self {
            file: Some(file),
            entries,
        }
    }

    /// Index sans fichier : `save` ne fait rien.
    pub fn in_memory() -> Self {
        Self {
            file: None,
            entries: HashMap::new(),
        }
    }

    /// Écrit l'index dans `<file>.tmp` puis le renomme, pour ne jamais laisser un fichier à moitié écrit.
    pub fn save(&self) -> Result<(), DomainError> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        let io_err = |e: std::io::Error| DomainError::Io(e.to_string());
        let mut list: Vec<Entry> = self
            .entries
            .iter()
            .map(|(path, r)| Entry {
                path: path.clone(),
                r#ref: r.clone(),
            })
            .collect();
        list.sort_by(|a, b| a.path.cmp(&b.path));
        let json =
            serde_json::to_string_pretty(&list).map_err(|e| DomainError::Io(e.to_string()))?;

        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent).map_err(io_err)?;
        }
        let mut tmp = file.clone().into_os_string();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        fs::write(&tmp, json).map_err(io_err)?;
        fs::rename(&tmp, file).map_err(io_err)
    }

    pub fn insert(&mut self, path: PathBuf, r: RemoteRef) {
        self.entries.insert(path, r);
    }

    pub fn remove(&mut self, path: &Path) {
        self.entries.remove(path);
    }

    /// Le fichier local `path` est-il un téléchargement connu ?
    pub fn contains_path(&self, path: &Path) -> bool {
        self.entries.contains_key(path)
    }

    /// Chemin local du téléchargement correspondant à `r`, s'il existe.
    pub fn contains_ref(&self, r: &RemoteRef) -> Option<&Path> {
        self.entries
            .iter()
            .find(|(_, v)| *v == r)
            .map(|(p, _)| p.as_path())
    }

    /// Tous les chemins locaux connus.
    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        self.entries.keys().map(PathBuf::as_path)
    }

    /// Les origines de tous les téléchargements connus.
    pub fn refs(&self) -> impl Iterator<Item = &RemoteRef> {
        self.entries.values()
    }

    /// Tous les chemins locaux téléchargés depuis la source `s`.
    pub fn paths_of_source(&self, s: &SourceId) -> Vec<PathBuf> {
        self.entries
            .iter()
            .filter(|(_, v)| &v.source == s)
            .map(|(p, _)| p.clone())
            .collect()
    }

    /// Retire les entrées dont le fichier n'existe plus. Renvoie leur nombre.
    pub fn prune_missing(&mut self) -> usize {
        let before = self.entries.len();
        self.entries.retain(|p, _| p.exists());
        before - self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn remote(item: &str) -> RemoteRef {
        RemoteRef {
            source: SourceId::new(),
            item: item.to_string(),
        }
    }

    #[test]
    fn roundtrip_save_load() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sub").join("downloads.json");
        let r = remote("song-1");
        let mut index = DownloadIndex::load(file.clone());
        index.insert(PathBuf::from("/music/a.mp3"), r.clone());
        index.save().unwrap();

        let reloaded = DownloadIndex::load(file);
        assert_eq!(reloaded.contains_ref(&r), Some(Path::new("/music/a.mp3")));
    }

    #[test]
    fn contains_path_follows_insert_and_remove() {
        let mut index = DownloadIndex::load(PathBuf::from("/absent/downloads.json"));
        let p = PathBuf::from("/music/a.mp3");
        assert!(!index.contains_path(&p));
        index.insert(p.clone(), remote("x"));
        assert!(index.contains_path(&p));
        index.remove(&p);
        assert!(!index.contains_path(&p));
    }

    #[test]
    fn corrupt_file_loads_empty() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("downloads.json");
        fs::write(&file, "{ pas du json").unwrap();
        let index = DownloadIndex::load(file);
        assert_eq!(index.contains_ref(&remote("song-1")), None);
        assert!(index.paths_of_source(&SourceId::new()).is_empty());
    }

    #[test]
    fn prune_missing_drops_deleted_files() {
        let dir = tempfile::tempdir().unwrap();
        let kept = dir.path().join("kept.mp3");
        let gone = dir.path().join("gone.mp3");
        fs::write(&kept, b"x").unwrap();
        fs::write(&gone, b"x").unwrap();

        let mut index = DownloadIndex::load(dir.path().join("downloads.json"));
        index.insert(kept.clone(), remote("song-1"));
        index.insert(gone.clone(), remote("song-2"));

        fs::remove_file(&gone).unwrap();
        assert_eq!(index.prune_missing(), 1);
        assert_eq!(index.prune_missing(), 0);
        assert!(index.contains_ref(&remote("song-2")).is_none());
    }

    #[test]
    fn in_memory_index_saves_nowhere() {
        let mut index = DownloadIndex::in_memory();
        index.insert(PathBuf::from("/music/a.mp3"), remote("x"));
        assert!(index.save().is_ok());
        assert_eq!(
            index.paths().collect::<Vec<_>>(),
            [Path::new("/music/a.mp3")]
        );
        assert!(!Path::new("downloads.json").exists());
    }

    #[test]
    fn contains_ref_finds_downloaded_track() {
        let dir = tempfile::tempdir().unwrap();
        let mut index = DownloadIndex::load(dir.path().join("downloads.json"));
        let source = SourceId::new();
        let r = RemoteRef {
            source: source.clone(),
            item: "song-42".to_string(),
        };
        index.insert(PathBuf::from("/data/42.flac"), r.clone());
        index.insert(
            PathBuf::from("/data/other.flac"),
            RemoteRef {
                source: source.clone(),
                item: "song-43".to_string(),
            },
        );

        assert_eq!(index.contains_ref(&r), Some(Path::new("/data/42.flac")));
        assert_eq!(index.paths_of_source(&source).len(), 2);
        index.remove(Path::new("/data/42.flac"));
        assert_eq!(index.contains_ref(&r), None);
    }
}
