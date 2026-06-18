# Import dossier-album, animation fluide & scans en tâche de fond — Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax.

**Goal:** (A) importer un dossier comme un album, (B) rendre l'animation de la platine fluide et lisible, (C) exécuter scans/imports en tâche de fond pour ne plus geler l'UI.

**Architecture:** clean/hexagonale conservée. A = `application`+`infrastructure` (nouveau port `find_cover_in`, use-case `import_folder_as_album`, helper `copy_track_into`). B+C = `presentation` (angle accumulé par frame + repères visuels ; tâches de fond via `std::thread` + `mpsc`).

**Tech Stack:** Rust 2021, egui/eframe 0.27, std::thread/mpsc.

**Convention commandes :** préfixer par `rtk` dans cet environnement (les blocs montrent `cargo` pour la lisibilité). Ne PAS lancer `cargo run` dans un sous-agent (GUI bloquante).

Base : branche `feat/modern-ui-turntable-import` (le lot précédent y est déjà). Spec :
`docs/superpowers/specs/2026-06-18-folder-album-import-and-turntable-animation-design.md`.

---

## Task 1 (Unité 1) — Backend : import dossier-album

**Files:**
- Modify: `crates/application/src/ports/file_import_port.rs`
- Modify: `crates/infrastructure/src/local/fs_importer.rs`
- Modify: `crates/application/src/usecases/library_usecase.rs` (+ tests)

- [ ] **Step 1 : étendre le port `FileImportPort`**

Dans `crates/application/src/ports/file_import_port.rs`, ajouter `PathBuf` à l'import et la méthode au trait :

```rust
use domain::errors::DomainError;
use std::path::{Path, PathBuf};

/// Opérations de système de fichiers nécessaires à l'import (isolées derrière un port).
pub trait FileImportPort: Send + Sync {
    fn ensure_dir(&self, dir: &Path) -> Result<(), DomainError>;
    fn copy_file(&self, from: &Path, to: &Path) -> Result<(), DomainError>;
    fn path_exists(&self, path: &Path) -> bool;
    fn read_to_string(&self, path: &Path) -> Result<String, DomainError>;
    /// Cherche une pochette « voisine » dans `dir` (cover/folder/front .jpg/.png).
    fn find_cover_in(&self, dir: &Path) -> Option<PathBuf>;
}
```

- [ ] **Step 2 : implémenter dans `FsImporter`**

Dans `crates/infrastructure/src/local/fs_importer.rs`, ajouter `PathBuf` à l'import et la méthode (réutilise `find_cover_file` déjà écrit) :

```rust
use std::path::{Path, PathBuf};
```

Dans `impl FileImportPort for FsImporter`, ajouter :

```rust
    fn find_cover_in(&self, dir: &Path) -> Option<PathBuf> {
        crate::local::artwork_provider::find_cover_file(dir)
    }
```

- [ ] **Step 3 : écrire le test (échec attendu)**

Dans `crates/application/src/usecases/library_usecase.rs`, module `tests` :

1. Ajouter le champ `cover` à `FakeImporter` et la méthode `find_cover_in` aux deux doublures.
   Remplacer la déclaration de `FakeImporter` par :

```rust
    #[derive(Default)]
    struct FakeImporter {
        copies: Mutex<Vec<(PathBuf, PathBuf)>>,
        files: Mutex<HashMap<PathBuf, String>>, // pour read_to_string
        cover: Option<PathBuf>,                 // renvoyé par find_cover_in
    }
```

   Dans `impl FileImportPort for FakeImporter`, ajouter :

```rust
        fn find_cover_in(&self, _dir: &Path) -> Option<PathBuf> {
            self.cover.clone()
        }
```

   Dans `impl FileImportPort for AlwaysExists` (test playlist), ajouter :

```rust
            fn find_cover_in(&self, dir: &Path) -> Option<PathBuf> {
                self.0.find_cover_in(dir)
            }
```

2. Ajouter le test :

