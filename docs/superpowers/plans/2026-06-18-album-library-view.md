# Vue bibliothèque par albums — Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development. Steps use checkbox (`- [ ]`).

**Goal:** afficher la bibliothèque en grille d'albums par défaut, avec vue détail au clic et bascule Albums/Titres.

**Architecture:** `domain` (entité `Album`), `application` (`group_albums` pur + `albums()` + `play_ids_at`), `presentation` (orchestrateur `library.rs` + `views/albums.rs` grille/détail, état dans `app.rs`).

**Tech Stack:** Rust 2021, egui/eframe 0.27.

**Convention :** préfixer `rtk` ; ne PAS lancer `cargo run` en sous-agent (GUI bloquante).

Base : `feat/modern-ui-turntable-import`. Spec : `docs/superpowers/specs/2026-06-18-album-library-view-design.md`.

---

## Task 1 (Unité 1) — Backend albums

**Files:** Create `crates/domain/src/entities/album.rs`, `crates/application/src/albums.rs` ;
Modify `crates/domain/src/entities/mod.rs`, `crates/application/src/lib.rs`,
`crates/application/src/usecases/library_usecase.rs`, `crates/application/src/usecases/player_usecase.rs`.

- [ ] **Step 1 : entité `Album`**

Créer `crates/domain/src/entities/album.rs` :

```rust
use super::track::Track;

/// Un album = un groupe de pistes partageant le même nom d'album.
#[derive(Debug, Clone)]
pub struct Album {
    pub title: String,
    pub artist: String,
    pub tracks: Vec<Track>,
}
```

Dans `crates/domain/src/entities/mod.rs`, ajouter :

```rust
pub mod album;
```

- [ ] **Step 2 : écrire les tests de `group_albums` (échec attendu)**

Créer `crates/application/src/albums.rs` avec, en bas, le module de tests :

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn track(title: &str, artist: &str, album: &str, n: Option<u32>) -> Track {
        let mut t = Track::new(title, artist, album, PathBuf::from(format!("/m/{title}.mp3")));
        t.track_number = n;
        t
    }

    #[test]
    fn groups_by_album_and_orders_tracks() {
        let albums = group_albums(vec![
            track("B", "Alice", "Album X", Some(2)),
            track("A", "Alice", "Album X", Some(1)),
        ]);
        assert_eq!(albums.len(), 1);
        assert_eq!(albums[0].title, "Album X");
        assert_eq!(albums[0].artist, "Alice");
        let titles: Vec<_> = albums[0].tracks.iter().map(|t| t.title.clone()).collect();
        assert_eq!(titles, vec!["A", "B"], "triées par n° de piste");
    }

    #[test]
    fn various_artists_label() {
        let albums = group_albums(vec![
            track("S1", "Alice", "Comp", Some(1)),
            track("S2", "Bob", "Comp", Some(2)),
        ]);
        assert_eq!(albums.len(), 1);
        assert_eq!(albums[0].artist, "Artistes variés");
    }

    #[test]
    fn albums_sorted_by_artist_then_title() {
        let albums = group_albums(vec![
            track("x", "Zed", "Zeta", Some(1)),
            track("y", "Amy", "Beta", Some(1)),
        ]);
        assert_eq!(albums[0].title, "Beta");
        assert_eq!(albums[1].title, "Zeta");
    }
}
```

- [ ] **Step 3 : exécuter (échec)**

Run: `cargo test -p application group_albums`
Expected: FAIL — module/fonction absents.

- [ ] **Step 4 : implémenter `group_albums` (au-dessus du module tests)**

```rust
use std::collections::BTreeMap;

use domain::entities::album::Album;
use domain::entities::track::Track;

