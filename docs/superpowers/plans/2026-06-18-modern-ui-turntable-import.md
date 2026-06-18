# UI moderne, platine animée & import — Plan d'implémentation

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Moderniser le lecteur (sidebar + thème), ajouter sélecteur de dossier natif et import (3 modes), une vue « Now Playing » avec platine vinyle et pochette tournante, l'extraction des pochettes et la persistance SQLite.

**Architecture:** Hexagonale existante conservée. La logique pure (angle de rotation, parsing playlist, organisation de fichiers, shuffle) vit dans `domain`/`application` et est testée en TDD ; les I/O passent par des ports implémentés dans `infrastructure` ; la couche `presentation` (egui) est découpée en `theme`/`action`/`artwork`/`widgets/*`/`views/*` et compose le tout dans `app.rs`.

**Tech Stack:** Rust 2021, eframe/egui 0.27, rodio 0.19, lofty 0.17, rusqlite 0.31, uuid (v4+v5), rfd 0.14 (dialogues natifs), image 0.25 (décodage pochettes → textures), rand 0.8 (shuffle), tempfile (tests).

**Convention commandes :** dans cet environnement, préfixer les commandes par `rtk` (ex. `rtk cargo test …`). Les blocs ci-dessous montrent `cargo …` pour la lisibilité.

---

## Structure des fichiers

**Créés :**
- `crates/application/src/ports/artwork_port.rs` — port pochette + `ArtworkData`
- `crates/application/src/ports/file_import_port.rs` — port I/O d'import (copie, dossiers, lecture)
- `crates/application/src/playlist.rs` — parsing pur `.m3u`/`.pls` + résolution d'entrées
- `crates/application/src/library_organizer.rs` — chemins purs « bibliothèque gérée »
- `crates/infrastructure/src/local/artwork_provider.rs` — `LocalArtworkProvider` + `find_cover_file`
- `crates/infrastructure/src/local/fs_importer.rs` — `FsImporter` (impl `FileImportPort`)
- `crates/presentation/src/theme.rs` — palette + style egui centralisés
- `crates/presentation/src/action.rs` — `Action`, `View`
- `crates/presentation/src/artwork.rs` — `ArtworkCache` (cache de textures)
- `crates/presentation/src/widgets/mod.rs`, `sidebar.rs`, `player_bar.rs`, `turntable.rs`
- `crates/presentation/src/views/mod.rs`, `library.rs`, `now_playing.rs`

**Modifiés :**
- `crates/domain/Cargo.toml` — feature uuid `v5`
- `crates/domain/src/entities/track.rs` — `TrackSource`, champs `source`/`has_artwork`, `TrackId::from_path`
- `crates/application/Cargo.toml` — `rand`
- `crates/application/src/lib.rs` — déclarer `playlist`, `library_organizer`
- `crates/application/src/ports/mod.rs` — déclarer les nouveaux ports
- `crates/application/src/usecases/library_usecase.rs` — `add_paths`, `import_into_library`, `import_playlist`
- `crates/application/src/usecases/player_usecase.rs` — shuffle réel, `play_ids`
- `crates/application/src/ports/library_port.rs` — `scan_paths`
- `crates/infrastructure/Cargo.toml` — `tempfile` (dev)
- `crates/infrastructure/src/local/mod.rs` — déclarer `artwork_provider`, `fs_importer`
- `crates/infrastructure/src/local/file_scanner.rs` — `has_artwork`, id par chemin, `scan_paths`
- `crates/infrastructure/src/persistence/sqlite_repository.rs` — colonne `has_artwork`, `source`
- `crates/presentation/Cargo.toml` — `rfd`, `image`
- `crates/presentation/src/lib.rs` — déclarer les nouveaux modules
- `crates/presentation/src/app.rs` — réécriture `update()` (routage vues + apply actions + rfd)
- `src/main.rs` — câblage SQLite + provider pochette + importer

---

# PHASE A — Socle & backend (testable sans UI)

## Task A1 : `TrackSource`, champs `Track`, `TrackId::from_path`

**Files:**
- Modify: `crates/domain/Cargo.toml`
- Modify: `crates/domain/src/entities/track.rs`

- [ ] **Step 1 : activer uuid v5**

Dans `crates/domain/Cargo.toml`, remplacer la ligne uuid par :

```toml
uuid = { version = "1", features = ["v4", "v5", "serde"] }
```

- [ ] **Step 2 : écrire le test (échec attendu)**

Ajouter en bas de `crates/domain/src/entities/track.rs` :

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn track_id_from_path_is_stable() {
        let a = TrackId::from_path(std::path::Path::new("/music/a.mp3"));
        let b = TrackId::from_path(std::path::Path::new("/music/a.mp3"));
        let c = TrackId::from_path(std::path::Path::new("/music/b.mp3"));
        assert_eq!(a, b, "même chemin => même id");
        assert_ne!(a, c, "chemin différent => id différent");
    }

    #[test]
    fn new_track_defaults_source_local_no_artwork() {
        let t = Track::new("T", "A", "Al", std::path::PathBuf::from("/m/x.mp3"));
        assert_eq!(t.source, TrackSource::Local(std::path::PathBuf::from("/m/x.mp3")));
        assert!(!t.has_artwork);
    }
}
```

- [ ] **Step 3 : exécuter le test (doit échouer à la compilation)**

Run: `cargo test -p domain track_id_from_path_is_stable`
Expected: échec de compilation (`from_path`, `source`, `has_artwork`, `TrackSource` inexistants).

- [ ] **Step 4 : implémenter**

En tête de `track.rs`, ajouter `Path` à l'import std :

```rust
use std::path::{Path, PathBuf};
```

Ajouter le type source après les imports :

```rust
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrackSource {
    /// Fichier local. Point d'extension futur : variante distante (YouTube Music…).
    Local(PathBuf),
}
```

Dans `impl TrackId`, ajouter :

```rust
/// Id déterministe dérivé du chemin : un re-scan du même fichier produit le même id
/// (idempotence — évite les doublons en base).
pub fn from_path(path: &Path) -> Self {
    let s = path.to_string_lossy();
    Self(Uuid::new_v5(&Uuid::NAMESPACE_URL, s.as_bytes()))
}
```

Dans `struct Track`, ajouter les deux champs (avec `serde(default)` pour compat ascendante) :

```rust
    #[serde(default = "default_source")]
    pub source: TrackSource,
    #[serde(default)]
    pub has_artwork: bool,
```

Ajouter la fonction de défaut serde (après la struct) :

```rust
fn default_source() -> TrackSource {
    TrackSource::Local(PathBuf::new())
}
```

Dans `Track::new`, initialiser les champs (remplacer le corps du `Self { … }` pour inclure) :

```rust
    pub fn new(
        title: impl Into<String>,
        artist: impl Into<String>,
        album: impl Into<String>,
        path: PathBuf,
    ) -> Self {
        Self {
            id: TrackId::new(),
            title: title.into(),
            artist: artist.into(),
            album: album.into(),
            duration: None,
            source: TrackSource::Local(path.clone()),
            path,
            track_number: None,
            year: None,
            genre: None,
            has_artwork: false,
        }
    }
```

- [ ] **Step 5 : exécuter les tests (doivent passer)**

Run: `cargo test -p domain`
Expected: PASS.

- [ ] **Step 6 : commit**

```bash
git add crates/domain
git commit -m "feat(domain): TrackSource, champs source/has_artwork, TrackId::from_path déterministe"
```

---

## Task A2 : persistance SQLite — colonne `has_artwork` + `source`

**Files:**
- Modify: `crates/infrastructure/src/persistence/sqlite_repository.rs`
- Test: même fichier (module `tests`)

- [ ] **Step 1 : écrire le test (échec attendu)**

Ajouter en bas de `sqlite_repository.rs` :

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use domain::entities::track::Track;

    #[test]
    fn roundtrip_preserves_has_artwork_and_is_idempotent() {
        let repo = SqliteTrackRepository::open_in_memory().unwrap();
        let mut t = Track::new("Song", "Artist", "Album", PathBuf::from("/m/song.mp3"));
        t.id = domain::entities::track::TrackId::from_path(&t.path);
        t.has_artwork = true;

        let mut repo = repo;
        repo.save(t.clone()).unwrap();
        repo.save(t.clone()).unwrap(); // re-save même id => pas de doublon

        let all = repo.find_all().unwrap();
        assert_eq!(all.len(), 1);
        assert!(all[0].has_artwork);
        assert_eq!(all[0].title, "Song");
    }
}
```

- [ ] **Step 2 : exécuter (échec)**

Run: `cargo test -p infrastructure roundtrip_preserves_has_artwork`
Expected: FAIL — colonne `has_artwork` absente / `row_to_track` ne lit pas la colonne.

- [ ] **Step 3 : implémenter**

Ajouter l'import en tête : `use domain::entities::track::TrackSource;`

Dans `init_schema`, ajouter la colonne au `CREATE TABLE` (ajouter la ligne avant la parenthèse fermante) :

```rust
                    genre        TEXT,
                    has_artwork  INTEGER NOT NULL DEFAULT 0
```

Toujours dans `init_schema`, après l'`execute_batch(...)?`, ajouter une migration best-effort pour les bases existantes (l'erreur « duplicate column » est ignorée volontairement) :

```rust
        // Migration idempotente pour bases pré-existantes ; échoue si déjà présente => ignoré.
        let _ = self
            .conn
            .lock()
            .unwrap()
            .execute("ALTER TABLE tracks ADD COLUMN has_artwork INTEGER NOT NULL DEFAULT 0", []);
```

Dans `row_to_track`, lire la colonne et renseigner `source` (remplacer le `Ok(Track { … })`) :

```rust
        let has_artwork: i64 = row.get(9)?;
        Ok(Track {
            id: TrackId(uuid),
            title: row.get(1)?,
            artist: row.get(2)?,
            album: row.get(3)?,
            source: TrackSource::Local(PathBuf::from(&path_str)),
            path: PathBuf::from(path_str),
            duration: duration_ms.map(Duration::from_millis),
            track_number: row.get(6)?,
            year: row.get(7)?,
            genre: row.get(8)?,
            has_artwork: has_artwork != 0,
        })
```