```rust
    #[test]
    fn import_folder_as_album_forces_album_keeps_artist_and_copies_cover() {
        struct TwoTrackScanner;
        impl LibraryScannerPort for TwoTrackScanner {
            fn scan_directory(&self, p: &Path) -> Result<Vec<Track>, DomainError> {
                self.scan_paths(&[p.to_path_buf()])
            }
            fn scan_paths(&self, _paths: &[PathBuf]) -> Result<Vec<Track>, DomainError> {
                let mut a = Track::new("Song A", "Alice", "OldAlbum", PathBuf::from("/src/Best Of/a.mp3"));
                a.id = TrackId::from_path(&a.path);
                let mut b = Track::new("Song B", "Bob", "OldAlbum", PathBuf::from("/src/Best Of/b.mp3"));
                b.id = TrackId::from_path(&b.path);
                Ok(vec![a, b])
            }
            fn supported_extensions(&self) -> &[&str] {
                &["mp3"]
            }
        }

        let importer = Arc::new(FakeImporter {
            cover: Some(PathBuf::from("/src/Best Of/cover.jpg")),
            ..Default::default()
        });
        let uc = LibraryUseCase::new(Arc::new(TwoTrackScanner), repo(), importer.clone());

        let n = uc
            .import_folder_as_album(Path::new("/src/Best Of"), Path::new("/lib"))
            .unwrap();
        assert_eq!(n, 2);

        let all = uc.get_all_tracks().unwrap();
        assert!(all.iter().all(|t| t.album == "Best Of"), "album forcé au nom du dossier");
        let mut artists: Vec<String> = all.iter().map(|t| t.artist.clone()).collect();
        artists.sort();
        assert_eq!(artists, vec!["Alice".to_string(), "Bob".to_string()], "artiste par fichier conservé");

        let copies = importer.copies.lock().unwrap();
        let cover_src = PathBuf::from("/src/Best Of/cover.jpg");
        assert!(copies.iter().any(|(from, _)| from == &cover_src), "pochette copiée");
        let audio: Vec<_> = copies.iter().filter(|(from, _)| from != &cover_src).collect();
        assert_eq!(audio.len(), 2, "deux fichiers audio copiés");
        assert!(
            audio.iter().all(|(_, to)| to.to_string_lossy().contains("Best Of")),
            "copiés sous l'album 'Best Of'"
        );
    }
```

- [ ] **Step 4 : exécuter (échec)**

Run: `cargo test -p application import_folder_as_album`
Expected: FAIL — `find_cover_in` / `import_folder_as_album` absents.

- [ ] **Step 5 : implémenter le use-case**

Dans `crates/application/src/usecases/library_usecase.rs`, ajouter `TrackSource` à l'import du domaine :

```rust
use domain::entities::track::{Track, TrackId, TrackSource};
```

Ajouter le helper privé et refactorer `import_into_library`, puis ajouter `import_folder_as_album` (dans le bloc `impl LibraryUseCase`) :

```rust
    /// Copie un fichier de piste dans la racine gérée et renvoie son chemin cible.
    fn copy_track_into(&self, track: &Track, root: &Path) -> Result<PathBuf, DomainError> {
        let desired = root.join(library_organizer::target_relative_path(track));
        if let Some(parent) = desired.parent() {
            self.importer.ensure_dir(parent)?;
        }
        let target = library_organizer::unique_path(desired, |p| self.importer.path_exists(p));
        self.importer.copy_file(&track.path, &target)?;
        Ok(target)
    }
```

Remplacer le corps de `import_into_library` par :

```rust
    pub fn import_into_library(&self, paths: &[PathBuf], root: &Path) -> Result<usize, DomainError> {
        let sources = self.scanner.scan_paths(paths)?;
        let mut copied = Vec::new();
        for track in &sources {
            copied.push(self.copy_track_into(track, root)?);
        }
        self.add_paths(&copied)
    }
```

Ajouter la nouvelle méthode :

