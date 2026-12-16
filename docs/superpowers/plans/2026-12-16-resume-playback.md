# Reprise de la lecture — plan d'implémentation

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** à la réouverture, l'app retrouve la file, le titre en cours (en pause, à la position gardée), l'aléatoire et la répétition.

**Architecture:** un `SavedPlayback` (serde, `domain`) décrit l'état à garder ; `PlayerUseCase` sait le produire (`snapshot`) et le remettre « à froid » (`restore`, sans toucher à la sortie audio) ; un `PlaybackStore` l'écrit dans `playback.json` ; l'app restaure une fois au lancement et enregistre au fil de l'eau depuis `poll`.

**Tech Stack:** Rust (workspace domain / application / infrastructure / app), serde_json, Rune UI.

**Spec:** `docs/superpowers/specs/2026-12-16-resume-playback-design.md`

## Global Constraints

- Fichier : `playback.json` dans le dossier de configuration de l'app ; écriture `.part` puis renommage ; sans dossier de configuration, rien n'est gardé.
- À la réouverture, le titre en cours est **en pause** à la position gardée ; rien ne démarre seul ; aucun accès réseau ni à la sortie audio avant que l'utilisateur appuie sur lecture.
- Enregistrer quand la file, l'index, l'aléatoire, la répétition ou l'état lecture/pause change, au passage en arrière-plan, et quand la position a bougé d'au moins **5 s** pendant la lecture. L'écriture se fait hors du fil de l'interface.
- Rien n'est écrit avant la restauration. Une file vide efface `playback.json`.
- Restauration une seule fois, quand `loaded` est vrai et `catalogs_loading` faux, et seulement si la file du lecteur est vide. Jamais en mode démo.
- Un titre cast depuis un autre appareil (`external`) n'est pas gardé ; un cast en cours n'est pas repris.
- Aucun toast sur un échec d'écriture.
- Ne jamais lancer rustfmt sur `crates/app/src/state.rs`, `update.rs`, `ui/update.rs`, `player_usecase.rs`, `lib.rs` ; ne jamais lancer `cargo fmt`. Autres fichiers : `rustfmt --edition 2024 <fichier>` seulement.
- Les tests ne touchent jamais le vrai `~/.config` ni `~/.cache` (commande de test ci-dessous).

Commande de test : `T=/tmp/claude-1000/s/901919524709/scratchpad/testhome; HOME=$T XDG_CONFIG_HOME=$T/.config XDG_DATA_HOME=$T/.local/share XDG_CACHE_HOME=$T/.cache CARGO_HOME=/home/alexandre/.cargo RUSTUP_HOME=/home/alexandre/.rustup rtk proxy cargo test -q --workspace`
Clippy : `CARGO_HOME=/home/alexandre/.cargo rtk proxy cargo clippy -q --workspace --all-targets -- -D warnings`

## Review Focus

1. Après restauration, l'utilisateur appuie sur **suivant** avant lecture : le titre suivant joue normalement, l'état « à froid » est oublié (test Task 1).
2. Après restauration, **cast** démarré sans avoir appuyé sur lecture : le cast doit partir du titre et de la position restaurés, ou au pire ne rien casser (pas de panique, pas de lecture fantôme). Vérifier `current_file` / `resume_here` à froid (test Task 1 : `resume_here` à froid charge le titre à la position).
3. Le titre en cours a disparu de la bibliothèque : rien n'est en cours, le reste de la file est là, lecture ne fait rien d'étrange (test Task 1).
4. L'utilisateur lance une lecture avant la fin du chargement de la bibliothèque : la sauvegarde n'écrase pas sa file (test Task 3).
5. `playback.json` corrompu ou d'un format ancien : ignoré, l'app démarre avec une file vide (test Task 2).

---

### Task 1: État gardé du lecteur (domain + application)

**Files:**
- Modify: `crates/domain/src/entities/player_state.rs` (serde sur `RepeatMode`)
- Create: `crates/domain/src/entities/playback.rs` (+ `mod.rs`)
- Modify: `crates/domain/src/entities/queue.rs`
- Modify: `crates/application/src/usecases/player_usecase.rs`
- Test: `crates/domain/src/entities/queue.rs` (tests du module), `crates/application/tests/player.rs`