Mettre à jour les trois `SELECT` (`find_by_id`, `find_all`, `search`) pour ajouter `has_artwork` en dernière colonne (index 9). Exemple pour `find_all` :

```rust
                "SELECT id, title, artist, album, path, duration_ms, track_number, year, genre, has_artwork
                 FROM tracks ORDER BY artist, album, track_number, title",
```

Faire de même pour `find_by_id` (clause `WHERE id = ?1`) et `search` (clause `WHERE … LIKE ?1 …`).

Mettre à jour `save` et `save_many` : ajouter `has_artwork` à la liste de colonnes et `?10` aux valeurs, et `track.has_artwork` aux `params!`. Pour `save` :

```rust
                "INSERT OR REPLACE INTO tracks
                 (id, title, artist, album, path, duration_ms, track_number, year, genre, has_artwork)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    track.id.0.to_string(),
                    track.title,
                    track.artist,
                    track.album,
                    track.path.to_string_lossy().to_string(),
                    track.duration.map(|d| d.as_millis() as u64),
                    track.track_number,
                    track.year,
                    track.genre,
                    track.has_artwork,
                ],
```

Reproduire exactement la même liste de colonnes/valeurs dans `save_many` (le `tx.execute(...)`).

- [ ] **Step 4 : exécuter (doit passer)**

Run: `cargo test -p infrastructure roundtrip_preserves_has_artwork`
Expected: PASS.

- [ ] **Step 5 : commit**

```bash
git add crates/infrastructure/src/persistence/sqlite_repository.rs
git commit -m "feat(infra): colonne has_artwork + source dans SqliteTrackRepository"
```

---

## Task A3 : brancher SQLite + charger la bibliothèque persistée au démarrage

**Files:**
- Modify: `src/main.rs`
- Modify: `crates/presentation/src/app.rs` (uniquement `MusicPlayerApp::new`)

> Note : la signature de `MusicPlayerApp::new` changera de nouveau en Phase B (ajout du cache de pochettes). Ici on se limite au strict nécessaire pour la persistance.

- [ ] **Step 1 : câbler SQLite dans `main.rs`**

Remplacer l'import de repo et le bloc de construction du repository :

```rust
use infrastructure::{
    audio::rodio_player::RodioPlayer,
    local::file_scanner::LocalFileScanner,
    persistence::sqlite_repository::SqliteTrackRepository,
};
```

```rust
    let data_dir = dirs::data_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("music-player");
    std::fs::create_dir_all(&data_dir).ok();
    let db_path = data_dir.join("library.db");

    let repository: Arc<RwLock<dyn domain::repositories::track_repository::TrackRepository>> =
        Arc::new(RwLock::new(
            SqliteTrackRepository::open(&db_path).expect("ouverture base de données"),
        ));
```

(Supprimer l'ancien import/usage de `InMemoryTrackRepository`.)

- [ ] **Step 2 : charger la bibliothèque persistée au démarrage**

Dans `crates/presentation/src/app.rs`, dans `MusicPlayerApp::new`, remplacer le bloc final :

```rust
        if default_music_dir.exists() {
            app.do_scan();
        }
        app
```

par :

```rust
        app.refresh_tracks(); // recharge la bibliothèque persistée
        if app.tracks.is_empty() && default_music_dir.exists() {
            app.do_scan(); // premier lancement : scan du dossier par défaut
        }
        app
```

- [ ] **Step 3 : compiler**

Run: `cargo build`
Expected: compile sans erreur.

- [ ] **Step 4 : vérification manuelle**

Lancer `cargo run`, scanner un dossier, fermer, relancer : la liste doit réapparaître sans re-scan.

- [ ] **Step 5 : commit**

```bash
git add src/main.rs crates/presentation/src/app.rs
git commit -m "feat: persistance SQLite branchée + rechargement de la bibliothèque au démarrage"
```

---

## Task A4 : port pochette `ArtworkPort`

**Files:**
- Create: `crates/application/src/ports/artwork_port.rs`
- Modify: `crates/application/src/ports/mod.rs`

- [ ] **Step 1 : créer le port**

`crates/application/src/ports/artwork_port.rs` :

```rust
use domain::entities::track::Track;

/// Données brutes d'une pochette (octets d'un JPEG/PNG, format détecté au décodage).
pub struct ArtworkData {
    pub bytes: Vec<u8>,
}

/// Fournit la pochette d'une piste (tags embarqués, fichier voisin, etc.).
pub trait ArtworkPort: Send + Sync {
    fn load(&self, track: &Track) -> Option<ArtworkData>;
}
```

- [ ] **Step 2 : déclarer le module**

Dans `crates/application/src/ports/mod.rs`, ajouter :

```rust
pub mod artwork_port;
```

- [ ] **Step 3 : compiler**

Run: `cargo build -p application`
Expected: compile.

- [ ] **Step 4 : commit**

```bash
git add crates/application/src/ports
git commit -m "feat(application): port ArtworkPort + ArtworkData"
```

---

## Task A5 : `LocalArtworkProvider` + `find_cover_file`

**Files:**
- Create: `crates/infrastructure/src/local/artwork_provider.rs`
- Modify: `crates/infrastructure/src/local/mod.rs`
- Modify: `crates/infrastructure/Cargo.toml` (dev-dep `tempfile`)
- Test: dans `artwork_provider.rs`

- [ ] **Step 1 : ajouter la dev-dependency tempfile**

Dans `crates/infrastructure/Cargo.toml`, ajouter à la fin :

```toml
[dev-dependencies]
tempfile = "3"
```

- [ ] **Step 2 : écrire le test (échec attendu)**

`crates/infrastructure/src/local/artwork_provider.rs` (créer avec ce test en tête) :

```rust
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
```

- [ ] **Step 3 : exécuter (échec)**

Run: `cargo test -p infrastructure find_cover_file_detects`
Expected: FAIL — `find_cover_file` inexistant.

- [ ] **Step 4 : implémenter**

Au-dessus du module `tests`, dans `artwork_provider.rs` :

```rust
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

pub struct LocalArtworkProvider;

impl LocalArtworkProvider {
    pub fn new() -> Self {
        Self
    }

    fn embedded(path: &Path) -> Option<Vec<u8>> {
        let tagged = Probe::open(path).ok()?.read().ok()?;
        let tag = tagged.primary_tag().or_else(|| tagged.first_tag())?;
        let pic = tag.pictures().first()?;
        Some(pic.data().to_vec())
    }
}

impl Default for LocalArtworkProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl ArtworkPort for LocalArtworkProvider {
    fn load(&self, track: &Track) -> Option<ArtworkData> {
        if let Some(bytes) = Self::embedded(&track.path) {
            return Some(ArtworkData { bytes });
        }
        let dir = track.path.parent()?;
        let cover = find_cover_file(dir)?;
        let bytes = std::fs::read(cover).ok()?;
        Some(ArtworkData { bytes })
    }
}
```

- [ ] **Step 5 : déclarer le module**

Dans `crates/infrastructure/src/local/mod.rs`, ajouter :

```rust
pub mod artwork_provider;
```

- [ ] **Step 6 : exécuter (doit passer)**

Run: `cargo test -p infrastructure find_cover_file`
Expected: PASS.

- [ ] **Step 7 : commit**

```bash
git add crates/infrastructure/src/local/artwork_provider.rs crates/infrastructure/src/local/mod.rs crates/infrastructure/Cargo.toml
git commit -m "feat(infra): LocalArtworkProvider (tags embarqués + cover voisin)"
```

---

## Task A6 : scanner — `has_artwork`, id par chemin, `scan_paths`

**Files:**
- Modify: `crates/application/src/ports/library_port.rs`
- Modify: `crates/infrastructure/src/local/file_scanner.rs`
- Test: dans `file_scanner.rs`

- [ ] **Step 1 : étendre le port scanner**

Dans `crates/application/src/ports/library_port.rs`, ajouter la méthode `scan_paths` au trait :

```rust
use std::path::PathBuf;
```

```rust
pub trait LibraryScannerPort: Send + Sync {
    fn scan_directory(&self, path: &Path) -> Result<Vec<Track>, DomainError>;
    /// Scanne une liste de chemins (fichiers et/ou dossiers) et renvoie les pistes trouvées.
    fn scan_paths(&self, paths: &[PathBuf]) -> Result<Vec<Track>, DomainError>;
    fn supported_extensions(&self) -> &[&str];
}
```

- [ ] **Step 2 : écrire le test (échec attendu)**

Ajouter en bas de `crates/infrastructure/src/local/file_scanner.rs` :

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use application::ports::library_port::LibraryScannerPort;
    use std::io::Write;

    #[test]
    fn scan_paths_indexes_files_with_stable_ids() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("tune.mp3");
        let mut f = std::fs::File::create(&file).unwrap();
        f.write_all(b"not real audio").unwrap(); // lofty échoue => fallback nom de fichier

        let scanner = LocalFileScanner::new();
        let tracks = scanner.scan_paths(&[file.clone()]).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].title, "tune");
        assert_eq!(tracks[0].id, domain::entities::track::TrackId::from_path(&file));
    }
}
```

Ajouter `tempfile = "3"` aux dev-dependencies de l'infrastructure si pas déjà fait (Task A5 l'a fait).

- [ ] **Step 3 : exécuter (échec)**

Run: `cargo test -p infrastructure scan_paths_indexes_files`
Expected: FAIL — `scan_paths` non implémenté.

- [ ] **Step 4 : implémenter**

Dans `file_scanner.rs`, ajouter les imports :

```rust
use crate::local::artwork_provider::find_cover_file;
use domain::entities::track::{TrackId, TrackSource};
use std::path::PathBuf;
```

Remplacer `read_metadata` pour fixer id déterministe, `source` et `has_artwork` :

```rust
    fn read_metadata(path: &Path) -> Track {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Unknown")
            .to_string();

        let mut track = Self::try_read_lofty(path)
            .unwrap_or_else(|| Track::new(stem, "Unknown Artist", "Unknown Album", path.to_path_buf()));

        track.id = TrackId::from_path(path);
        track.source = TrackSource::Local(path.to_path_buf());
        if !track.has_artwork {
            if let Some(parent) = path.parent() {
                track.has_artwork = find_cover_file(parent).is_some();
            }
        }
        track
    }