```rust
    /// Importe un dossier comme un album : force `album` = nom du dossier (artiste conservé par
    /// fichier), copie les fichiers dans la racine gérée et copie la pochette du dossier.
    /// N'indexe PAS par re-scan (un re-scan relirait le tag d'album d'origine).
    pub fn import_folder_as_album(&self, folder: &Path, root: &Path) -> Result<usize, DomainError> {
        let album = folder
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Album")
            .to_string();
        let sources = self.scanner.scan_paths(&[folder.to_path_buf()])?;
        let cover_src = self.importer.find_cover_in(folder);

        let mut finals: Vec<Track> = Vec::new();
        let mut album_dirs: Vec<PathBuf> = Vec::new();
        for src in &sources {
            let mut track = src.clone();
            track.album = album.clone();
            let target = self.copy_track_into(&track, root)?;
            if let Some(dir) = target.parent() {
                if !album_dirs.iter().any(|d| d == dir) {
                    album_dirs.push(dir.to_path_buf());
                }
            }
            track.path = target.clone();
            track.id = TrackId::from_path(&target);
            track.source = TrackSource::Local(target);
            track.has_artwork = track.has_artwork || cover_src.is_some();
            finals.push(track);
        }

        if let Some(src) = &cover_src {
            let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("jpg");
            for dir in &album_dirs {
                let dest = dir.join(format!("cover.{ext}"));
                if !self.importer.path_exists(&dest) {
                    self.importer.copy_file(src, &dest)?;
                }
            }
        }

        let count = finals.len();
        self.repository.write().unwrap().save_many(finals)?;
        Ok(count)
    }
```

- [ ] **Step 6 : exécuter (doit passer)**

Run: `cargo test -p application`
Expected: PASS (anciens + `import_folder_as_album_forces_album_keeps_artist_and_copies_cover`).

- [ ] **Step 7 : build + clippy + commit**

Run: `cargo build` puis `cargo clippy --all-targets -- -D warnings` (rien).

```bash
git add crates/application/src/ports/file_import_port.rs crates/infrastructure/src/local/fs_importer.rs crates/application/src/usecases/library_usecase.rs
git commit -m "feat(application): import d'un dossier comme album (find_cover_in, copy_track_into, import_folder_as_album)"
```

---

## Task 2 (Unité 2) — Présentation : animation fluide + scans async + UI album

**Files:**
- Modify: `crates/presentation/src/widgets/turntable.rs` (+ tests)
- Modify: `crates/presentation/src/views/now_playing.rs`
- Modify: `crates/presentation/src/action.rs`
- Modify: `crates/presentation/src/widgets/sidebar.rs`
- Modify: `crates/presentation/src/app.rs`

### B — Animation

- [ ] **Step 1 : remplacer `rotation_angle` par `advance_angle` (TDD)**

Dans `crates/presentation/src/widgets/turntable.rs`, remplacer la fonction `rotation_angle` ET son module `tests` par :