/// Regroupe des pistes en albums (clé = nom d'album). Artiste = commun, sinon « Artistes variés ».
/// Pistes triées par n° puis titre ; albums triés par artiste puis titre.
pub fn group_albums(tracks: Vec<Track>) -> Vec<Album> {
    let mut by_title: BTreeMap<String, Vec<Track>> = BTreeMap::new();
    for t in tracks {
        by_title.entry(t.album.clone()).or_default().push(t);
    }
    let mut albums: Vec<Album> = by_title
        .into_iter()
        .map(|(title, mut tracks)| {
            tracks.sort_by(|a, b| {
                a.track_number
                    .unwrap_or(u32::MAX)
                    .cmp(&b.track_number.unwrap_or(u32::MAX))
                    .then_with(|| a.title.cmp(&b.title))
            });
            let artist = album_artist(&tracks);
            Album { title, artist, tracks }
        })
        .collect();
    albums.sort_by(|a, b| a.artist.cmp(&b.artist).then_with(|| a.title.cmp(&b.title)));
    albums
}

fn album_artist(tracks: &[Track]) -> String {
    let mut iter = tracks.iter().map(|t| t.artist.as_str());
    match iter.next() {
        None => "Artiste inconnu".to_string(),
        Some(first) => {
            if iter.all(|a| a == first) {
                first.to_string()
            } else {
                "Artistes variés".to_string()
            }
        }
    }
}
```

Dans `crates/application/src/lib.rs`, ajouter :

```rust
pub mod albums;
```

- [ ] **Step 5 : exécuter (doit passer)**

Run: `cargo test -p application group_albums` → 3 PASS.

- [ ] **Step 6 : `LibraryUseCase::albums()`**

Dans `crates/application/src/usecases/library_usecase.rs`, ajouter l'import et la méthode (dans `impl LibraryUseCase`) :

```rust
use domain::entities::album::Album;
use crate::albums::group_albums;
```

```rust
    /// Renvoie la bibliothèque regroupée en albums.
    pub fn albums(&self) -> Result<Vec<Album>, DomainError> {
        Ok(group_albums(self.get_all_tracks()?))
    }
```

- [ ] **Step 7 : `PlayerUseCase::play_ids_at`**

Dans `crates/application/src/usecases/player_usecase.rs`, ajouter (dans `impl PlayerUseCase`, près de `play_ids`) :

```rust
    /// Remplace la file par `ids` et lit la piste à `index` (clampé). Pour lire un album à
    /// partir d'une piste donnée.
    pub fn play_ids_at(&mut self, ids: Vec<TrackId>, index: usize) -> Result<(), DomainError> {
        self.queue.replace(ids);
        if !self.queue.is_empty() {
            let i = index.min(self.queue.len().saturating_sub(1));
            self.play_queue_at(i)?;
        }
        Ok(())
    }
```

- [ ] **Step 8 : build + clippy + tests + commit**

Run: `cargo test --workspace` (tout passe, +3), `cargo build`, `cargo clippy --all-targets -- -D warnings`.

```bash
git add crates/domain crates/application
git commit -m "feat(application): entité Album + group_albums (pur, testé) + albums() + play_ids_at"
```

---

## Task 2 (Unité 2) — Présentation : grille d'albums + détail + bascule

**Files:** Create `crates/presentation/src/views/albums.rs` ; Modify
`crates/presentation/src/action.rs`, `crates/presentation/src/views/mod.rs`,
`crates/presentation/src/views/library.rs`, `crates/presentation/src/app.rs`.

- [ ] **Step 1 : actions + `LibraryMode`**

Dans `crates/presentation/src/action.rs`, ajouter l'import `TrackId`, l'enum `LibraryMode` et les variantes :

```rust
use std::time::Duration;
use domain::entities::track::TrackId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryMode {
    Albums,
    Tracks,
}
```

Dans l'enum `Action`, ajouter :

```rust
    SetLibraryMode(LibraryMode),
    OpenAlbum(String),
    CloseAlbum,
    PlayTracks { ids: Vec<TrackId>, index: usize },
```

- [ ] **Step 2 : `views/albums.rs` (grille + détail)**

Créer `crates/presentation/src/views/albums.rs` :

```rust
use eframe::egui::{self, Color32, RichText, Sense};
use domain::entities::album::Album;
use domain::entities::track::TrackId;

use crate::action::Action;
use crate::artwork::ArtworkCache;
use crate::theme;