```

Dans `try_read_lofty`, après avoir récupéré `tag`, renseigner `has_artwork` (ajouter juste après la ligne `let tag = tagged.primary_tag().or_else(|| tagged.first_tag())?;`) :

```rust
        track.has_artwork = !tag.pictures().is_empty();
```

Implémenter `scan_paths` dans le bloc `impl LibraryScannerPort for LocalFileScanner` (factoriser le filtrage d'extension dans une fonction interne). Remplacer le bloc `impl LibraryScannerPort` par :

```rust
impl LibraryScannerPort for LocalFileScanner {
    fn scan_directory(&self, path: &Path) -> Result<Vec<Track>, DomainError> {
        self.scan_paths(&[path.to_path_buf()])
    }

    fn scan_paths(&self, paths: &[PathBuf]) -> Result<Vec<Track>, DomainError> {
        let exts = self.supported_extensions();
        let is_audio = |p: &Path| {
            p.extension()
                .and_then(|x| x.to_str())
                .map(|x| exts.contains(&x.to_lowercase().as_str()))
                .unwrap_or(false)
        };

        let mut tracks = Vec::new();
        for path in paths {
            if path.is_dir() {
                for entry in WalkDir::new(path).into_iter().filter_map(|e| e.ok()) {
                    if entry.file_type().is_file() && is_audio(entry.path()) {
                        tracks.push(Self::read_metadata(entry.path()));
                    }
                }
            } else if path.is_file() && is_audio(path) {
                tracks.push(Self::read_metadata(path));
            }
        }
        Ok(tracks)
    }

    fn supported_extensions(&self) -> &[&str] {
        &[
            "mp3", "flac", "ogg", "wav", "m4a", "aac", "opus", "wma", "ape", "mpc",
        ]
    }
}
```

> Note : le test `scan_paths_indexes_files` utilise une extension `.mp3` (autorisée) ; lofty échoue sur le contenu bidon et le fallback nom-de-fichier s'applique.

- [ ] **Step 5 : exécuter (doit passer)**

Run: `cargo test -p infrastructure scan_paths_indexes_files`
Expected: PASS.

- [ ] **Step 6 : commit**

```bash
git add crates/application/src/ports/library_port.rs crates/infrastructure/src/local/file_scanner.rs
git commit -m "feat(infra): scanner pose has_artwork + id par chemin + scan_paths"
```

---

## Task A7 : shuffle réel — `pick_random_next` + recâblage `PlayerUseCase`

**Files:**
- Modify: `crates/application/Cargo.toml`
- Modify: `crates/application/src/usecases/player_usecase.rs`
- Test: dans `player_usecase.rs`

- [ ] **Step 1 : ajouter rand**

Dans `crates/application/Cargo.toml`, ajouter sous `[dependencies]` :

```toml
rand = "0.8"
```

- [ ] **Step 2 : écrire le test (échec attendu)**

Ajouter en bas de `player_usecase.rs` :

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use rand::SeedableRng;
    use rand::rngs::StdRng;

    #[test]
    fn pick_random_next_avoids_current_and_stays_in_range() {
        let mut rng = StdRng::seed_from_u64(42);
        for _ in 0..100 {
            let idx = pick_random_next(5, Some(2), &mut rng).unwrap();
            assert!(idx < 5);
            assert_ne!(idx, 2);
        }
    }

    #[test]
    fn pick_random_next_edge_cases() {
        let mut rng = StdRng::seed_from_u64(1);
        assert_eq!(pick_random_next(0, None, &mut rng), None);
        assert_eq!(pick_random_next(1, Some(0), &mut rng), Some(0));
    }
}
```

- [ ] **Step 3 : exécuter (échec)**

Run: `cargo test -p application pick_random_next`
Expected: FAIL — fonction inexistante.

- [ ] **Step 4 : implémenter la fonction pure + recâbler la sélection**

En tête de `player_usecase.rs`, ajouter :

```rust
use rand::Rng;
```

Ajouter la fonction pure (au niveau module, sous les `use`) :

```rust
/// Tire un index aléatoire dans `0..len`, différent de `current` quand c'est possible.
pub fn pick_random_next(len: usize, current: Option<usize>, rng: &mut impl Rng) -> Option<usize> {
    match len {
        0 => None,
        1 => Some(0),
        _ => {
            let cur = current.unwrap_or(usize::MAX);
            loop {
                let idx = rng.gen_range(0..len);
                if idx != cur {
                    return Some(idx);
                }
            }
        }
    }
}
```

Ajouter une méthode privée de sélection de l'index suivant dans `impl PlayerUseCase` :

```rust
    fn select_next_index(&self, wrap: bool) -> Option<usize> {
        let len = self.queue.len();
        if len == 0 {
            return None;
        }
        if self.state.shuffle {
            return pick_random_next(len, self.queue.current_index(), &mut rand::thread_rng());
        }
        match self.queue.current_index() {
            Some(i) if i + 1 < len => Some(i + 1),
            Some(_) => {
                if wrap {
                    Some(0)
                } else {
                    None
                }
            }
            None => Some(0),
        }
    }
```

Remplacer `skip_to_next` par :

```rust
    pub fn skip_to_next(&mut self) -> Result<(), DomainError> {
        let wrap = self.state.repeat == RepeatMode::All;
        match self.select_next_index(wrap) {
            Some(idx) => {
                self.queue.set_current(idx);
                if let Some(id) = self.queue.current().cloned() {
                    self.play_track(&id)?;
                }
            }
            None => self.stop()?,
        }
        Ok(())
    }
```

Remplacer le corps de `handle_finished` (utiliser la même sélection ; `RepeatOne` rejoue la piste) :

```rust
    fn handle_finished(&mut self) -> Result<(), DomainError> {
        if self.state.repeat == RepeatMode::One {
            if let Some(id) = self.state.current_track_id.clone() {
                self.play_track(&id)?;
            }
            return Ok(());
        }
        let wrap = self.state.repeat == RepeatMode::All;
        match self.select_next_index(wrap) {
            Some(idx) => {
                self.queue.set_current(idx);
                if let Some(id) = self.queue.current().cloned() {
                    self.play_track(&id)?;
                }
            }
            None => {
                self.state.status = PlaybackStatus::Stopped;
                self.state.current_track_id = None;
            }
        }
        Ok(())
    }
```

> Les méthodes `Queue::advance`/`wrap_next` restent disponibles (API publique) mais ne sont plus utilisées ici : la sélection passe par un index calculé, ce qui préserve la correspondance index↔piste pour le double-clic dans la liste.