```rust
/// Fait avancer l'angle (radians) de `dt` secondes à `rpm` tours/min, avec wrap modulo 2π.
/// Appelée par frame uniquement en lecture => rotation fluide ; gel naturel en pause (pas d'appel).
pub fn advance_angle(angle: f32, dt: f32, rpm: f32) -> f32 {
    let delta = dt * (rpm / 60.0) * std::f32::consts::TAU;
    (angle + delta).rem_euclid(std::f32::consts::TAU)
}
```

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advance_angle_zero_dt_unchanged() {
        assert_eq!(advance_angle(1.2, 0.0, 33.3), 1.2);
    }

    #[test]
    fn advance_angle_accumulates_half_turn() {
        // 60 rpm = 1 tour/s ; 0,5 s => π
        let a = advance_angle(0.0, 0.5, 60.0);
        assert!((a - std::f32::consts::PI).abs() < 1e-3, "got {a}");
    }

    #[test]
    fn advance_angle_wraps_full_turn() {
        let a = advance_angle(0.0, 1.0, 60.0); // un tour complet => ~0
        assert!(a < 1e-3, "got {a}");
    }
}
```

Run: `cargo test -p presentation advance_angle` → 3 PASS.

- [ ] **Step 2 : repères visuels dans `draw`**

Remplacer la fonction `draw` de `turntable.rs` par (la signature et `draw_rotated_disc` restent inchangées) :

```rust
/// Dessine la platine (vinyle + pochette ronde tournante) dans `rect`.
pub fn draw(ui: &egui::Ui, rect: Rect, cover: Option<&TextureHandle>, angle: f32, playing: bool) {
    let painter = ui.painter_at(rect);
    let center = rect.center();
    let radius = rect.width().min(rect.height()) * 0.5;
    let label_r = radius * 0.42;
    let dir = egui::vec2(angle.cos(), angle.sin());

    // Corps du vinyle
    painter.circle_filled(center, radius, Color32::from_rgb(15, 15, 15));
    // Sillons concentriques
    for i in 1..=7 {
        let r = radius * (0.45 + 0.07 * i as f32);
        if r < radius {
            painter.circle_stroke(center, r, Stroke::new(1.0, Color32::from_rgb(30, 30, 30)));
        }
    }
    // Reflet radial tournant sur le vinyle (rend la rotation visible même sans pochette)
    painter.line_segment(
        [center + label_r * dir, center + radius * 0.97 * dir],
        Stroke::new(2.0, Color32::from_white_alpha(26)),
    );

    // Pochette ronde au centre (label), tournante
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
    // Anneau net autour du label (ancre le centre qui tourne avec le disque)
    painter.circle_stroke(center, label_r, Stroke::new(1.5, Color32::from_rgb(55, 55, 55)));
    // Trou central
    painter.circle_filled(center, radius * 0.03, Color32::from_rgb(5, 5, 5));
    // Glint tournant au bord (repère net de rotation)
    let glint = center + radius * 0.82 * dir;
    let glint_color = if playing { theme::ACCENT } else { theme::TEXT_DIM };
    painter.circle_filled(glint, radius * 0.02, glint_color);
}
```

- [ ] **Step 3 : `now_playing` reçoit l'angle**

Dans `crates/presentation/src/views/now_playing.rs` :

1. Ajouter le champ à la struct `NowPlaying` (après `duration`) :

```rust
    pub angle: f32,
```

2. Dans `show`, remplacer la ligne qui calcule l'angle (actuellement `let angle = turntable::rotation_angle(np.position, 33.3);`) par :

```rust
        let angle = np.angle;
```

(Le reste — `turntable::draw(ui, rect, np.cover.as_ref(), angle, playing);` et le `request_repaint()` en lecture — est inchangé.)

### A (UI) + C (tâches de fond) — dans `app.rs`

- [ ] **Step 4 : nouvelle action**

Dans `crates/presentation/src/action.rs`, ajouter la variante à l'enum `Action` :

```rust
    PickFolderAsAlbum,
