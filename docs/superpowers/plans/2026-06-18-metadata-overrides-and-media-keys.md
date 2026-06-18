# Édition non destructive & contrôles média — Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development. Steps use checkbox (`- [ ]`).

**Goal:** (B) clic droit pour éditer infos/pochette en **non destructif** (overrides appliqués à la lecture, pochette d'album stockée à part) ; (A) contrôles média clavier (SMTC, desktop).

**Convention :** préfixer `rtk` ; ne PAS lancer `cargo run` en sous-agent.

Base : `feat/modern-ui-turntable-import`. Spec : `docs/superpowers/specs/2026-06-18-metadata-overrides-and-media-keys-design.md`.

Signatures de référence (cohérence inter-unités) :
- `domain::entities::track::TrackOverride { title:Option<String>, artist:Option<String>, album:Option<String>, track_number:Option<u32>, year:Option<u32>, genre:Option<String> }` (`#[derive(Debug, Clone, Default)]`).
- `TrackRepository::set_override(&mut self, id:&TrackId, ov:TrackOverride) -> Result<(), DomainError>`.
- `LibraryUseCase::new(scanner, repository, importer, covers_dir: PathBuf)`.
- `LibraryUseCase::update_track_info(&self, id:&TrackId, ov:TrackOverride)`, `update_album_info(&self, ids:&[TrackId], ov:TrackOverride)`, `set_album_cover(&self, album_dir:&Path, source_image:&Path)`.
- `LocalArtworkProvider::new(covers_dir: PathBuf)`.
- Clé pochette = `TrackId::from_path(album_dir).to_string()`.

---

## Task 1 (Unité 1) — Backend overrides + pochette d'album

**Files:** `crates/domain/src/entities/track.rs` ; `crates/domain/src/repositories/track_repository.rs` ; `crates/infrastructure/src/persistence/sqlite_repository.rs` ; `crates/infrastructure/src/persistence/in_memory_repository.rs` ; `crates/infrastructure/src/local/artwork_provider.rs` ; `crates/application/src/usecases/library_usecase.rs` (+ tests) ; `src/main.rs` ; `crates/android-app/src/lib.rs`.

- [ ] **Step 1 : `TrackOverride` (domain)**

Dans `crates/domain/src/entities/track.rs`, ajouter :

```rust
/// Surcharge non destructive des métadonnées d'une piste (appliquée à la lecture).
/// `None` = garder la valeur de base ; `Some` = valeur affichée.
#[derive(Debug, Clone, Default)]
pub struct TrackOverride {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub track_number: Option<u32>,
    pub year: Option<u32>,
    pub genre: Option<String>,
}
```

- [ ] **Step 2 : étendre le trait `TrackRepository`**

Dans `crates/domain/src/repositories/track_repository.rs`, ajouter (et l'import `TrackOverride`) :

```rust
use crate::entities::track::{Track, TrackId, TrackOverride};
```
```rust
    /// Enregistre/maj la surcharge non destructive d'une piste.
    fn set_override(&mut self, id: &TrackId, ov: TrackOverride) -> Result<(), DomainError>;
```

- [ ] **Step 3 : SQLite — table `overrides` + COALESCE + `set_override`**

Dans `sqlite_repository.rs` :
- `init_schema` : ajouter au batch
  ```sql
  CREATE TABLE IF NOT EXISTS overrides (
      track_id     TEXT PRIMARY KEY,
      title        TEXT,
      artist       TEXT,
      album        TEXT,
      track_number INTEGER,
      year         INTEGER,
      genre        TEXT
  );
  ```
- Remplacer le `SELECT` des trois lectures par une version jointe (exemple `find_all`) :
  ```rust
  "SELECT t.id,
          COALESCE(o.title,  t.title),
          COALESCE(o.artist, t.artist),
          COALESCE(o.album,  t.album),
          t.path, t.duration_ms,
          COALESCE(o.track_number, t.track_number),
          COALESCE(o.year,   t.year),
          COALESCE(o.genre,  t.genre),
          t.has_artwork
   FROM tracks t LEFT JOIN overrides o ON o.track_id = t.id
   ORDER BY COALESCE(o.artist,t.artist), COALESCE(o.album,t.album), COALESCE(o.track_number,t.track_number), COALESCE(o.title,t.title)"
  ```
  Pour `find_by_id` : `WHERE t.id = ?1`. Pour `search` : `WHERE lower(COALESCE(o.title,t.title)) LIKE ?1 OR lower(COALESCE(o.artist,t.artist)) LIKE ?1 OR lower(COALESCE(o.album,t.album)) LIKE ?1 ORDER BY COALESCE(o.title,t.title)`.
  `row_to_track` est **inchangé** (mêmes positions de colonnes, valeurs déjà coalescées).
- `set_override` :
  ```rust
  fn set_override(&mut self, id: &TrackId, ov: TrackOverride) -> Result<(), DomainError> {
      self.conn.lock().unwrap().execute(
          "INSERT OR REPLACE INTO overrides (track_id, title, artist, album, track_number, year, genre)
           VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
          params![ id.0.to_string(), ov.title, ov.artist, ov.album, ov.track_number, ov.year, ov.genre ],
      ).map_err(|e| DomainError::Storage(e.to_string()))?;
      Ok(())
  }
  ```
  (Ajouter `use domain::entities::track::TrackOverride;`.)

- [ ] **Step 4 : In-memory — overrides**

Dans `in_memory_repository.rs` : ajouter un champ `overrides: HashMap<TrackId, TrackOverride>` (init vide dans `new`), une fonction d'application :
```rust
fn apply_override(mut t: Track, ov: Option<&TrackOverride>) -> Track {
    if let Some(o) = ov {
        if let Some(v) = &o.title { t.title = v.clone(); }
        if let Some(v) = &o.artist { t.artist = v.clone(); }
        if let Some(v) = &o.album { t.album = v.clone(); }
        if o.track_number.is_some() { t.track_number = o.track_number; }
        if o.year.is_some() { t.year = o.year; }
        if let Some(v) = &o.genre { t.genre = Some(v.clone()); }
    }
    t
}
```
Appliquer dans `find_by_id`/`find_all`/`search` (overlay `self.overrides.get(&id)`), et `set_override` insère. (Import `TrackOverride`.)

- [ ] **Step 5 : tests SQLite + in-memory (TDD)**

Test (à mettre dans chaque module persistence) :
```rust
#[test]
fn override_overrides_at_read_and_survives_resave() {
    let mut repo = /* SqliteTrackRepository::open_in_memory() | InMemoryTrackRepository::new() */;
    let mut t = Track::new("Base", "BaseArtist", "BaseAlbum", PathBuf::from("/m/x.mp3"));
    t.id = domain::entities::track::TrackId::from_path(&t.path);
    repo.save(t.clone()).unwrap();
    repo.set_override(&t.id, domain::entities::track::TrackOverride {
        title: Some("Edited".into()), ..Default::default()
    }).unwrap();
    assert_eq!(repo.find_by_id(&t.id).unwrap().unwrap().title, "Edited");
    repo.save(t.clone()).unwrap(); // re-scan/re-save de la base
    assert_eq!(repo.find_by_id(&t.id).unwrap().unwrap().title, "Edited", "l'override survit");
}
```
Lancer rouge → implémenter (steps 3-4) → vert.

- [ ] **Step 6 : `LocalArtworkProvider` — override de pochette**

`new(covers_dir: PathBuf)` (champ stocké). Dans `load`, avant l'embarqué/voisin :
```rust
if let Some(parent) = track.path.parent() {
    let key = domain::entities::track::TrackId::from_path(parent).to_string();
    let candidate = self.covers_dir.join(&key);
    if let Ok(bytes) = std::fs::read(&candidate) {
        return Some(ArtworkData { bytes });
    }
}
```
(`LocalArtworkProvider` devient `struct LocalArtworkProvider { covers_dir: PathBuf }` ; `Default` retiré ou adapté.)

- [ ] **Step 7 : `LibraryUseCase` — covers_dir + use-cases**

`new(scanner, repository, importer, covers_dir: PathBuf)` (champ `covers_dir`). Ajouter :
```rust
pub fn update_track_info(&self, id: &TrackId, ov: TrackOverride) -> Result<(), DomainError> {
    self.repository.write().unwrap().set_override(id, ov)
}
pub fn update_album_info(&self, ids: &[TrackId], ov: TrackOverride) -> Result<(), DomainError> {
    let mut repo = self.repository.write().unwrap();
    for id in ids { repo.set_override(id, ov.clone())?; }
    Ok(())
}
pub fn set_album_cover(&self, album_dir: &Path, source_image: &Path) -> Result<(), DomainError> {
    self.importer.ensure_dir(&self.covers_dir)?;
    let key = TrackId::from_path(album_dir).to_string();
    self.importer.copy_file(source_image, &self.covers_dir.join(key))
}
```
(Imports : `TrackOverride`, `TrackId`, `Path`.)

- [ ] **Step 8 : tests `LibraryUseCase` (doublures)**

Mettre à jour la doublure `MemRepo` (impl `set_override`, applique en `find_*` via un `HashMap`), passer `covers_dir` à `LibraryUseCase::new` dans tous les tests. Ajouter :
```rust
#[test]
fn update_album_info_applies_to_all_tracks() { /* 2 pistes, update_album_info(album="X"), find_all => album=="X" pour les 2 */ }
#[test]
fn set_album_cover_copies_to_covers_dir() { /* FakeImporter enregistre la copie vers covers_dir/<clé(album_dir)> */ }
```

- [ ] **Step 9 : câblage `main.rs` + `android-app/src/lib.rs`**

Calculer `covers_dir = data_dir.join("covers")` ; passer à `LibraryUseCase::new(scanner, repository, importer, covers_dir.clone())` et `LocalArtworkProvider::new(covers_dir)`. (Android : `data_dir.join("covers")` aussi.)

- [ ] **Step 10 : build + tests + clippy + commit**

`cargo test --workspace`, `cargo build`, `cargo clippy --all-targets -- -D warnings`.
```bash
git add -A && git commit -m "feat: overrides de métadonnées non destructifs + pochette d'album (override)"
```

---

## Task 2 (Unité 2) — Présentation : menus contextuels + formulaire + pochette

**Files:** `crates/presentation/src/action.rs` ; `crates/presentation/src/artwork.rs` ; `crates/presentation/src/views/library.rs` ; `crates/presentation/src/views/albums.rs` ; `crates/presentation/src/app.rs`.

- [ ] **Step 1 : `ArtworkCache::texture` + `clear`**

Dans `artwork.rs` : retirer le court-circuit `if !track.has_artwork { return None; }` (toujours passer par le fournisseur, le cache évite la répétition). Ajouter :
```rust
pub fn clear(&mut self) { self.textures.clear(); }
```

- [ ] **Step 2 : actions**

Dans `action.rs`, ajouter (et `use domain::entities::track::TrackOverride;`) :
```rust
    EditTrack(TrackId),
    EditAlbum(String),               // titre d'album
    PickAlbumCover(std::path::PathBuf), // dossier de l'album
    SaveOverride { ids: Vec<TrackId>, ov: TrackOverride },
```

- [ ] **Step 3 : menus contextuels**

Dans `views/library.rs` (`track_list`) et `views/albums.rs` (grille + détail), ajouter sur la `Response` de chaque ligne/carte :
```rust
resp.context_menu(|ui| {
    if ui.button("Lire").clicked() { actions.push(/* PlayIndex/PlayTracks adéquat */); ui.close_menu(); }
    if ui.button("Modifier les infos…").clicked() { actions.push(Action::EditTrack(track.id.clone())); ui.close_menu(); }
    if ui.button("Changer la pochette de l'album…").clicked() {
        if let Some(dir) = track.path.parent() { actions.push(Action::PickAlbumCover(dir.to_path_buf())); }
        ui.close_menu();
    }
});
```
Pour la carte d'album (grille) : « Modifier l'album… » → `Action::EditAlbum(album.title.clone())` ; « Changer la pochette… » → `PickAlbumCover(<dossier de la 1ʳᵉ piste>)`.

- [ ] **Step 4 : état + formulaire d'édition (`app.rs`)**

Ajouter un état :
```rust
struct EditState {
    title: String, artist: String, album: String,
    track_number: String, year: String, genre: String,
    ids: Vec<TrackId>,   // 1 piste, ou toutes les pistes d'un album
    heading: String,
}
```
Champ `editing: Option<EditState>` dans `MusicPlayerApp` (init `None`).
Dans `update()`, si `Some`, afficher une fenêtre :
```rust
let mut keep_open = true;
let mut submit = false;
if let Some(ed) = &mut self.editing {
    egui::Window::new(&ed.heading).collapsible(false).resizable(false).open(&mut keep_open).show(ctx, |ui| {
        egui::Grid::new("edit").num_columns(2).show(ui, |ui| {
            ui.label("Titre"); ui.text_edit_singleline(&mut ed.title); ui.end_row();
            ui.label("Artiste"); ui.text_edit_singleline(&mut ed.artist); ui.end_row();
            ui.label("Album"); ui.text_edit_singleline(&mut ed.album); ui.end_row();
            ui.label("N° piste"); ui.text_edit_singleline(&mut ed.track_number); ui.end_row();
            ui.label("Année"); ui.text_edit_singleline(&mut ed.year); ui.end_row();
            ui.label("Genre"); ui.text_edit_singleline(&mut ed.genre); ui.end_row();
        });
        ui.horizontal(|ui| {
            if ui.button("Enregistrer").clicked() { submit = true; }
            if ui.button("Annuler").clicked() { keep_open = false; }
        });
    });
}
if submit {
    if let Some(ed) = self.editing.take() {
        let ov = TrackOverride {
            title: non_empty(ed.title), artist: non_empty(ed.artist), album: non_empty(ed.album),
            track_number: ed.track_number.trim().parse().ok(),
            year: ed.year.trim().parse().ok(),
            genre: non_empty(ed.genre),
        };
        actions.push(Action::SaveOverride { ids: ed.ids, ov });
    }
} else if !keep_open {
    self.editing = None;
}
```
avec un helper `fn non_empty(s: String) -> Option<String> { let s = s.trim(); if s.is_empty() { None } else { Some(s.to_string()) } }`.

- [ ] **Step 5 : handlers d'actions (`app.rs::apply`)**

```rust
Action::EditTrack(id) => {
    if let Some(t) = self.track_by_id(&id) {
        self.editing = Some(EditState {
            title: t.title.clone(), artist: t.artist.clone(), album: t.album.clone(),
            track_number: t.track_number.map(|n| n.to_string()).unwrap_or_default(),
            year: t.year.map(|n| n.to_string()).unwrap_or_default(),
            genre: t.genre.clone().unwrap_or_default(),
            ids: vec![id.clone()], heading: "Modifier la piste".into(),
        });
    }
}
Action::EditAlbum(title) => {
    if let Some(al) = self.albums.iter().find(|a| a.title == title) {
        let ids = al.tracks.iter().map(|t| t.id.clone()).collect();
        self.editing = Some(EditState {
            title: String::new(), artist: al.artist.clone(), album: al.title.clone(),
            track_number: String::new(), year: String::new(), genre: String::new(),
            ids, heading: format!("Modifier l'album : {}", al.title),
        });
        // NB : pour un album, « Titre » (piste) est ignoré à l'enregistrement (voir note).
    }
}
Action::PickAlbumCover(dir) => {
    if let Some(img) = rfd::FileDialog::new().add_filter("Image", &["jpg","jpeg","png"]).pick_file() {
        match self.library.set_album_cover(&dir, &img) {
            Ok(()) => { self.artwork.clear(); self.scan_status = "Pochette mise à jour".into(); }
            Err(e) => self.scan_status = format!("Erreur : {e}"),
        }
    }
}
Action::SaveOverride { ids, ov } => {
    let _ = self.library.update_album_info(&ids, ov); // 1 ou N ids
    self.refresh_tracks();
}
```
> Note album : pour `EditAlbum`, ne pas écraser le **titre de piste** de chaque piste. À l'enregistrement d'un album, mettre `ov.title = None` (ne pas propager le champ Titre). Implémentation simple : dans le formulaire, masquer/ignorer le champ « Titre » quand `ed.ids.len() > 1`, et forcer `title: None` dans l'`ov` pour ce cas.

- [ ] **Step 6 : build + tests + clippy + commit** (`cargo build`/`test`/`clippy`; pas de `cargo run`).
```bash
git add crates/presentation && git commit -m "feat(ui): clic droit (menu contextuel) — éditer infos + pochette d'album"
```

---

## Task 3 (Unité 3) — Contrôles média clavier (SMTC, desktop)

**Files:** `crates/presentation/Cargo.toml` ; `crates/presentation/src/media_controls.rs` (new) ; `crates/presentation/src/lib.rs` ; `crates/presentation/src/app.rs`.

- [ ] **Step 1 : dépendance gat­ée**

Dans `crates/presentation/Cargo.toml` :
```toml
[target.'cfg(not(target_os = "android"))'.dependencies]
souvlaki = "0.7"
```
(Si la compilation échoue sur la version, ajuster — voir docs.rs/souvlaki. Le HWND est passé en pointeur brut, indépendant de raw-window-handle.)

- [ ] **Step 2 : module `media_controls` (cfg desktop) + mapping pur testé**

`crates/presentation/src/media_controls.rs` :
```rust
/// Action de lecture déduite d'un événement média OS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaAction { Toggle, Play, Pause, Next, Previous, Stop }

#[cfg(not(target_os = "android"))]
pub fn map_media_event(ev: &souvlaki::MediaControlEvent) -> Option<MediaAction> {
    use souvlaki::MediaControlEvent as E;
    Some(match ev {
        E::Toggle => MediaAction::Toggle,
        E::Play => MediaAction::Play,
        E::Pause => MediaAction::Pause,
        E::Next => MediaAction::Next,
        E::Previous => MediaAction::Previous,
        E::Stop => MediaAction::Stop,
        _ => return None,
    })
}
```
Façade `MediaBridge` (cfg desktop) qui détient `MediaControls` + `Receiver<MediaControlEvent>` ; `new(hwnd_ptr)` crée les contrôles + attache le callback (envoie dans un `Sender`), `poll() -> Vec<MediaAction>` (draine le `rx` via `map_media_event`), `set_now_playing(title, artist, album, playing)` met à jour métadonnées + statut. Sur `cfg(target_os="android")`, fournir un `MediaBridge` no-op (mêmes méthodes, ne fait rien) pour que `app.rs` compile partout.
Déclarer `pub mod media_controls;` dans `lib.rs`.

Tests (toujours compilés) sur `MediaAction` : trivial (constructeurs). Le mapping `map_media_event` est testé en desktop.

- [ ] **Step 3 : intégration `app.rs`**

Champ `media: Option<media_controls::MediaBridge>` (init `None`) + mémo du dernier `(current_id, status)` publié. Dans `update()` :
- À la 1ʳᵉ frame (si `media` est `None`), récupérer le HWND depuis `frame` (`HasWindowHandle`), créer le `MediaBridge` (no-op si échec/Android).
- `for a in media.poll() { match a { Toggle/Play/Pause => toggle_play_pause, Next => skip_to_next, Previous => previous, Stop => stop } }` (appliqués comme les autres actions, après le rendu).
- Quand `(current_id, status)` change, appeler `media.set_now_playing(titre, artiste, album, status==Playing)`.

> Le HWND : `use eframe::egui::...; ` via `frame` qui implémente `HasWindowHandle` (raw-window-handle 0.6). Extraire `RawWindowHandle::Win32(h) => h.hwnd.get() as *mut c_void`. Encapsuler dans `media_controls` pour garder `app.rs` propre. Si l'API exacte diffère, ajuster au minimum (l'objectif : obtenir le pointeur HWND).

- [ ] **Step 4 : build (desktop) + tests + clippy**

`cargo build`, `cargo test --workspace`, `cargo clippy --all-targets -- -D warnings`. (Le build Android n'embarque pas souvlaki — vérifié en CI.)

- [ ] **Step 5 : commit**
```bash
git add crates/presentation && git commit -m "feat: contrôles média clavier + overlay Windows (SMTC via souvlaki, desktop)"
```

---

## Self-review
- Couverture spec : overrides (table+COALESCE+in-memory) ✓ ; pochette album override (provider+covers_dir+clear) ✓ ; use-cases update/cover ✓ ; menus contextuels + formulaire ✓ ; SMTC desktop-only + mapping testable ✓.
- Cohérence signatures : `LibraryUseCase::new` 4 args (maj main.rs **et** android lib.rs) ; `LocalArtworkProvider::new(covers_dir)` (2 appelants) ; trait `set_override` (3 impls + doublure test).
- Pas de `cargo run` en sous-agent.