- [ ] **Step 5 : ajouter `play_ids` (utilisé par l'import de playlist)**

Dans `impl PlayerUseCase`, ajouter :

```rust
    /// Remplace la file par `ids` et lance la première piste.
    pub fn play_ids(&mut self, ids: Vec<TrackId>) -> Result<(), DomainError> {
        self.queue.replace(ids);
        if !self.queue.is_empty() {
            self.play_queue_at(0)?;
        }
        Ok(())
    }
```

- [ ] **Step 6 : exécuter (doit passer)**

Run: `cargo test -p application`
Expected: PASS.

- [ ] **Step 7 : commit**

```bash
git add crates/application/Cargo.toml crates/application/src/usecases/player_usecase.rs
git commit -m "feat(application): shuffle réel (pick_random_next) + play_ids"
```

---

## Task A8 : parsing playlists `.m3u`/`.pls` (pur)

**Files:**
- Create: `crates/application/src/playlist.rs`
- Modify: `crates/application/src/lib.rs`
- Test: dans `playlist.rs`

- [ ] **Step 1 : écrire les tests (échec attendu)**

`crates/application/src/playlist.rs` :

```rust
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
```

- [ ] **Step 2 : exécuter (échec)**

Run: `cargo test -p application parse_m3u`
Expected: FAIL — module/fonctions inexistants.

- [ ] **Step 3 : implémenter (au-dessus du module tests)**

```rust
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
```

- [ ] **Step 4 : déclarer le module**

Dans `crates/application/src/lib.rs`, ajouter :

```rust
pub mod playlist;
```

- [ ] **Step 5 : exécuter (doit passer)**

Run: `cargo test -p application playlist`
Expected: PASS (3 tests).

- [ ] **Step 6 : commit**

```bash
git add crates/application/src/playlist.rs crates/application/src/lib.rs
git commit -m "feat(application): parsing pur des playlists m3u/pls"
```

---

## Task A9 : organisation « bibliothèque gérée » (pur)

**Files:**
- Create: `crates/application/src/library_organizer.rs`
- Modify: `crates/application/src/lib.rs`
- Test: dans `library_organizer.rs`

- [ ] **Step 1 : écrire les tests (échec attendu)**

`crates/application/src/library_organizer.rs` :

```rust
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
```

- [ ] **Step 2 : exécuter (échec)**

Run: `cargo test -p application sanitize_replaces`
Expected: FAIL.

- [ ] **Step 3 : implémenter (au-dessus du module tests)**

```rust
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
```

- [ ] **Step 4 : déclarer le module**

Dans `crates/application/src/lib.rs`, ajouter :

```rust
pub mod library_organizer;
```

- [ ] **Step 5 : exécuter (doit passer)**

Run: `cargo test -p application library_organizer`
Expected: PASS (3 tests).

- [ ] **Step 6 : commit**

```bash
git add crates/application/src/library_organizer.rs crates/application/src/lib.rs
git commit -m "feat(application): chemins purs pour la bibliothèque gérée"
```

---

## Task A10 : port `FileImportPort` + impl `FsImporter`

**Files:**
- Create: `crates/application/src/ports/file_import_port.rs`
- Modify: `crates/application/src/ports/mod.rs`
- Create: `crates/infrastructure/src/local/fs_importer.rs`
- Modify: `crates/infrastructure/src/local/mod.rs`

- [ ] **Step 1 : créer le port**

`crates/application/src/ports/file_import_port.rs` :

```rust
use domain::errors::DomainError;
use std::path::Path;

/// Opérations de système de fichiers nécessaires à l'import (isolées derrière un port).
pub trait FileImportPort: Send + Sync {
    fn ensure_dir(&self, dir: &Path) -> Result<(), DomainError>;
    fn copy_file(&self, from: &Path, to: &Path) -> Result<(), DomainError>;
    fn path_exists(&self, path: &Path) -> bool;
    fn read_to_string(&self, path: &Path) -> Result<String, DomainError>;
}
```

- [ ] **Step 2 : déclarer le port**

Dans `crates/application/src/ports/mod.rs`, ajouter :

```rust
pub mod file_import_port;
```

- [ ] **Step 3 : implémenter `FsImporter`**

`crates/infrastructure/src/local/fs_importer.rs` :

```rust
use application::ports::file_import_port::FileImportPort;
use domain::errors::DomainError;
use std::path::Path;

pub struct FsImporter;

impl FsImporter {
    pub fn new() -> Self {
        Self
    }
}

impl Default for FsImporter {
    fn default() -> Self {
        Self::new()
    }
}

impl FileImportPort for FsImporter {
    fn ensure_dir(&self, dir: &Path) -> Result<(), DomainError> {
        std::fs::create_dir_all(dir).map_err(|e| DomainError::Io(e.to_string()))
    }

    fn copy_file(&self, from: &Path, to: &Path) -> Result<(), DomainError> {
        std::fs::copy(from, to)
            .map(|_| ())
            .map_err(|e| DomainError::Io(e.to_string()))
    }

    fn path_exists(&self, path: &Path) -> bool {
        path.exists()
    }

    fn read_to_string(&self, path: &Path) -> Result<String, DomainError> {
        std::fs::read_to_string(path).map_err(|e| DomainError::Io(e.to_string()))
    }
}
```

- [ ] **Step 4 : déclarer le module**

Dans `crates/infrastructure/src/local/mod.rs`, ajouter :

```rust
pub mod fs_importer;
```

- [ ] **Step 5 : compiler**

Run: `cargo build`
Expected: compile.

- [ ] **Step 6 : commit**

```bash
git add crates/application/src/ports crates/infrastructure/src/local/fs_importer.rs crates/infrastructure/src/local/mod.rs
git commit -m "feat: FileImportPort + FsImporter (I/O d'import isolés)"
```

---

## Task A11 : `LibraryUseCase` — `add_paths`, `import_into_library`, `import_playlist`

**Files:**
- Modify: `crates/application/src/usecases/library_usecase.rs`
- Test: dans `library_usecase.rs`

- [ ] **Step 1 : écrire le test (échec attendu)**

Ajouter en bas de `library_usecase.rs` (test avec doublures des ports — l'application ne dépend pas de l'infrastructure) :

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::file_import_port::FileImportPort;
    use crate::ports::library_port::LibraryScannerPort;
    use domain::entities::track::{Track, TrackId};
    use domain::repositories::track_repository::TrackRepository;
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    struct FakeScanner;
    impl LibraryScannerPort for FakeScanner {
        fn scan_directory(&self, path: &Path) -> Result<Vec<Track>, DomainError> {
            self.scan_paths(&[path.to_path_buf()])
        }
        fn scan_paths(&self, paths: &[PathBuf]) -> Result<Vec<Track>, DomainError> {
            Ok(paths
                .iter()
                .map(|p| {
                    let mut t = Track::new(
                        p.file_stem().unwrap().to_string_lossy().to_string(),
                        "Artist",
                        "Album",
                        p.clone(),
                    );
                    t.id = TrackId::from_path(p);
                    t
                })
                .collect())
        }
        fn supported_extensions(&self) -> &[&str] {
            &["mp3"]
        }
    }

    #[derive(Default)]
    struct FakeImporter {
        copies: Mutex<Vec<(PathBuf, PathBuf)>>,
        files: Mutex<HashMap<PathBuf, String>>, // pour read_to_string
    }
    impl FileImportPort for FakeImporter {
        fn ensure_dir(&self, _dir: &Path) -> Result<(), DomainError> {
            Ok(())
        }
        fn copy_file(&self, from: &Path, to: &Path) -> Result<(), DomainError> {
            self.copies.lock().unwrap().push((from.to_path_buf(), to.to_path_buf()));
            Ok(())
        }
        fn path_exists(&self, _path: &Path) -> bool {
            false
        }
        fn read_to_string(&self, path: &Path) -> Result<String, DomainError> {
            self.files
                .lock()
                .unwrap()
                .get(path)
                .cloned()
                .ok_or_else(|| DomainError::Io("absent".into()))
        }
    }

    fn repo() -> Arc<RwLock<dyn TrackRepository>> {
        use domain::entities::track::Track as T;
        #[derive(Default)]
        struct MemRepo {
            map: HashMap<TrackId, T>,
        }
        impl TrackRepository for MemRepo {
            fn find_by_id(&self, id: &TrackId) -> Result<Option<T>, DomainError> {
                Ok(self.map.get(id).cloned())
            }
            fn find_all(&self) -> Result<Vec<T>, DomainError> {
                Ok(self.map.values().cloned().collect())
            }
            fn search(&self, _q: &str) -> Result<Vec<T>, DomainError> {
                Ok(vec![])
            }
            fn save(&mut self, t: T) -> Result<(), DomainError> {
                self.map.insert(t.id.clone(), t);
                Ok(())
            }
            fn save_many(&mut self, tracks: Vec<T>) -> Result<(), DomainError> {
                for t in tracks {
                    self.map.insert(t.id.clone(), t);
                }
                Ok(())
            }
            fn delete(&mut self, id: &TrackId) -> Result<(), DomainError> {
                self.map.remove(id);
                Ok(())
            }
            fn count(&self) -> Result<usize, DomainError> {
                Ok(self.map.len())
            }
        }
        Arc::new(RwLock::new(MemRepo::default()))
    }

    #[test]
    fn import_into_library_copies_and_indexes() {
        let importer = Arc::new(FakeImporter::default());
        let uc = LibraryUseCase::new(Arc::new(FakeScanner), repo(), importer.clone());
        let n = uc
            .import_into_library(&[PathBuf::from("/src/Song.mp3")], Path::new("/lib"))
            .unwrap();
        assert_eq!(n, 1);
        let copies = importer.copies.lock().unwrap();
        assert_eq!(copies.len(), 1);
        assert_eq!(copies[0].0, PathBuf::from("/src/Song.mp3"));
        assert_eq!(
            copies[0].1,
            PathBuf::from("/lib").join("Artist").join("Album").join("Song.mp3")
        );
        assert_eq!(uc.track_count(), 1);
    }

    #[test]
    fn import_playlist_returns_ordered_ids() {
        let importer = Arc::new(FakeImporter::default());
        importer.files.lock().unwrap().insert(
            PathBuf::from("/lists/p.m3u"),
            "a.mp3\nb.mp3\n".to_string(),
        );
        // path_exists renvoie false par défaut ; on l'accepte : on teste le passage
        // par scan_paths sur les chemins résolus. On surcharge donc l'existence :
        struct AlwaysExists(Arc<FakeImporter>);
        impl FileImportPort for AlwaysExists {
            fn ensure_dir(&self, d: &Path) -> Result<(), DomainError> {
                self.0.ensure_dir(d)
            }
            fn copy_file(&self, f: &Path, t: &Path) -> Result<(), DomainError> {
                self.0.copy_file(f, t)
            }
            fn path_exists(&self, _p: &Path) -> bool {
                true
            }
            fn read_to_string(&self, p: &Path) -> Result<String, DomainError> {
                self.0.read_to_string(p)
            }
        }
        let uc = LibraryUseCase::new(Arc::new(FakeScanner), repo(), Arc::new(AlwaysExists(importer)));
        let ids = uc.import_playlist(Path::new("/lists/p.m3u")).unwrap();
        assert_eq!(ids.len(), 2);
        // ids dérivés des chemins résolus (relatifs à base) comme dans le code => assertion
        // indépendante du séparateur de la plateforme (`/` Unix, `\` Windows).
        let base = Path::new("/lists");
        assert_eq!(ids[0], TrackId::from_path(&base.join("a.mp3")));
        assert_eq!(ids[1], TrackId::from_path(&base.join("b.mp3")));
    }
}
```

- [ ] **Step 2 : exécuter (échec)**

Run: `cargo test -p application import_into_library_copies`
Expected: FAIL — `LibraryUseCase::new` a 2 arguments, méthodes d'import absentes.

- [ ] **Step 3 : implémenter**

Remplacer le haut de `library_usecase.rs` (imports + struct + `new`) :

```rust
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use domain::entities::track::{Track, TrackId};
use domain::errors::DomainError;
use domain::repositories::track_repository::TrackRepository;
use crate::library_organizer;
use crate::playlist;
use crate::ports::file_import_port::FileImportPort;
use crate::ports::library_port::LibraryScannerPort;

pub struct LibraryUseCase {
    scanner: Arc<dyn LibraryScannerPort>,
    repository: Arc<RwLock<dyn TrackRepository>>,
    importer: Arc<dyn FileImportPort>,
}