```

- [ ] **Step 5 : sidebar — bouton album + boutons neutralisés pendant une tâche**

Dans `crates/presentation/src/widgets/sidebar.rs`, changer la signature de `show` pour recevoir `busy`, neutraliser les boutons d'import et ajouter le bouton album. Remplacer la fonction `show` par :

```rust
/// Dessine la sidebar de navigation + actions d'import. Pousse des `Action`.
pub fn show(ui: &mut egui::Ui, current: View, scan_status: &str, busy: bool, actions: &mut Vec<Action>) {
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

    if ui.add_enabled(!busy, egui::Button::new("📂  Choisir un dossier…")).clicked() {
        actions.push(Action::PickFolderAndScan);
    }
    if ui.add_enabled(!busy, egui::Button::new("➕  Ajouter des fichiers…")).clicked() {
        actions.push(Action::PickFilesAndAdd);
    }
    if ui.add_enabled(!busy, egui::Button::new("📥  Importer (copie)…")).clicked() {
        actions.push(Action::PickFolderAndImportCopy);
    }
    if ui.add_enabled(!busy, egui::Button::new("📀  Importer un dossier comme album…")).clicked() {
        actions.push(Action::PickFolderAsAlbum);
    }
    if ui.add_enabled(!busy, egui::Button::new("🎶  Importer une playlist…")).clicked() {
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
```

(`nav_item` reste inchangé.)

- [ ] **Step 6 : `app.rs` — état, tâches de fond, accumulation d'angle, poll, câblage**

Dans `crates/presentation/src/app.rs` :

1. Imports en tête (ajouter) :

```rust
use std::sync::mpsc::{self, Receiver};
use std::thread;
```

et ajouter `turntable` à l'import des widgets :

```rust
use crate::widgets::{player_bar, sidebar, turntable};
```

2. Message de tâche de fond (au niveau module, près de `LocalFileScannerExts`) :

```rust
/// Résultat d'une tâche de bibliothèque exécutée en thread de fond.
struct TaskMsg {
    status: String,
    /// Ids à lire (import playlist) ; `None` pour les scans/imports simples.
    play: Option<Vec<TrackId>>,
}
```

3. Champs de `MusicPlayerApp` (ajouter à la struct) :

```rust
    turntable_angle: f32,
    task_rx: Option<Receiver<TaskMsg>>,
    busy: bool,
```

4. Dans `new`, initialiser ces champs et lancer le scan de démarrage **en tâche de fond**.
   Remplacer le bloc de fin de `new` :

```rust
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
            turntable_angle: 0.0,
            task_rx: None,
            busy: false,
        };
        app.refresh_tracks();
        if app.tracks.is_empty() && default_music_dir.exists() {
            let dir = default_music_dir.clone();
            app.spawn_job("Analyse du dossier par défaut…", move |lib| {
                let status = match lib.scan_and_index(&dir) {
                    Ok(n) => format!("{n} pistes"),
                    Err(e) => format!("Erreur : {e}"),
                };
                TaskMsg { status, play: None }
            });
        }
        app
```

(Adapter la liste des champs au constructeur réel ; ne PAS oublier les champs existants `player`, `library`, `artwork`, etc.)

5. Supprimer la méthode `do_scan` (remplacée par des tâches de fond) et ajouter `spawn_job`.
   Ajouter dans `impl MusicPlayerApp` :

```rust
    /// Lance une opération de bibliothèque en thread de fond. Ignorée si une tâche tourne déjà.
    fn spawn_job(
        &mut self,
        label: &str,
        f: impl FnOnce(Arc<LibraryUseCase>) -> TaskMsg + Send + 'static,
    ) {
        if self.busy {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let lib = self.library.clone();
        self.task_rx = Some(rx);
        self.busy = true;
        self.scan_status = label.to_string();
        thread::spawn(move || {
            let _ = tx.send(f(lib));
        });
    }
```

6. Remplacer entièrement le corps de `apply` (les handlers d'action) par :

```rust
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
                    self.spawn_job("Analyse en cours…", move |lib| {
                        let status = match lib.scan_and_index(&dir) {
                            Ok(n) => format!("{n} pistes"),
                            Err(e) => format!("Erreur : {e}"),
                        };
                        TaskMsg { status, play: None }
                    });
                }
            }
            Action::PickFilesAndAdd => {
                if let Some(files) = rfd::FileDialog::new()
                    .add_filter("Audio", LocalFileScannerExts::ALL)
                    .pick_files()
                {
                    self.spawn_job("Import en cours…", move |lib| {
                        let status = match lib.add_paths(&files) {
                            Ok(n) => format!("+{n} pistes ajoutées"),
                            Err(e) => format!("Erreur : {e}"),
                        };
                        TaskMsg { status, play: None }
                    });
                }
            }
            Action::PickFolderAndImportCopy => {
                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    let root = self.library_root.clone();
                    self.spawn_job("Import en cours…", move |lib| {
                        let status = match lib.import_into_library(&[dir], &root) {
                            Ok(n) => format!("{n} pistes importées"),
                            Err(e) => format!("Erreur : {e}"),
                        };
                        TaskMsg { status, play: None }
                    });
                }
            }
            Action::PickFolderAsAlbum => {
                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    let root = self.library_root.clone();
                    self.spawn_job("Import de l'album…", move |lib| {
                        let status = match lib.import_folder_as_album(&dir, &root) {
                            Ok(n) => format!("Album importé ({n} pistes)"),
                            Err(e) => format!("Erreur : {e}"),
                        };
                        TaskMsg { status, play: None }
                    });
                }
            }
            Action::PickPlaylist => {
                if let Some(file) = rfd::FileDialog::new()
                    .add_filter("Playlist", &["m3u", "m3u8", "pls"])
                    .pick_file()
                {
                    self.spawn_job("Import de la playlist…", move |lib| match lib.import_playlist(&file) {
                        Ok((ids, not_found)) => {
                            let status = if not_found > 0 {
                                format!("{} pistes (playlist), {} introuvables", ids.len(), not_found)
                            } else {
                                format!("{} pistes (playlist)", ids.len())
                            };
                            TaskMsg { status, play: Some(ids) }
                        }
                        Err(e) => TaskMsg { status: format!("Erreur : {e}"), play: None },
                    });
                }
            }
        }
    }