const CARD_W: f32 = 150.0;

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() > max {
        let cut: String = s.chars().take(max.saturating_sub(1)).collect();
        format!("{cut}…")
    } else {
        s.to_string()
    }
}

fn paint_cover(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    rect: egui::Rect,
    artwork: &mut ArtworkCache,
    album: &Album,
    placeholder_size: f32,
) {
    let rep = album.tracks.iter().find(|t| t.has_artwork).or_else(|| album.tracks.first());
    let tex = rep.and_then(|t| artwork.texture(ui.ctx(), t));
    match tex {
        Some(t) => {
            let mut mesh = egui::Mesh::with_texture(t.id());
            mesh.add_rect_with_uv(
                rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
            painter.add(mesh);
        }
        None => {
            painter.rect_filled(rect, 4.0, theme::BG_ELEV);
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "♪",
                egui::FontId::proportional(placeholder_size),
                theme::TEXT_DIM,
            );
        }
    }
}

/// Grille de cartes d'albums. Clic → `OpenAlbum`.
pub fn grid(ui: &mut egui::Ui, albums: &[&Album], artwork: &mut ArtworkCache, actions: &mut Vec<Action>) {
    egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            for album in albums {
                let card_h = CARD_W + 44.0;
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(CARD_W, card_h), Sense::click());
                if ui.is_rect_visible(rect) {
                    let painter = ui.painter_at(rect);
                    if resp.hovered() {
                        painter.rect_filled(rect, theme::ROUND, theme::BG_ROW_HOVER);
                    }
                    let cover = egui::Rect::from_min_size(
                        rect.min + egui::vec2(6.0, 6.0),
                        egui::vec2(CARD_W - 12.0, CARD_W - 12.0),
                    );
                    paint_cover(ui, &painter, cover, artwork, album, 40.0);
                    let tx = rect.left() + 6.0;
                    painter.text(
                        egui::pos2(tx, cover.bottom() + 10.0),
                        egui::Align2::LEFT_TOP,
                        truncate(&album.title, 18),
                        egui::FontId::proportional(13.0),
                        theme::TEXT,
                    );
                    painter.text(
                        egui::pos2(tx, cover.bottom() + 28.0),
                        egui::Align2::LEFT_TOP,
                        truncate(&album.artist, 22),
                        egui::FontId::proportional(11.0),
                        theme::TEXT_DIM,
                    );
                }
                if resp.clicked() {
                    actions.push(Action::OpenAlbum(album.title.clone()));
                }
            }
        });
    });
}