impl LibraryUseCase {
    pub fn new(
        scanner: Arc<dyn LibraryScannerPort>,
        repository: Arc<RwLock<dyn TrackRepository>>,
        importer: Arc<dyn FileImportPort>,
    ) -> Self {
        Self { scanner, repository, importer }
    }
```

Conserver `scan_and_index`, `get_all_tracks`, `search`, `track_count` tels quels, puis ajouter, avant le `}` final de l'`impl` :

```rust
    /// Ajoute des fichiers/dossiers à la bibliothèque (sans déplacer les fichiers).
    pub fn add_paths(&self, paths: &[PathBuf]) -> Result<usize, DomainError> {
        let tracks = self.scanner.scan_paths(paths)?;
        let count = tracks.len();
        self.repository.write().unwrap().save_many(tracks)?;
        Ok(count)
    }

    /// Copie les fichiers dans la bibliothèque gérée (`Artiste/Album/NN - Titre.ext`) puis indexe.
    pub fn import_into_library(&self, paths: &[PathBuf], root: &Path) -> Result<usize, DomainError> {
        let sources = self.scanner.scan_paths(paths)?;
        let mut copied = Vec::new();
        for track in &sources {
            let desired = root.join(library_organizer::target_relative_path(track));
            if let Some(parent) = desired.parent() {
                self.importer.ensure_dir(parent)?;
            }
            let target = library_organizer::unique_path(desired, |p| self.importer.path_exists(p));
            self.importer.copy_file(&track.path, &target)?;
            copied.push(target);
        }
        self.add_paths(&copied)
    }

    /// Importe une playlist `.m3u`/`.pls` : indexe les pistes et renvoie leurs ids dans l'ordre.
    pub fn import_playlist(&self, playlist_path: &Path) -> Result<Vec<TrackId>, DomainError> {
        let content = self.importer.read_to_string(playlist_path)?;
        let base = playlist_path.parent().unwrap_or(Path::new("."));
        let ext = playlist_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase();
        let entries = if ext == "pls" {
            playlist::parse_pls(&content)
        } else {
            playlist::parse_m3u(&content)
        };
        let paths: Vec<PathBuf> = entries
            .iter()
            .filter_map(|e| playlist::resolve_entry(e, base))
            .filter(|p| self.importer.path_exists(p))
            .collect();
        let tracks = self.scanner.scan_paths(&paths)?;
        let ids: Vec<TrackId> = tracks.iter().map(|t| t.id.clone()).collect();
        self.repository.write().unwrap().save_many(tracks)?;
        Ok(ids)
    }
```

- [ ] **Step 4 : exécuter (doit passer)**

Run: `cargo test -p application`
Expected: PASS (tous les tests application).

- [ ] **Step 5 : mettre à jour le câblage `main.rs`**

Dans `src/main.rs`, ajouter l'import et l'importer, et passer le 3ᵉ argument à `LibraryUseCase::new` :

```rust
use infrastructure::{
    audio::rodio_player::RodioPlayer,
    local::file_scanner::LocalFileScanner,
    local::fs_importer::FsImporter,
    persistence::sqlite_repository::SqliteTrackRepository,
};
```

```rust
    let importer = Arc::new(FsImporter::new());
    let library = Arc::new(LibraryUseCase::new(scanner, repository, importer));
```

- [ ] **Step 6 : compiler**

Run: `cargo build`
Expected: compile (l'app n'utilise pas encore les nouvelles méthodes — c'est attendu).

- [ ] **Step 7 : commit**

```bash
git add crates/application/src/usecases/library_usecase.rs src/main.rs
git commit -m "feat(application): import (add_paths, bibliothèque gérée, playlists)"
```

---

## Checkpoint Phase A

- [ ] Run: `cargo test` — tous les tests passent.
- [ ] Run: `cargo clippy --all-targets -- -D warnings` — aucun warning.
- [ ] Run: `cargo build` — OK.

---

# PHASE B — Présentation (egui)

> Les widgets/vues sont des fonctions pures de rendu : elles reçoivent les données + un
> `&mut Vec<Action>` et **ne touchent pas** au verrou du player. `app.rs` applique les actions
> après le rendu. Le seul calcul testable (`rotation_angle`) est couvert en TDD ; le reste est
> vérifié en lançant l'app.

## Task B1 : dépendances UI + `theme.rs` + `action.rs` + scaffolding modules

**Files:**
- Modify: `crates/presentation/Cargo.toml`
- Create: `crates/presentation/src/theme.rs`
- Create: `crates/presentation/src/action.rs`
- Modify: `crates/presentation/src/lib.rs`

- [ ] **Step 1 : ajouter rfd + image**

Dans `crates/presentation/Cargo.toml`, sous `[dependencies]` :

```toml
rfd = "0.14"
image = { version = "0.25", default-features = false, features = ["jpeg", "png"] }
```

- [ ] **Step 2 : créer `theme.rs`** (déplace les constantes de `app.rs` + style global)

```rust
use eframe::egui::{self, Color32};

pub const ACCENT: Color32 = Color32::from_rgb(29, 185, 84);
pub const TEXT: Color32 = Color32::from_rgb(235, 235, 235);
pub const TEXT_DIM: Color32 = Color32::from_rgb(160, 160, 160);
pub const BG_APP: Color32 = Color32::from_rgb(18, 18, 18);
pub const BG_PANEL: Color32 = Color32::from_rgb(24, 24, 24);
pub const BG_SIDEBAR: Color32 = Color32::from_rgb(12, 12, 12);
pub const BG_ELEV: Color32 = Color32::from_rgb(32, 32, 32);
pub const BG_ROW_HOVER: Color32 = Color32::from_rgb(40, 40, 40);
pub const BG_ROW_ACTIVE: Color32 = Color32::from_rgb(28, 48, 28);
pub const ROUND: f32 = 8.0;

/// Applique un style sombre homogène (arrondis, espacements).
pub fn apply(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.visuals = egui::Visuals::dark();
    style.visuals.panel_fill = BG_APP;
    style.visuals.window_fill = BG_PANEL;
    style.visuals.override_text_color = Some(TEXT);
    style.visuals.widgets.inactive.rounding = egui::Rounding::same(ROUND);
    style.visuals.widgets.hovered.rounding = egui::Rounding::same(ROUND);
    style.visuals.widgets.active.rounding = egui::Rounding::same(ROUND);
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(10.0, 6.0);
    ctx.set_style(style);
}
```

- [ ] **Step 3 : créer `action.rs`**

```rust
use std::time::Duration;

/// Vues principales de l'application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Library,
    NowPlaying,
}

/// Intentions produites par les vues/widgets pendant le rendu, appliquées après coup par `app.rs`.
#[derive(Debug, Clone)]
pub enum Action {
    PlayIndex(usize),
    TogglePlay,
    Next,
    Prev,
    Seek(Duration),
    SetVolume(f32),
    ToggleShuffle,
    CycleRepeat,
    Show(View),
    PickFolderAndScan,
    PickFilesAndAdd,
    PickFolderAndImportCopy,
    PickPlaylist,
}
```

- [ ] **Step 4 : déclarer les modules dans `lib.rs`**

```rust
pub mod action;
pub mod app;
pub mod artwork;
pub mod theme;
pub mod views;
pub mod widgets;
```

- [ ] **Step 5 : créer les `mod.rs` des sous-dossiers** (placeholders qui seront remplis)

`crates/presentation/src/views/mod.rs` :

```rust
pub mod library;
pub mod now_playing;
```

`crates/presentation/src/widgets/mod.rs` :

```rust
pub mod player_bar;
pub mod sidebar;
pub mod turntable;
```

> Note : la compilation de cette task échouera tant que `artwork.rs` et les fichiers de
> `views`/`widgets` n'existent pas. Ils sont créés dans les tasks B2–B6 ; on ne compile
> qu'après B2 a minima. Ne pas committer avant que `cargo build` passe (fin de B2).

---

## Task B2 : `artwork.rs` (cache de textures)

**Files:**
- Create: `crates/presentation/src/artwork.rs`

- [ ] **Step 1 : implémenter le cache**

```rust
use std::collections::HashMap;
use std::sync::Arc;

use application::ports::artwork_port::ArtworkPort;
use domain::entities::track::Track;
use eframe::egui::{self, TextureHandle};

/// Cache de textures de pochettes. Clé = dossier de l'album (pistes d'un même album partagées).
pub struct ArtworkCache {
    provider: Arc<dyn ArtworkPort>,
    textures: HashMap<String, Option<TextureHandle>>,
}

impl ArtworkCache {
    pub fn new(provider: Arc<dyn ArtworkPort>) -> Self {
        Self { provider, textures: HashMap::new() }
    }

    fn key(track: &Track) -> String {
        track
            .path
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| track.path.to_string_lossy().to_string())
    }

    /// Renvoie la texture de pochette de la piste (chargée à la demande, mise en cache).
    pub fn texture(&mut self, ctx: &egui::Context, track: &Track) -> Option<TextureHandle> {
        if !track.has_artwork {
            return None;
        }
        let key = Self::key(track);
        if !self.textures.contains_key(&key) {
            let tex = self
                .provider
                .load(track)
                .and_then(|data| decode_texture(ctx, &key, &data.bytes));
            self.textures.insert(key.clone(), tex);
        }
        self.textures.get(&key).and_then(|o| o.clone())
    }
}

fn decode_texture(ctx: &egui::Context, name: &str, bytes: &[u8]) -> Option<TextureHandle> {
    let img = image::load_from_memory(bytes).ok()?;
    // Plafonne la taille (pochette label/vignette) : économise mémoire GPU.
    let img = img.resize(512, 512, image::imageops::FilterType::Triangle);
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let color = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], rgba.as_raw());
    Some(ctx.load_texture(name, color, egui::TextureOptions::LINEAR))
}
```

- [ ] **Step 2 : compiler** (après création des fichiers de B3–B6, voir note B1 ; à ce stade créer aussi des corps minimaux pour `turntable`/`sidebar`/`player_bar`/`library`/`now_playing` n'est pas nécessaire si on enchaîne B3→B6 avant de compiler).

Run: `cargo build -p presentation`
Expected: peut échouer si les widgets/vues sont vides — continuer B3→B6 puis compiler. Voir le checkpoint après B6.

---

## Task B3 : widget platine `turntable.rs` (+ `rotation_angle` en TDD)

**Files:**
- Create/replace: `crates/presentation/src/widgets/turntable.rs`
- Test: même fichier

- [ ] **Step 1 : écrire le test (échec attendu)**

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn rotation_angle_half_turn_at_60rpm_half_second() {
        let a = rotation_angle(Duration::from_millis(500), 60.0);
        assert!((a - std::f32::consts::PI).abs() < 1e-3, "got {a}");
    }

    #[test]
    fn rotation_angle_wraps_full_turn_to_zero() {
        let a = rotation_angle(Duration::from_secs(1), 60.0); // 1 tour
        assert!(a < 1e-3, "got {a}");
    }
}
```