```

7. Dans `update`, AVANT le rendu des panneaux : (a) récupérer le résultat d'une tâche, (b) accumuler l'angle. Insérer juste après le calcul du snapshot `(status, current_id, …)` :

```rust
        // (a) Tâche de fond terminée ?
        let recv = self.task_rx.as_ref().map(|rx| rx.try_recv());
        if let Some(result) = recv {
            match result {
                Ok(msg) => {
                    self.task_rx = None;
                    self.busy = false;
                    self.scan_status = msg.status;
                    self.refresh_tracks();
                    if let Some(ids) = msg.play {
                        let _ = self.player.write().unwrap().play_ids(ids);
                        self.view = View::NowPlaying;
                    }
                }
                Err(mpsc::TryRecvError::Empty) => ctx.request_repaint(),
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.task_rx = None;
                    self.busy = false;
                }
            }
        }

        // (b) Rotation fluide de la platine (par frame, gel en pause)
        if status == PlaybackStatus::Playing {
            let dt = ctx.input(|i| i.stable_dt);
            self.turntable_angle = turntable::advance_angle(self.turntable_angle, dt, 33.3);
        }
```

8. Sidebar : passer `self.busy`. Remplacer l'appel `sidebar::show(ui, self.view, &self.scan_status, &mut actions);` par :

```rust
                sidebar::show(ui, self.view, &self.scan_status, self.busy, &mut actions);
```

9. `NowPlaying` : passer l'angle. Dans la construction de `now_playing::NowPlaying { … }`, ajouter le champ :

```rust
                        angle: self.turntable_angle,
```

- [ ] **Step 7 : compiler + tests + clippy**

Run: `cargo build`
Run: `cargo test --workspace` → tout passe (attendu **21** : domain 2, infrastructure 4, application 11, presentation 4 — `advance_angle` ×3 + `cursor_for_current` ×1 ; les 2 anciens `rotation_angle` sont supprimés).
Run: `cargo clippy --all-targets -- -D warnings` → aucun warning.

> Si le borrow-checker se plaint du poll (étape 7a), c'est que `try_recv` est appelé dans le
> bon ordre : on lit d'abord `self.task_rx.as_ref().map(|rx| rx.try_recv())` (la fonction
> rend un `Result` possédé, le `&self` est relâché), PUIS on mute `self`. Ne pas inverser.

- [ ] **Step 8 : NE PAS lancer `cargo run`** (GUI bloquante). Vérification visuelle = humain.

- [ ] **Step 9 : commit**

```bash
git add crates/presentation
git commit -m "feat(ui): platine fluide (angle par frame) + scans/imports en tâche de fond + import dossier-album"
```

---

## Self-review (à faire après écriture)
- Couverture spec A/B/C : port `find_cover_in` + `import_folder_as_album` (A) ✓ ; `advance_angle` + repères + angle par frame (B) ✓ ; `spawn_job`/`TaskMsg`/poll + boutons neutralisés + scan démarrage en fond (C) ✓.
- Pas de `cargo run` en sous-agent. Pas de placeholder. Types cohérents (`TaskMsg`, signatures `sidebar::show`/`NowPlaying`).