/// Vue détail d'un album : pochette + infos + pistes. Lecture → `PlayTracks`.
pub fn detail(
    ui: &mut egui::Ui,
    album: &Album,
    current_id: Option<&TrackId>,
    artwork: &mut ArtworkCache,
    actions: &mut Vec<Action>,
) {
    if ui.button("← Albums").clicked() {
        actions.push(Action::CloseAlbum);
    }
    ui.add_space(8.0);

    let ids: Vec<TrackId> = album.tracks.iter().map(|t| t.id.clone()).collect();

    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(120.0, 120.0), Sense::hover());
        let painter = ui.painter_at(rect);
        paint_cover(ui, &painter, rect, artwork, album, 48.0);
        ui.add_space(12.0);
        ui.vertical(|ui| {
            ui.label(RichText::new(&album.title).size(20.0).strong().color(theme::TEXT));
            ui.label(RichText::new(&album.artist).size(13.0).color(theme::TEXT_DIM));
            ui.label(RichText::new(format!("{} pistes", album.tracks.len())).size(11.0).color(theme::TEXT_DIM));
            ui.add_space(6.0);
            if ui.button("▶  Lire l'album").clicked() {
                actions.push(Action::PlayTracks { ids: ids.clone(), index: 0 });
            }
        });
    });

    ui.separator();

    egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
        for (i, t) in album.tracks.iter().enumerate() {
            let is_current = current_id == Some(&t.id);
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), Sense::click());
            if ui.is_rect_visible(rect) {
                let painter = ui.painter_at(rect);
                if is_current {
                    painter.rect_filled(rect, 0.0, theme::BG_ROW_ACTIVE);
                } else if resp.hovered() {
                    painter.rect_filled(rect, 0.0, theme::BG_ROW_HOVER);
                }
                let color = if is_current { theme::ACCENT } else { theme::TEXT };
                let num = t.track_number.map(|n| n.to_string()).unwrap_or_else(|| (i + 1).to_string());
                painter.text(egui::pos2(rect.left() + 6.0, rect.center().y), egui::Align2::LEFT_CENTER,
                    num, egui::FontId::proportional(12.0), theme::TEXT_DIM);
                painter.text(egui::pos2(rect.left() + 36.0, rect.center().y), egui::Align2::LEFT_CENTER,
                    &t.title, egui::FontId::proportional(13.0), color);
                painter.text(egui::pos2(rect.right() - 6.0, rect.center().y), egui::Align2::RIGHT_CENTER,
                    t.duration_str(), egui::FontId::proportional(12.0), theme::TEXT_DIM);
            }
            if resp.double_clicked() {
                actions.push(Action::PlayTracks { ids: ids.clone(), index: i });
            }
        }
    });
}
```

Dans `crates/presentation/src/views/mod.rs`, ajouter :

```rust
pub mod albums;
```

- [ ] **Step 3 : réécrire `views/library.rs` en orchestrateur**

Remplacer **tout** le contenu de `crates/presentation/src/views/library.rs` par :

```rust
use eframe::egui::{self, Color32, RichText, Sense};
use domain::entities::album::Album;
use domain::entities::track::{Track, TrackId};

use crate::action::{Action, LibraryMode};
use crate::artwork::ArtworkCache;
use crate::theme;
use crate::views::albums;

/// En-tête (bascule + recherche) puis routage Albums/Titres. Renvoie `true` si la recherche a
/// changé (l'appelant ne rafraîchit qu'en mode Titres).
#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut egui::Ui,
    mode: LibraryMode,
    selected_album: Option<&str>,
    tracks: &[Track],
    all_albums: &[Album],
    current_id: Option<&TrackId>,
    search: &mut String,
    artwork: &mut ArtworkCache,
    actions: &mut Vec<Action>,
) -> bool {
    let mut search_changed = false;
    ui.horizontal(|ui| {
        if ui.selectable_label(mode == LibraryMode::Albums, "Albums").clicked() {
            actions.push(Action::SetLibraryMode(LibraryMode::Albums));
        }
        if ui.selectable_label(mode == LibraryMode::Tracks, "Titres").clicked() {
            actions.push(Action::SetLibraryMode(LibraryMode::Tracks));
        }
        search_changed = ui
            .add(egui::TextEdit::singleline(search).hint_text("Rechercher…").desired_width(f32::INFINITY))
            .changed();
    });
    ui.add_space(6.0);

    match mode {
        LibraryMode::Tracks => track_list(ui, tracks, current_id, artwork, actions),
        LibraryMode::Albums => match selected_album.and_then(|t| all_albums.iter().find(|a| a.title == t)) {
            Some(album) => albums::detail(ui, album, current_id, artwork, actions),
            None => {
                let q = search.to_lowercase();
                let filtered: Vec<&Album> = all_albums
                    .iter()
                    .filter(|a| q.is_empty() || a.title.to_lowercase().contains(&q) || a.artist.to_lowercase().contains(&q))
                    .collect();
                albums::grid(ui, &filtered, artwork, actions);
            }
        },
    }

    search_changed
}