- [ ] **Step 2 : exécuter (échec)**

Run: `cargo test -p presentation rotation_angle`
Expected: FAIL — fonction inexistante.

- [ ] **Step 3 : implémenter (au-dessus du module tests)**

```rust
use std::time::Duration;

use eframe::egui::{self, Color32, Pos2, Rect, Stroke, TextureHandle};
use eframe::egui::epaint::{Vertex, Mesh};

use crate::theme;

/// Angle de rotation (radians) pour un temps de lecture écoulé et une vitesse en tours/min.
/// `position` gèle naturellement en pause (l'audio ne progresse plus) => la platine se fige.
pub fn rotation_angle(elapsed: Duration, rpm: f32) -> f32 {
    let revs = elapsed.as_secs_f32() * (rpm / 60.0);
    (revs * std::f32::consts::TAU).rem_euclid(std::f32::consts::TAU)
}

/// Dessine la platine (vinyle + pochette ronde tournante) dans `rect`.
/// `cover` = texture de la pochette ; `angle` = rotation courante (radians).
pub fn draw(ui: &egui::Ui, rect: Rect, cover: Option<&TextureHandle>, angle: f32, playing: bool) {
    let painter = ui.painter_at(rect);
    let center = rect.center();
    let radius = rect.width().min(rect.height()) * 0.5;

    // Corps du vinyle
    painter.circle_filled(center, radius, Color32::from_rgb(15, 15, 15));
    // Sillons concentriques
    for i in 1..=7 {
        let r = radius * (0.45 + 0.07 * i as f32);
        if r < radius {
            painter.circle_stroke(center, r, Stroke::new(1.0, Color32::from_rgb(30, 30, 30)));
        }
    }

    // Pochette ronde au centre (label), tournante
    let label_r = radius * 0.42;
    match cover {
        Some(tex) => draw_rotated_disc(&painter, center, label_r, tex, angle),
        None => {
            painter.circle_filled(center, label_r, theme::BG_ELEV);
            painter.text(
                center,
                egui::Align2::CENTER_CENTER,
                "♪",
                egui::FontId::proportional(label_r),
                theme::TEXT_DIM,
            );
        }
    }
    // Trou central
    painter.circle_filled(center, radius * 0.03, Color32::from_rgb(5, 5, 5));

    // Repère tournant (rend la rotation visible même sans pochette)
    let marker = center + radius * 0.62 * egui::vec2(angle.cos(), angle.sin());
    let marker_color = if playing { theme::ACCENT } else { theme::TEXT_DIM };
    painter.circle_filled(marker, radius * 0.02, marker_color);
}

/// Dessine un disque texturé en faisant tourner la texture (UV fixes, positions pivotées).
fn draw_rotated_disc(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    tex: &TextureHandle,
    angle: f32,
) {
    const N: usize = 48;
    let mut mesh = Mesh::with_texture(tex.id());
    // Sommet central
    mesh.vertices.push(Vertex {
        pos: center,
        uv: egui::pos2(0.5, 0.5),
        color: Color32::WHITE,
    });
    for i in 0..N {
        let phi = i as f32 / N as f32 * std::f32::consts::TAU;
        // UV fixé au matériau (phi) ; position pivotée de `angle` => l'image tourne.
        let uv = egui::pos2(0.5 + 0.5 * phi.cos(), 0.5 + 0.5 * phi.sin());
        let p = center + radius * egui::vec2((phi + angle).cos(), (phi + angle).sin());
        mesh.vertices.push(Vertex { pos: p, uv, color: Color32::WHITE });
    }
    for i in 0..N {
        let a = 0u32;
        let b = 1 + i as u32;
        let c = 1 + ((i + 1) % N) as u32;
        mesh.add_triangle(a, b, c);
    }
    painter.add(mesh);
}
```

- [ ] **Step 4 : exécuter (doit passer)**

Run: `cargo test -p presentation rotation_angle`
Expected: PASS (2 tests).

> Pas de commit isolé : on compile l'ensemble présentation au checkpoint après B6.

---

## Task B4 : widget `sidebar.rs`

**Files:**
- Create/replace: `crates/presentation/src/widgets/sidebar.rs`

- [ ] **Step 1 : implémenter**

```rust
use eframe::egui::{self, RichText};

use crate::action::{Action, View};
use crate::theme;

/// Dessine la sidebar de navigation + actions d'import. Pousse des `Action`.
pub fn show(ui: &mut egui::Ui, current: View, scan_status: &str, actions: &mut Vec<Action>) {
    ui.add_space(10.0);
    ui.label(RichText::new("🎵 Music Player").size(18.0).strong().color(theme::TEXT));
    ui.add_space(16.0);

    nav_item(ui, "📚  Bibliothèque", current == View::Library, || {
        actions.push(Action::Show(View::Library));
    });
    nav_item(ui, "💿  En lecture", current == View::NowPlaying, || {
        actions.push(Action::Show(View::NowPlaying));
    });

    ui.add_space(18.0);
    ui.label(RichText::new("IMPORT").size(11.0).color(theme::TEXT_DIM));
    ui.add_space(4.0);

    if ui.button("📂  Choisir un dossier…").clicked() {
        actions.push(Action::PickFolderAndScan);
    }
    if ui.button("➕  Ajouter des fichiers…").clicked() {
        actions.push(Action::PickFilesAndAdd);
    }
    if ui.button("📥  Importer (copie)…").clicked() {
        actions.push(Action::PickFolderAndImportCopy);
    }
    if ui.button("🎶  Importer une playlist…").clicked() {
        actions.push(Action::PickPlaylist);
    }

    ui.add_space(18.0);
    ui.label(RichText::new("SOURCES").size(11.0).color(theme::TEXT_DIM));
    ui.add_space(4.0);
    ui.label(RichText::new("• Local").color(theme::TEXT));
    ui.label(RichText::new("• YouTube Music — bientôt").color(theme::TEXT_DIM));

    if !scan_status.is_empty() {
        ui.add_space(12.0);
        ui.label(RichText::new(scan_status).size(11.0).color(theme::TEXT_DIM));
    }
}

fn nav_item(ui: &mut egui::Ui, label: &str, active: bool, mut on_click: impl FnMut()) {
    let color = if active { theme::ACCENT } else { theme::TEXT };
    let resp = ui.add(
        egui::Button::new(RichText::new(label).size(14.0).color(color))
            .frame(false)
            .min_size(egui::vec2(180.0, 26.0)),
    );
    if resp.clicked() {
        on_click();
    }
}
```

---

## Task B5 : widget `player_bar.rs`

**Files:**
- Create/replace: `crates/presentation/src/widgets/player_bar.rs`

- [ ] **Step 1 : implémenter** (réutilise la logique de seek/contrôles existante, modularisée)

```rust
use std::time::Duration;

use eframe::egui::{self, Color32, RichText, Sense, TextureHandle};
use domain::entities::player_state::{PlaybackStatus, RepeatMode};

use crate::action::{Action, View};
use crate::theme;

pub struct PlayerBarState {
    pub status: PlaybackStatus,
    pub title: Option<(String, String)>, // (titre, "artiste — album")
    pub cover: Option<TextureHandle>,
    pub position: Duration,
    pub duration: Duration,
    pub volume: f32,
    pub shuffle: bool,
    pub repeat: RepeatMode,
}

fn fmt(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}", s / 60, s % 60)
}

pub fn show(ui: &mut egui::Ui, st: &PlayerBarState, actions: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        // Mini-pochette cliquable -> Now Playing
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(48.0, 48.0), Sense::click());
        let painter = ui.painter_at(rect);
        match &st.cover {
            Some(tex) => {
                let mut mesh = egui::Mesh::with_texture(tex.id());
                mesh.add_rect_with_uv(
                    rect,
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
                painter.add(mesh);
            }
            None => {
                painter.rect_filled(rect, theme::ROUND, theme::BG_ELEV);
                painter.text(rect.center(), egui::Align2::CENTER_CENTER, "♪",
                    egui::FontId::proportional(20.0), theme::TEXT_DIM);
            }
        }
        if resp.clicked() {
            actions.push(Action::Show(View::NowPlaying));
        }

        ui.add_space(8.0);
        ui.vertical(|ui| {
            match &st.title {
                Some((t, sub)) => {
                    ui.label(RichText::new(t).size(13.0).strong().color(theme::TEXT));
                    ui.label(RichText::new(sub).size(11.0).color(theme::TEXT_DIM));
                }
                None => {
                    ui.label(RichText::new("— Aucune piste —").size(13.0).color(theme::TEXT_DIM));
                }
            }
        });

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // Volume
            let mut vol = st.volume;
            if ui.add_sized([90.0, 18.0], egui::Slider::new(&mut vol, 0.0..=1.0).show_value(false)).changed() {
                actions.push(Action::SetVolume(vol));
            }
            ui.label(RichText::new("🔊").color(theme::TEXT_DIM));
            ui.add_space(8.0);

            let rep_color = if st.repeat != RepeatMode::None { theme::ACCENT } else { theme::TEXT_DIM };
            if icon(ui, if st.repeat == RepeatMode::One { "↺" } else { "↻" }, rep_color).clicked() {
                actions.push(Action::CycleRepeat);
            }
            if icon(ui, "⏭", theme::TEXT).clicked() {
                actions.push(Action::Next);
            }
            let play_lbl = if st.status == PlaybackStatus::Playing { "⏸" } else { "▶" };
            if ui.add_sized([36.0, 28.0], egui::Button::new(RichText::new(play_lbl).size(16.0))).clicked() {
                actions.push(Action::TogglePlay);
            }
            if icon(ui, "⏮", theme::TEXT).clicked() {
                actions.push(Action::Prev);
            }
            let sh_color = if st.shuffle { theme::ACCENT } else { theme::TEXT_DIM };
            if icon(ui, "⇄", sh_color).clicked() {
                actions.push(Action::ToggleShuffle);
            }
        });
    });

    // Barre de progression
    ui.horizontal(|ui| {
        ui.label(RichText::new(fmt(st.position)).size(11.0).color(theme::TEXT_DIM));
        let avail = ui.available_width() - 48.0;
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(avail, 6.0), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 3.0, Color32::from_rgb(70, 70, 70));
        let dur = st.duration.as_secs_f32().max(1.0);
        let ratio = (st.position.as_secs_f32() / dur).clamp(0.0, 1.0);
        let filled = rect.width() * ratio;
        if filled > 0.0 {
            painter.rect_filled(
                egui::Rect::from_min_size(rect.min, egui::vec2(filled, rect.height())),
                3.0,
                theme::ACCENT,
            );
        }
        if resp.clicked() || resp.dragged() {
            if let Some(p) = resp.interact_pointer_pos() {
                let r = ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
                actions.push(Action::Seek(Duration::from_secs_f32(r * dur)));
            }
        }
        ui.label(RichText::new(fmt(st.duration)).size(11.0).color(theme::TEXT_DIM));
    });
}

fn icon(ui: &mut egui::Ui, label: &str, color: Color32) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(label).size(16.0).color(color)).frame(false))
}
```

