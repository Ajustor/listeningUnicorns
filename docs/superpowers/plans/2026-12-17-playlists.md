# Playlists — plan d'implémentation

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** créer, remplir, réordonner, lire, renommer et supprimer des playlists gardées dans l'app, mélangeant toutes les sources de la bibliothèque.

**Architecture:** la collection `Playlists` (domaine, opérations pures et testées) ; `PlaylistStore` l'écrit dans `playlists.json` ; l'app la charge au lancement, l'écrit à chaque changement via un fil d'écriture, et ajoute deux vues (`Playlists`, `Playlist(id)`), un menu de titre, une sheet de nom et un dialogue de suppression.

**Tech Stack:** Rust (domain / infrastructure / app), serde_json, Rune UI.

**Spec:** `docs/superpowers/specs/2026-12-17-playlists-design.md`

## Global Constraints

- Fichier `playlists.json` dans le dossier de configuration, `.part` puis renommage ; absent ou illisible → aucune playlist ; sans dossier de configuration, en mémoire.
- Un nom vide après `trim` est refusé ; doublons de noms et de titres permis.
- Un titre introuvable reste dans la playlist, grisé avec « Introuvable », ignoré par Lire / Aléatoire / Ajouter à la file, jamais effacé automatiquement.
- Onglet « Playlists » placé avant « Réglages ».
- Appui long / clic droit sur un titre de la bibliothèque ouvre le menu (« Ajouter à la file », « Ajouter à une playlist… ») au lieu de mettre en file directement.
- Écriture hors du fil de l'interface ; aucun toast sur un échec d'écriture sauf « Impossible d'enregistrer les playlists » une fois.
- Ne jamais lancer rustfmt sur `crates/app/src/state.rs`, `update.rs`, `ui/update.rs`, `player_usecase.rs`, `lib.rs` ; jamais `cargo fmt`. Autres fichiers : `rustfmt --edition 2024 <fichier>`.
- Tests : `T=/tmp/claude-1000/s/901919524709/scratchpad/testhome; HOME=$T XDG_CONFIG_HOME=$T/.config XDG_DATA_HOME=$T/.local/share XDG_CACHE_HOME=$T/.cache CARGO_HOME=/home/alexandre/.cargo RUSTUP_HOME=/home/alexandre/.rustup rtk proxy cargo test -q --workspace` ; clippy : `CARGO_HOME=/home/alexandre/.cargo rtk proxy cargo clippy -q --workspace --all-targets -- -D warnings`.

## Review Focus