**Interfaces:**
- Produces:
  - `domain::entities::playback::SavedPlayback { tracks: Vec<TrackId>, original: Vec<TrackId>, index: Option<usize>, shuffle: bool, repeat: RepeatMode, position_secs: f64, #[serde(default)] explored: Vec<RemoteTrack> }` — `Debug, Clone, PartialEq, Serialize, Deserialize`.
  - `RepeatMode` gagne `Serialize, Deserialize`.
  - `Queue::original(&self) -> &[TrackId]`
  - `Queue::restore(original: Vec<TrackId>, tracks: Vec<TrackId>, index: Option<usize>, shuffled: bool) -> Queue` (index hors bornes → `None`).
  - `PlayerUseCase::snapshot(&self) -> SavedPlayback` (`explored` vide : l'app le remplit ; position = `state.position`).
  - `PlayerUseCase::restore(&mut self, saved: &SavedPlayback, keep: &dyn Fn(&TrackId) -> bool)`

- [ ] **Step 1: Tests qui échouent**

Dans `crates/application/tests/player.rs`, avec le `setup(n)` et le `FakeAudio` existants :

```rust
#[test]
fn restore_is_paused_at_position_without_touching_audio() {
    // saved: tracks ids[0..3], index Some(1), position 42 s, shuffle false, repeat All
    // after restore: state.status == Paused, current_track_id == Some(ids[1]),
    // position == 42 s, repeat == All, queue().tracks() == ids[0..3];
    // FakeAudio received no play/seek/resume call.
}

#[test]
fn play_after_restore_loads_the_track_at_the_saved_position() {
    // restore as above, then toggle_play_pause():
    // status Playing, FakeAudio played ids[1]'s path at 42 s.
}

#[test]
fn seek_after_restore_only_moves_the_position() {
    // restore, seek(10 s): position 10 s, no audio call; then toggle_play_pause()
    // plays at 10 s.
}

#[test]
fn next_after_restore_plays_the_next_track_normally() {
    // restore index 1, skip_to_next(): ids[2] plays from 0, status Playing.
}

#[test]
fn restore_drops_missing_tracks_and_a_missing_current() {
    // keep rejects ids[1] (the current): queue == [ids[0], ids[2]],
    // current_track_id None, status Stopped, queue().current_index() None.
}

#[test]
fn snapshot_round_trips_through_restore() {
    // play_queue, toggle_shuffle, cycle_repeat, seek; snapshot();
    // restore it into a fresh PlayerUseCase: same tracks, original, index,
    // shuffle, repeat, position.
}
```

Dans `queue.rs` : `restore_keeps_both_orders_and_rejects_bad_index` (index 9 sur 3 titres → `current_index() == None` ; `original()` et `tracks()` rendus tels quels ; `is_shuffled()` suit l'argument).

- [ ] **Step 2: Lancer les tests — échec (fonctions absentes)**

- [ ] **Step 3: Implémenter**

`restore` : filtre `tracks` et `original` par `keep` ; l'index pointe sur le même titre après filtrage s'il est gardé, sinon `None`. Titre courant gardé → `current_track_id`, `status = Paused`, `position`, `duration` depuis le dépôt (`find_by_id`, sinon 0), et un nouveau champ `cold: bool = true`. Sinon `status = Stopped`. `state.shuffle`, `state.repeat` repris. Aucun appel à `audio`.

État à froid :
- `toggle_play_pause` depuis `Paused` à froid → `cold = false` puis `resume_here(position, false)`.
- `seek` à froid → seulement `state.position` (bornée à `duration` si connue).
- `resume_here` à froid (retour de cast) marche déjà : il charge le titre ; il remet `cold = false`.
- `play_track`, `play_remote`, `stop`, `play_queue_at`, `play_external` remettent `cold = false`.
- `tick` n'agit que sur `Playing` : rien à changer, mais un test le confirme implicitement (aucun appel audio après restore + tick).

- [ ] **Step 4: Tests — tout passe** (commande de test, clippy)

- [ ] **Step 5: Commit** — `feat(lecteur): état gardé de la file et reprise à froid`

### Task 2: `PlaybackStore` (infrastructure)

**Files:**
- Create: `crates/infrastructure/src/persistence/playback_store.rs` (+ `mod.rs`)

**Interfaces:**
- Consumes: `SavedPlayback` (Task 1).
- Produces: `PlaybackStore::new(dir: PathBuf) -> Self` (`Clone`), `load(&self) -> Option<SavedPlayback>`, `save(&self, &SavedPlayback) -> io::Result<()>`, `clear(&self)`. Fichier `dir/playback.json`, `.part` puis renommage, sur le modèle de `saved_albums_store.rs`.

- [ ] **Step 1: Tests qui échouent** (dans le module, dossier temporaire) :
  `save_then_load_round_trips` (avec un `RemoteTrack` exploré), `missing_file_loads_none`, `corrupt_file_loads_none` (écrire `"{pas du json"`), `clear_removes_the_file`, `save_leaves_no_part_file`.
- [ ] **Step 2: Échec attendu**
- [ ] **Step 3: Implémenter**
- [ ] **Step 4: Tests + clippy ; `rustfmt --edition 2024` sur le nouveau fichier**
- [ ] **Step 5: Commit** — `feat(lecteur): fichier de reprise de la lecture`

### Task 3: Restaurer au lancement, enregistrer au fil de l'eau (app)

**Files:**
- Modify: `crates/app/src/state.rs`
- Test: `crates/app/src/tests.rs`

**Interfaces:**
- Consumes: Tasks 1 et 2 ; existants : `App::new_with_config`, `poll`, `publish_played`, `explored`, `catalogs_loading`, `loaded`, `demo`, `platform::is_foreground()`, `services().player`.
- Produces (dans `App`) : `playback_store: Option<PlaybackStore>`, `restored: bool`, `pub(crate) fn restore_playback(&mut self)`, `pub(crate) fn save_playback_if_changed(&mut self)` (appelées depuis `poll`).

- [ ] **Step 1: Tests qui échouent** (dans `tests.rs`, dossier de config temporaire comme les tests existants) :
  - `playback_is_restored_paused_once_library_and_catalogs_are_read` : écrire un `playback.json` (titres de la bibliothèque de test, index 1, 30 s) ; tant que `catalogs_loading` est vrai, rien n'est restauré ; une fois `loaded && !catalogs_loading`, `restore_playback` remet la file, statut `Paused`, position 30 s.
  - `explored_tracks_come_back_with_the_queue` : un `RemoteTrack` exploré dans `explored` du fichier ; après restauration il est dans la file et `now_track()` le décrit.
  - `nothing_is_saved_before_restore` : avant restauration, `save_playback_if_changed` n'écrit rien (le fichier d'origine est intact).
  - `a_queue_started_before_restore_is_kept` (Review Focus 4) : jouer une file avant restauration ; `restore_playback` ne la remplace pas ; `restored` passe à vrai ; la sauvegarde suivante écrit la nouvelle file.
  - `saves_on_change_and_every_5_seconds_of_play` : après restauration, changer de titre → fichier réécrit ; position +3 s en lecture → pas réécrit ; +5 s → réécrit ; mise en pause → réécrit.
  - `empty_queue_clears_the_file`.
  - `explored_saved_only_for_tracks_in_the_queue`.
- [ ] **Step 2: Échec attendu**
- [ ] **Step 3: Implémenter**
  - `playback_store` créé dans `new_with_config` à côté de `saved_store`.
  - `restore_playback` : si `restored` ou démo ou pas de magasin → rien. Si la file du lecteur n'est pas vide → `restored = true`, rien d'autre. Sinon charger ; republier les `explored` (même chemin que `publish_played`, qui prend des `RemoteTrack`) ; `keep` = titre présent dans la bibliothèque (`by_id`) ou dans `explored` ; `player.restore(...)` ; `restored = true` ; noter l'état comme « déjà enregistré ».
  - `save_playback_if_changed` : rien avant `restored`. Clé comparée : (tracks, original, index, shuffle, repeat, statut lecture/pause, au premier plan). Écrire si la clé change, ou si en lecture et |position − dernière position écrite| ≥ 5 s. `explored` = les `RemoteTrack` des titres de la file présents dans `explored` (garder le `RemoteTrack` d'origine : ajouter à côté de `explored` une table `TrackId → RemoteTrack` remplie par `publish_played`). File vide → `clear()`. Écriture via `std::thread::spawn` ; aucun toast.
  - Dans `poll` : `if s.loaded && !s.catalogs_loading { s.restore_playback() }` puis `s.save_playback_if_changed()`.
  - `prune_explored` élague aussi la nouvelle table.
- [ ] **Step 4: Tests + clippy (pas de rustfmt sur `state.rs`)**
- [ ] **Step 5: Commit** — `feat(lecteur): reprendre la file et la position au retour dans l'app`