---

## Task B6 : vues `library.rs` & `now_playing.rs`

**Files:**
- Create/replace: `crates/presentation/src/views/library.rs`
- Create/replace: `crates/presentation/src/views/now_playing.rs`

- [ ] **Step 1 : `views/library.rs`** (liste avec vignettes)

```rust
use eframe::egui::{self, Color32, Sense};
use domain::entities::track::{Track, TrackId};

use crate::action::Action;
use crate::artwork::ArtworkCache;
use crate::theme;

/// Affiche la barre de recherche + la liste. Renvoie `true` si la recherche a changé.
pub fn show(
    ui: &mut egui::Ui,
    tracks: &[Track],
    current_id: Option<&TrackId>,
    search: &mut String,
    artwork: &mut ArtworkCache,
    actions: &mut Vec<Action>,
) -> bool {
    let search_changed = ui
        .add(
            egui::TextEdit::singleline(search)
                .hint_text("Rechercher titres, artistes, albums…")
                .desired_width(f32::INFINITY),
        )
        .changed();
    ui.add_space(6.0);

    egui::ScrollArea::vertical()
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            for (idx, track) in tracks.iter().enumerate() {
                let is_current = current_id == Some(&track.id);
                let (rect, resp) =
                    ui.allocate_exact_size(egui::vec2(ui.available_width(), 52.0), Sense::click());
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                let painter = ui.painter_at(rect);
                let bg = if is_current {
                    theme::BG_ROW_ACTIVE
                } else if resp.hovered() {
                    theme::BG_ROW_HOVER
                } else {
                    theme::BG_PANEL
                };
                painter.rect_filled(rect, theme::ROUND, bg);

                // Vignette
                let thumb = egui::Rect::from_min_size(
                    rect.left_top() + egui::vec2(6.0, 6.0),
                    egui::vec2(40.0, 40.0),
                );
                match artwork.texture(ui.ctx(), track) {
                    Some(tex) => {
                        let mut mesh = egui::Mesh::with_texture(tex.id());
                        mesh.add_rect_with_uv(
                            thumb,
                            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                        painter.add(mesh);
                    }
                    None => {
                        painter.rect_filled(thumb, 4.0, theme::BG_ELEV);
                        painter.text(thumb.center(), egui::Align2::CENTER_CENTER, "♪",
                            egui::FontId::proportional(18.0), theme::TEXT_DIM);
                    }
                }

                let text_color = if is_current { theme::ACCENT } else { theme::TEXT };
                let x = thumb.right() + 10.0;
                painter.text(
                    egui::pos2(x, rect.center().y - 8.0),
                    egui::Align2::LEFT_CENTER,
                    &track.title,
                    egui::FontId::proportional(14.0),
                    text_color,
                );
                painter.text(
                    egui::pos2(x, rect.center().y + 10.0),
                    egui::Align2::LEFT_CENTER,
                    format!("{} — {}", track.artist, track.album),
                    egui::FontId::proportional(12.0),
                    theme::TEXT_DIM,
                );
                painter.text(
                    egui::pos2(rect.right() - 10.0, rect.center().y),
                    egui::Align2::RIGHT_CENTER,
                    track.duration_str(),
                    egui::FontId::proportional(12.0),
                    theme::TEXT_DIM,
                );

                if resp.double_clicked() {
                    actions.push(Action::PlayIndex(idx));
                }
                ui.add_space(4.0);
            }
        });

    search_changed
}
```

- [ ] **Step 2 : `views/now_playing.rs`**

```rust
use std::time::Duration;

use eframe::egui::{self, Color32, RichText, Sense, TextureHandle};
use domain::entities::player_state::PlaybackStatus;

use crate::action::Action;
use crate::theme;
use crate::widgets::turntable;

pub struct NowPlaying {
    pub status: PlaybackStatus,
    pub title: Option<(String, String, String)>, // (titre, artiste, album)
    pub cover: Option<TextureHandle>,
    pub position: Duration,
    pub duration: Duration,
}

fn fmt(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}", s / 60, s % 60)
}

pub fn show(ui: &mut egui::Ui, np: &NowPlaying, actions: &mut Vec<Action>) {
    ui.vertical_centered(|ui| {
        ui.add_space(16.0);

        // Platine
        let side = ui.available_width().min(360.0);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(side, side), Sense::hover());
        let playing = np.status == PlaybackStatus::Playing;
        let angle = turntable::rotation_angle(np.position, 33.3);
        turntable::draw(ui, rect, np.cover.as_ref(), angle, playing);

        ui.add_space(16.0);
        match &np.title {
            Some((t, artist, album)) => {
                ui.label(RichText::new(t).size(22.0).strong().color(theme::TEXT));
                ui.label(RichText::new(format!("{artist} — {album}")).size(14.0).color(theme::TEXT_DIM));
            }
            None => {
                ui.label(RichText::new("Aucune piste en cours").size(18.0).color(theme::TEXT_DIM));
            }
        }

        ui.add_space(16.0);
        // Progression
        let bar_w = side;
        ui.horizontal(|ui| {
            let pad = ((ui.available_width() - bar_w) / 2.0).max(0.0);
            ui.add_space(pad);
            ui.label(RichText::new(fmt(np.position)).size(12.0).color(theme::TEXT_DIM));
            let avail = bar_w - 90.0;
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(avail, 8.0), Sense::click_and_drag());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 4.0, Color32::from_rgb(70, 70, 70));
            let dur = np.duration.as_secs_f32().max(1.0);
            let ratio = (np.position.as_secs_f32() / dur).clamp(0.0, 1.0);
            let filled = rect.width() * ratio;
            if filled > 0.0 {
                painter.rect_filled(
                    egui::Rect::from_min_size(rect.min, egui::vec2(filled, rect.height())),
                    4.0,
                    theme::ACCENT,
                );
            }
            if resp.clicked() || resp.dragged() {
                if let Some(p) = resp.interact_pointer_pos() {
                    let r = ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
                    actions.push(Action::Seek(Duration::from_secs_f32(r * dur)));
                }
            }
            ui.label(RichText::new(fmt(np.duration)).size(12.0).color(theme::TEXT_DIM));
        });

        ui.add_space(16.0);
        // Gros contrôles
        ui.horizontal(|ui| {
            let pad = ((ui.available_width() - 200.0) / 2.0).max(0.0);
            ui.add_space(pad);
            if ui.add_sized([48.0, 40.0], egui::Button::new(RichText::new("⏮").size(22.0))).clicked() {
                actions.push(Action::Prev);
            }
            let play_lbl = if playing { "⏸" } else { "▶" };
            if ui.add_sized([56.0, 44.0], egui::Button::new(RichText::new(play_lbl).size(24.0))).clicked() {
                actions.push(Action::TogglePlay);
            }
            if ui.add_sized([48.0, 40.0], egui::Button::new(RichText::new("⏭").size(22.0))).clicked() {
                actions.push(Action::Next);
            }
        });

        if ui.button("← Retour à la bibliothèque").clicked() {
            actions.push(Action::Show(crate::action::View::Library));
        }
    });

    // Animation fluide pendant la lecture
    if np.status == PlaybackStatus::Playing {
        ui.ctx().request_repaint();
    }
}
```

---

## Task B7 : réécriture `app.rs` (état, routage, application des actions, rfd)

**Files:**
- Replace: `crates/presentation/src/app.rs`

- [ ] **Step 1 : réécrire entièrement `app.rs`**

