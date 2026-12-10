//! Associations d'artiste d'album : « cet album (dossier + nom) est de tel artiste ».
//! Appliquées aux titres de la bibliothèque, elles remplacent l'artiste inconnu
//! (`"Unknown Artist"`) des fichiers sans étiquette.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use domain::entities::track::Track;
use serde::{Deserialize, Serialize};

/// Artiste donné par le scanner aux fichiers sans étiquette.
pub const UNKNOWN_ARTIST: &str = "Unknown Artist";

/// Nom du fichier de stockage, dans le dossier de configuration de l'app.
pub const ALBUM_ARTISTS_FILE: &str = "album_artists.json";

/// Une entrée du fichier JSON.
#[derive(Debug, Serialize, Deserialize)]
struct Entry {
    folder: PathBuf,
    album: String,
    artist: String,
}

/// Table `(dossier, album) -> artiste`.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct AlbumArtists {
    /// dossier -> (album -> artiste)
    map: HashMap<PathBuf, HashMap<String, String>>,
}

impl AlbumArtists {
    /// Charge la table depuis `path`. Absent ou illisible : table vide.
    pub fn load(path: &Path) -> Self {
        let entries: Vec<Entry> = std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        let mut table = Self::default();
        for e in entries {
            table.set(e.folder, e.album, e.artist);
        }
        table
    }

    /// Écrit la table dans `<path>.tmp` puis la renomme, pour ne jamais laisser un fichier à moitié écrit.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let mut entries: Vec<Entry> = self
            .map
            .iter()
            .flat_map(|(folder, albums)| {
                albums.iter().map(move |(album, artist)| Entry {
                    folder: folder.clone(),
                    album: album.clone(),
                    artist: artist.clone(),
                })
            })
            .collect();
        entries.sort_by(|a, b| (&a.folder, &a.album).cmp(&(&b.folder, &b.album)));
        let json = serde_json::to_string_pretty(&entries)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;

        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        std::fs::write(&tmp, json)?;
        std::fs::rename(&tmp, path)
    }

    /// Artiste associé à l'album `album` du dossier `folder`, s'il existe.
    pub fn get(&self, folder: &Path, album: &str) -> Option<&str> {
        self.map.get(folder)?.get(album).map(String::as_str)
    }

    /// Associe `artist` à l'album `album` du dossier `folder`.
    pub fn set(&mut self, folder: PathBuf, album: String, artist: String) {
        self.map.entry(folder).or_default().insert(album, artist);
    }

    /// Retire l'association de l'album `album` du dossier `folder`.
    pub fn clear(&mut self, folder: &Path, album: &str) {
        if let Some(albums) = self.map.get_mut(folder) {
            albums.remove(album);
            if albums.is_empty() {
                self.map.remove(folder);
            }
        }
    }

    /// Pour chaque titre, l'artiste d'album associé (clé : dossier parent du fichier + `track.album`).
    /// Un titre dont l'artiste vaut `"Unknown Artist"` prend cet artiste ; les autres sont gardés.
    pub fn apply(&self, tracks: &mut [Track]) -> Vec<Option<String>> {
        tracks
            .iter_mut()
            .map(|track| {
                let folder = track.path.parent().unwrap_or_else(|| Path::new(""));
                let found = self.get(folder, &track.album)?.to_owned();
                if track.artist == UNKNOWN_ARTIST {
                    track.artist = found.clone();
                }
                Some(found)
            })
            .collect()
    }
}

/// Copie de la table lisible depuis le fil de lecture (notification, écran de
/// verrouillage), qui n'a pas accès à l'`App`. Verrou feuille : jamais tenu
/// pendant la prise d'un autre verrou.
static SHARED: RwLock<Option<AlbumArtists>> = RwLock::new(None);

/// Publie la table courante pour le fil de lecture.
pub fn publish(table: &AlbumArtists) {
    *SHARED.write().unwrap_or_else(|e| e.into_inner()) = Some(table.clone());
}

/// Applique la table publiée à un seul titre.
pub fn apply_shared(track: &mut Track) {
    if let Some(table) = SHARED.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
        table.apply(std::slice::from_mut(track));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn track(artist: &str, album: &str, path: &str) -> Track {
        Track::new("titre", artist, album, PathBuf::from(path))
    }

    /// Dossier temporaire (supprimé à la fin du test) et chemin du fichier de stockage.
    fn scratch() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("dossier temporaire");
        let file = dir.path().join(ALBUM_ARTISTS_FILE);
        (dir, file)
    }

    #[test]
    fn unknown_artist_is_replaced_and_others_kept() {
        let mut table = AlbumArtists::default();
        table.set(
            PathBuf::from("/music/a"),
            "Best Of".into(),
            "Les Phares".into(),
        );
        let mut tracks = vec![
            track(UNKNOWN_ARTIST, "Best Of", "/music/a/01.mp3"),
            track("Nova", "Best Of", "/music/a/02.mp3"),
        ];

        let found = table.apply(&mut tracks);

        assert_eq!(tracks[0].artist, "Les Phares");
        assert_eq!(tracks[1].artist, "Nova");
        assert_eq!(
            found,
            vec![Some("Les Phares".into()), Some("Les Phares".into())]
        );
    }

    #[test]
    fn same_album_name_in_other_folder_is_untouched() {
        let mut table = AlbumArtists::default();
        table.set(
            PathBuf::from("/music/a"),
            "Best Of".into(),
            "Les Phares".into(),
        );
        let mut tracks = vec![track(UNKNOWN_ARTIST, "Best Of", "/music/b/01.mp3")];

        let found = table.apply(&mut tracks);

        assert_eq!(found, vec![None]);
        assert_eq!(tracks[0].artist, UNKNOWN_ARTIST);
    }

    #[test]
    fn corrupt_or_stale_assignments_are_ignored() {
        let (_dir, file) = scratch();
        fs::write(&file, r#"{"pas": du json"#).unwrap();
        assert_eq!(AlbumArtists::load(&file), AlbumArtists::default());

        // Association pour un dossier qui n'existe plus : rien ne change.
        let mut table = AlbumArtists::default();
        table.set(
            PathBuf::from("/dossier/disparu"),
            "Best Of".into(),
            "Les Phares".into(),
        );
        let mut tracks = vec![track(UNKNOWN_ARTIST, "Best Of", "/music/a/01.mp3")];

        let found = table.apply(&mut tracks);

        assert_eq!(found, vec![None]);
        assert_eq!(tracks[0].artist, UNKNOWN_ARTIST);
    }

    #[test]
    fn save_then_load_round_trips() {
        let (_dir, file) = scratch();
        let mut table = AlbumArtists::default();
        table.set(
            PathBuf::from("/music/a"),
            "Best Of".into(),
            "Les Phares".into(),
        );
        table.set(PathBuf::from("/music/b"), "Live".into(), "Nova".into());

        table.save(&file).expect("sauvegarde");
        let loaded = AlbumArtists::load(&file);

        assert_eq!(loaded, table);
        assert_eq!(
            loaded.get(Path::new("/music/a"), "Best Of"),
            Some("Les Phares")
        );
        assert!(!file.with_extension("json.tmp").exists());
    }

    #[test]
    fn clear_removes_the_association() {
        let mut table = AlbumArtists::default();
        table.set(
            PathBuf::from("/music/a"),
            "Best Of".into(),
            "Les Phares".into(),
        );
        table.clear(Path::new("/music/a"), "Best Of");
        assert_eq!(table.get(Path::new("/music/a"), "Best Of"), None);
    }
}