1. Monter / Descendre / Retirer sur un titre en double : agit sur la bonne occurrence (par position, jamais par identifiant) (test Task 1).
2. Playlist dont tous les titres sont introuvables : Lire ne fait rien d'étrange (toast « Aucun titre disponible »), la file n'est pas vidée (test Task 2).
3. Playlist supprimée pendant qu'on est sur sa page (ou page ouverte depuis l'historique) : retour aux Playlists, pas de panique (test Task 2).
4. La bibliothèque se reconstruit (scan, synchro de source) : les indices changent, la page de playlist et les actions retrouvent les bons titres (résolution par `TrackId` à chaque usage, jamais d'indice gardé) (test Task 2).
5. Hors connexion : titres distants grisés comme ailleurs ; Lire passe par `play_list`, qui gère déjà ce cas (revue).

---

### Task 1: Playlists (domaine) et `PlaylistStore` (infrastructure)

**Files:**
- Create: `crates/domain/src/entities/playlist.rs` (+ `mod.rs`)
- Create: `crates/infrastructure/src/persistence/playlist_store.rs` (+ `mod.rs`)

**Interfaces — Produces:**
- `PlaylistId(pub Uuid)` (`new()`), `Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize`.
- `PlaylistEntry { track: TrackId, title: String, artist: String }`.
- `Playlist { id: PlaylistId, name: String, entries: Vec<PlaylistEntry> }`.
- `Playlists` (`Default`, serde transparent sur `Vec<Playlist>`) :
  `all(&self) -> &[Playlist]`, `get(&self, &PlaylistId) -> Option<&Playlist>`,
  `create(&mut self, name: &str) -> Option<PlaylistId>` (nom `trim` vide → `None`, sinon ajoutée en fin),
  `rename(&mut self, &PlaylistId, name: &str) -> bool`, `delete(&mut self, &PlaylistId) -> bool`,
  `add(&mut self, &PlaylistId, Vec<PlaylistEntry>) -> bool`, `remove_at(&mut self, &PlaylistId, usize) -> bool`,
  `move_up(&mut self, &PlaylistId, usize) -> bool`, `move_down(&mut self, &PlaylistId, usize) -> bool` (hors bornes ou déjà au bord → `false`).
- `PlaylistStore::new(dir)`, `load(&self) -> Playlists`, `save(&self, &Playlists) -> io::Result<()>`.

- [ ] Tests (domaine) : `create_trims_and_refuses_blank`, `rename_refuses_blank_and_unknown`, `add_keeps_order_and_duplicates`, `move_and_remove_act_on_the_position_not_the_track` (même `TrackId` deux fois : `move_up(1)` déplace la 2ᵉ occurrence ; `remove_at(0)` laisse l'autre), `moves_at_the_edges_do_nothing`, `delete_removes_only_that_playlist`, `serde_round_trip`.
- [ ] Tests (store) : `save_then_load_round_trips`, `missing_or_corrupt_file_loads_empty`, `save_leaves_no_part_file`.
- [ ] Échec constaté, implémentation, tests verts, clippy, rustfmt sur les nouveaux fichiers.
- [ ] Commit `feat(playlists): playlists et leur fichier`

### Task 2: État et actions de l'app

**Files:** Modify `crates/app/src/state.rs` ; Test `crates/app/src/tests.rs` (nouveau `mod playlists`).

**Interfaces:**
- Consumes: Task 1.
- Produces (dans `App`) :
  - `pub playlists: Playlists`, chargé dans `new_with_config` ; écriture via un fil (même schéma que `resume::Saver::send` : le plus récent seulement).
  - `View::Playlists` (racine, `is_root`), `View::Playlist(PlaylistId)`.
  - `pub fn playlist_tracks(&self, &PlaylistId) -> Vec<Option<usize>>` : pour chaque entrée, l'indice de bibliothèque du titre (`by_id`) ou `None` (introuvable).
  - `pub fn play_playlist(&mut self, &PlaylistId, from: usize)` (depuis l'entrée `from`, en sautant les introuvables ; aucun trouvé → toast « Aucun titre disponible »), `shuffle_playlist`, `enqueue_playlist`.
  - `pub fn create_playlist(&mut self, name: &str) -> Option<PlaylistId>`, `rename_playlist`, `delete_playlist` (si la vue courante ou l'historique la montre : retour à `View::Playlists`), `add_to_playlist(&mut self, &PlaylistId, tracks: &[usize])` (toast « Ajouté à <nom> » / « <n> titres ajoutés à <nom> »), `remove_from_playlist(&PlaylistId, at)`, `move_in_playlist(&PlaylistId, at, up: bool)`, `save_queue_as_playlist(&mut self, name: &str) -> Option<PlaylistId>` (titres de la file présents dans la bibliothèque).
  - Menus : `pub track_menu: Option<TrackMenu>` avec `TrackMenu { tracks: Vec<usize>, from: Option<(PlaylistId, usize)>, picking: bool }` ; `open_track_menu(tracks, from)`, `close_track_menu()`.
  - Sheet de nom : `pub name_sheet: Option<NameSheet>` avec `NameSheet { name: TextEdit, purpose: NamePurpose }`, `NamePurpose::{Create { then_add: Vec<usize> }, Rename(PlaylistId), SaveQueue}` ; `submit_name_sheet()`.
  - Suppression : `pub playlist_delete_ask: Option<PlaylistId>`, `ask_delete_playlist`, `confirm_delete_playlist(bool)`.
- [ ] Tests : `playlists_survive_a_restart` (créer, ajouter, nouvelle `App` sur le même dossier → mêmes playlists, attendre le fil d'écriture), `playlist_resolves_tracks_after_a_library_rebuild`, `missing_tracks_are_kept_and_skipped` (Lire ne met en file que les trouvés ; tout introuvable → toast, file intacte), `play_from_an_entry_starts_there`, `deleting_the_open_playlist_goes_back`, `name_sheet_creates_then_adds`, `save_queue_as_playlist_keeps_library_tracks`, `blank_name_is_refused`.
- [ ] Échec constaté, implémentation, tests verts, clippy (pas de rustfmt sur `state.rs`).
- [ ] Commit `feat(playlists): état, actions et enregistrement`

### Task 3: Interface

**Files:** Create `crates/app/src/ui/playlists.rs` ; Modify `ui/mod.rs`, `ui/nav.rs`, `ui/library.rs`, `ui/player.rs`, `crates/app/src/icons.rs` si une icône manque ; Test `crates/app/src/tests.rs`.

**Interfaces — Consumes:** Task 2.

- [ ] Onglet « Playlists » dans `nav::ITEMS` avant « Réglages » ; `section_of` range `View::Playlist(_)` sous `View::Playlists`.
- [ ] `playlists::page` (liste + « Nouvelle playlist » ; vide : texte d'aide) et `playlists::playlist_page` (en-tête avec nom, « n titres · durée », pills Lire / Aléatoire / Ajouter à la file / Renommer / Supprimer ; lignes : introuvable grisé avec « Introuvable » ; appui court → `play_playlist(id, i)` ; appui long / clic droit → `open_track_menu(vec![idx], Some((id, i)))`).
- [ ] `playlists::track_menu` (sheet façon `album_artist`) : bibliothèque → « Ajouter à la file », « Ajouter à une playlist… » ; playlist → aussi « Monter », « Descendre », « Retirer de la playlist ». « Ajouter à une playlist… » passe en mode choix : liste des playlists + « Nouvelle playlist » (ouvre la sheet de nom avec `then_add`).
- [ ] `playlists::name_sheet` (champ + « Créer » / « Renommer » / « Enregistrer » ; Entrée valide ; Échap ferme) et `playlists::delete_dialog` (façon `sources::delete_dialog`).
- [ ] `library::track_row` : appui long / clic droit → `open_track_menu(vec![ti], None)`. Page d'album : pill « Ajouter à une playlist » → `open_track_menu(list, None)` directement en mode choix. File (`player::queue_panel`) : bouton « Enregistrer comme playlist » → sheet de nom `SaveQueue`.
- [ ] `ui::view` empile `track_menu`, `name_sheet`, `delete_dialog` ; `on_key` ferme le menu / la sheet sur Échap.
- [ ] Tests UI (runtime existant, `tap`) : `playlists_tab_creates_a_playlist`, `long_press_adds_a_track_to_a_playlist`, `playlist_page_moves_and_removes`, `album_page_adds_the_whole_album`.
- [ ] Tests verts, clippy, rustfmt sur `ui/playlists.rs` (et autres fichiers UI touchés hors liste interdite).
- [ ] Commit `feat(playlists): onglet, pages et menus`