```rust
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use eframe::egui::{self, Margin};
use application::usecases::library_usecase::LibraryUseCase;
use application::usecases::player_usecase::PlayerUseCase;
use domain::entities::player_state::PlaybackStatus;
use domain::entities::track::{Track, TrackId};

use crate::action::{Action, View};
use crate::artwork::ArtworkCache;
use crate::theme;
use crate::views::{library, now_playing};
use crate::widgets::{player_bar, sidebar};

pub struct MusicPlayerApp {
    player: Arc<RwLock<PlayerUseCase>>,
    library: Arc<LibraryUseCase>,
    artwork: ArtworkCache,
    tracks: Vec<Track>,
    search_query: String,
    music_dir: String,
    library_root: PathBuf,
    scan_status: String,
    view: View,
    last_tick: std::time::Instant,
}

impl MusicPlayerApp {
    pub fn new(
        player: Arc<RwLock<PlayerUseCase>>,
        library: Arc<LibraryUseCase>,
        artwork: ArtworkCache,
        default_music_dir: PathBuf,
        library_root: PathBuf,
    ) -> Self {
        let mut app = Self {
            player,
            library,
            artwork,
            tracks: Vec::new(),
            search_query: String::new(),
            music_dir: default_music_dir.to_string_lossy().to_string(),
            library_root,
            scan_status: String::new(),
            view: View::Library,
            last_tick: std::time::Instant::now(),
        };
        app.refresh_tracks();
        if app.tracks.is_empty() && default_music_dir.exists() {
            app.do_scan();
        }
        app
    }

    fn do_scan(&mut self) {
        let path = PathBuf::from(&self.music_dir);
        match self.library.scan_and_index(&path) {
            Ok(n) => self.scan_status = format!("{n} pistes"),
            Err(e) => self.scan_status = format!("Erreur : {e}"),
        }
        self.refresh_tracks();
    }

    fn refresh_tracks(&mut self) {
        self.tracks = if self.search_query.is_empty() {
            self.library.get_all_tracks().unwrap_or_default()
        } else {
            self.library.search(&self.search_query).unwrap_or_default()
        };
        let ids: Vec<TrackId> = self.tracks.iter().map(|t| t.id.clone()).collect();
        self.player.write().unwrap().set_queue(ids);
    }

    fn track_by_id(&self, id: &TrackId) -> Option<&Track> {
        self.tracks.iter().find(|t| &t.id == id)
    }

    fn apply(&mut self, action: Action) {
        match action {
            Action::PlayIndex(i) => {
                let _ = self.player.write().unwrap().play_queue_at(i);
            }
            Action::TogglePlay => {
                let _ = self.player.write().unwrap().toggle_play_pause();
            }
            Action::Next => {
                let _ = self.player.write().unwrap().skip_to_next();
            }
            Action::Prev => {
                let _ = self.player.write().unwrap().previous();
            }
            Action::Seek(p) => {
                let _ = self.player.write().unwrap().seek(p);
            }
            Action::SetVolume(v) => {
                let _ = self.player.write().unwrap().set_volume(v);
            }
            Action::ToggleShuffle => self.player.write().unwrap().toggle_shuffle(),
            Action::CycleRepeat => self.player.write().unwrap().cycle_repeat(),
            Action::Show(v) => self.view = v,
            Action::PickFolderAndScan => {
                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    self.music_dir = dir.to_string_lossy().to_string();
                    self.do_scan();
                }
            }
            Action::PickFilesAndAdd => {
                if let Some(files) = rfd::FileDialog::new()
                    .add_filter("Audio", LocalFileScannerExts::ALL)
                    .pick_files()
                {
                    match self.library.add_paths(&files) {
                        Ok(n) => self.scan_status = format!("+{n} pistes ajoutées"),
                        Err(e) => self.scan_status = format!("Erreur : {e}"),
                    }
                    self.refresh_tracks();
                }
            }
            Action::PickFolderAndImportCopy => {
                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    match self.library.import_into_library(&[dir], &self.library_root) {
                        Ok(n) => self.scan_status = format!("{n} pistes importées"),
                        Err(e) => self.scan_status = format!("Erreur : {e}"),
                    }
                    self.refresh_tracks();
                }
            }
            Action::PickPlaylist => {
                if let Some(file) = rfd::FileDialog::new()
                    .add_filter("Playlist", &["m3u", "m3u8", "pls"])
                    .pick_file()
                {
                    match self.library.import_playlist(&file) {
                        Ok(ids) => {
                            self.scan_status = format!("{} pistes (playlist)", ids.len());
                            self.refresh_tracks();
                            let _ = self.player.write().unwrap().play_ids(ids);
                            self.view = View::NowPlaying;
                        }
                        Err(e) => self.scan_status = format!("Erreur : {e}"),
                    }
                }
            }
        }
    }
}

/// Liste d'extensions audio pour le filtre de dialogue (miroir du scanner).
struct LocalFileScannerExts;
impl LocalFileScannerExts {
    const ALL: &'static [&'static str] =
        &["mp3", "flac", "ogg", "wav", "m4a", "aac", "opus", "wma", "ape", "mpc"];
}

impl eframe::App for MusicPlayerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        theme::apply(ctx);

        if self.last_tick.elapsed() > Duration::from_millis(250) {
            self.player.write().unwrap().tick();
            self.last_tick = std::time::Instant::now();
        }

        // Snapshot de l'état du player
        let (status, current_id, position, total_dur, volume, shuffle, repeat) = {
            let p = self.player.read().unwrap();
            let s = p.get_state();
            (s.status, s.current_track_id.clone(), s.position, s.duration, s.volume, s.shuffle, s.repeat)
        };

        // Pochette + titres de la piste courante
        let current_track = current_id.as_ref().and_then(|id| self.track_by_id(id)).cloned();
        let cover = current_track.as_ref().and_then(|t| self.artwork.texture(ctx, t));

        let mut actions: Vec<Action> = Vec::new();

        // Sidebar
        egui::SidePanel::left("sidebar")
            .resizable(false)
            .exact_width(210.0)
            .frame(egui::Frame::none().fill(theme::BG_SIDEBAR).inner_margin(Margin::same(12.0)))
            .show(ctx, |ui| {
                sidebar::show(ui, self.view, &self.scan_status, &mut actions);
            });

        // Barre de lecture (bas)
        let bar_state = player_bar::PlayerBarState {
            status,
            title: current_track
                .as_ref()
                .map(|t| (t.title.clone(), format!("{} — {}", t.artist, t.album))),
            cover: cover.clone(),
            position,
            duration: total_dur,
            volume,
            shuffle,
            repeat,
        };
        egui::TopBottomPanel::bottom("player_bar")
            .frame(egui::Frame::none().fill(theme::BG_PANEL).inner_margin(Margin {
                left: 16.0,
                right: 16.0,
                top: 8.0,
                bottom: 8.0,
            }))
            .min_height(96.0)
            .show(ctx, |ui| {
                player_bar::show(ui, &bar_state, &mut actions);
            });

        // Vue centrale
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(theme::BG_APP).inner_margin(Margin::same(12.0)))
            .show(ctx, |ui| match self.view {
                View::Library => {
                    let changed = library::show(
                        ui,
                        &self.tracks,
                        current_id.as_ref(),
                        &mut self.search_query,
                        &mut self.artwork,
                        &mut actions,
                    );
                    if changed {
                        self.refresh_tracks();
                    }
                }
                View::NowPlaying => {
                    let np = now_playing::NowPlaying {
                        status,
                        title: current_track
                            .as_ref()
                            .map(|t| (t.title.clone(), t.artist.clone(), t.album.clone())),
                        cover: cover.clone(),
                        position,
                        duration: total_dur,
                    };
                    now_playing::show(ui, &np, &mut actions);
                }
            });

        // Application des actions (après rendu)
        for action in actions {
            self.apply(action);
        }

        if status == PlaybackStatus::Playing && self.view == View::Library {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }
}
```

> Note : la recherche est gérée directement via `&mut self.search_query` dans `library::show`
> (retour booléen `changed`), pas via une `Action` — d'où le `if changed { self.refresh_tracks(); }`.

- [ ] **Step 2 : mettre à jour `main.rs`** (construire le cache pochette + nouveaux args)

Dans `src/main.rs`, après la construction de `library`, ajouter le provider de pochettes et passer les nouveaux arguments à l'app :

```rust
use application::ports::artwork_port::ArtworkPort;
use infrastructure::local::artwork_provider::LocalArtworkProvider;
use presentation::artwork::ArtworkCache;
```

```rust
    let artwork_provider: Arc<dyn ArtworkPort> = Arc::new(LocalArtworkProvider::new());
    let artwork = ArtworkCache::new(artwork_provider);

    let library_root = dirs::audio_dir()
        .unwrap_or_else(|| music_dir.clone())
        .join("MusicPlayer");
```

Remplacer la fermeture de création de l'app :

```rust
        Box::new(move |_cc| -> Box<dyn eframe::App> {
            Box::new(MusicPlayerApp::new(player, library, artwork, music_dir, library_root))
        }),
```

- [ ] **Step 3 : compiler**

Run: `cargo build`
Expected: compile sans erreur.

- [ ] **Step 4 : exécuter clippy et corriger**

Run: `cargo clippy --all-targets -- -D warnings`
Expected: aucun warning (corriger imports inutilisés, `PhantomData` superflus le cas échéant — si `PlayerBarState`/`NowPlaying` n'ont pas besoin du lifetime, retirer le champ `_marker` et le paramètre de lifetime).

- [ ] **Step 5 : vérification manuelle**

Run: `cargo run`
Vérifier : sidebar, navigation Bibliothèque/En lecture, vignettes, dialogues d'import (dossier/fichiers/copie/playlist), platine qui tourne en lecture et se fige en pause.

- [ ] **Step 6 : commit**

```bash
git add crates/presentation src/main.rs
git commit -m "feat(ui): sidebar, thème, vignettes, vue Now Playing + platine animée, dialogues rfd"
```

---

## Checkpoint final

- [ ] Run: `cargo test` — tous les tests passent.
- [ ] Run: `cargo clippy --all-targets -- -D warnings` — propre.
- [ ] Run: `cargo build --release` — OK.
- [ ] Vérification manuelle complète des critères d'acceptation de la spec (§11) :
  bibliothèque persistée rechargée ; dialogue dossier natif ; 3 modes d'import ; vignettes ;
  platine qui tourne/figée ; shuffle effectif.

---

## Notes d'implémentation / pièges

- **egui 0.27 — sommets texturés** : `egui::epaint::Vertex { pos, uv, color }` poussé
  directement dans `mesh.vertices` ; les indices via `add_triangle`. `painter.add(mesh)`
  fonctionne (`From<Mesh> for Shape`). Pour les rectangles texturés (vignettes), utiliser
  `Mesh::add_rect_with_uv`.
- **Décodage pochette** : `image::load_from_memory` détecte le format aux octets magiques —
  on ne dépend pas du type MIME de lofty. Features `image` limitées à `jpeg`+`png`.
- **Pause = figée** : la platine est pilotée par `PlayerState.position` (position audio), qui
  ne progresse pas en pause ; aucun état supplémentaire requis.
- **Idempotence du scan** : `TrackId::from_path` garantit qu'un re-scan ne crée pas de doublons
  (clé primaire stable en base).
- **rfd** est modal/synchrone : appelé dans `apply` (hors closures de rendu), ce qui bloque
  brièvement l'UI le temps du dialogue — acceptable pour un lecteur desktop.
- **`PlayerBarState`/`NowPlaying`** sont des structs de données possédées (Strings + `TextureHandle`
  cloné) : pas de lifetime ni de `PhantomData`. `TextureHandle` est un `Arc` interne, son clone
  est bon marché.