/// Liste à plat des pistes (mode Titres). Double-clic → `PlayIndex` (file = liste visible).
fn track_list(
    ui: &mut egui::Ui,
    tracks: &[Track],
    current_id: Option<&TrackId>,
    artwork: &mut ArtworkCache,
    actions: &mut Vec<Action>,
) {
    egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
        for (idx, track) in tracks.iter().enumerate() {
            let is_current = current_id == Some(&track.id);
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 52.0), Sense::click());
            if !ui.is_rect_visible(rect) {
                if resp.double_clicked() {
                    actions.push(Action::PlayIndex(idx));
                }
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

            let thumb = egui::Rect::from_min_size(rect.left_top() + egui::vec2(6.0, 6.0), egui::vec2(40.0, 40.0));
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
            painter.text(egui::pos2(x, rect.center().y - 8.0), egui::Align2::LEFT_CENTER,
                &track.title, egui::FontId::proportional(14.0), text_color);
            painter.text(egui::pos2(x, rect.center().y + 10.0), egui::Align2::LEFT_CENTER,
                format!("{} — {}", track.artist, track.album), egui::FontId::proportional(12.0), theme::TEXT_DIM);
            painter.text(egui::pos2(rect.right() - 10.0, rect.center().y), egui::Align2::RIGHT_CENTER,
                track.duration_str(), egui::FontId::proportional(12.0), theme::TEXT_DIM);

            if resp.double_clicked() {
                actions.push(Action::PlayIndex(idx));
            }
            ui.add_space(4.0);
        }
    });
}
```

- [ ] **Step 4 : `app.rs` — état + handlers + recalcul albums**

Dans `crates/presentation/src/app.rs` :

1. Imports : ajouter `LibraryMode` et `Album` et la vue albums n'est pas nécessaire (orchestrée par `library`).

```rust
use crate::action::{Action, LibraryMode, View};
use domain::entities::album::Album;
```

2. Champs de la struct (ajouter) :

```rust
    library_mode: LibraryMode,
    selected_album: Option<String>,
    albums: Vec<Album>,
```

3. Dans `new`, initialiser (avant `app.refresh_tracks()`), au sein du littéral `Self { … }` :

```rust
            library_mode: LibraryMode::Albums,
            selected_album: None,
            albums: Vec::new(),
```

4. Dans `refresh_tracks`, après avoir mis à jour la file, recalculer les albums (ajouter à la fin) :

```rust
        self.albums = self.library.albums().unwrap_or_default();
```

5. Dans `apply`, ajouter les bras (avant l'accolade fermante du `match action`) :

```rust
            Action::SetLibraryMode(m) => {
                self.library_mode = m;
                self.selected_album = None;
            }
            Action::OpenAlbum(title) => self.selected_album = Some(title),
            Action::CloseAlbum => self.selected_album = None,
            Action::PlayTracks { ids, index } => {
                let _ = self.player.write().unwrap().play_ids_at(ids, index);
            }
```

6. Remplacer le bras `View::Library` du `CentralPanel` par :

```rust
                View::Library => {
                    let changed = library::show(
                        ui,
                        self.library_mode,
                        self.selected_album.as_deref(),
                        &self.tracks,
                        &self.albums,
                        current_id.as_ref(),
                        &mut self.search_query,
                        &mut self.artwork,
                        &mut actions,
                    );
                    if changed && self.library_mode == LibraryMode::Tracks {
                        self.refresh_tracks();
                    }
                }
```

- [ ] **Step 5 : build + tests + clippy**

Run: `cargo build`
Run: `cargo test --workspace` → tout passe.
Run: `cargo clippy --all-targets -- -D warnings` → aucun warning.

- [ ] **Step 6 : NE PAS lancer `cargo run`.** Vérif visuelle = humain.

- [ ] **Step 7 : commit**

```bash
git add crates/presentation
git commit -m "feat(ui): bibliothèque par albums (grille + détail) avec bascule Albums/Titres"
```

---

## Self-review (après écriture)
- Couverture spec : `Album` + `group_albums` + `albums()` + `play_ids_at` (backend) ✓ ; `LibraryMode` + actions + grille + détail + orchestrateur + état app (présentation) ✓ ; recherche filtre albums en mode Albums ✓ ; lecture album = file album via `PlayTracks`/`play_ids_at` ✓.
- Pas de `cargo run` en sous-agent. Types cohérents (`LibraryMode`, `Action::PlayTracks{ids,index}`, signature `library::show`).
