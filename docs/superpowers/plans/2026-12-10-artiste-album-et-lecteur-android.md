# Artiste d'album et lecteur Android — plan d'implémentation

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Une session média Android (lecteur du volet et de l'écran de verrouillage, boutons casque/Bluetooth/voiture en arrière-plan), puis l'association d'un artiste à un album entier, mémorisée dans l'app.

**Architecture:** Les commandes média arrivent en Kotlin (`PlaybackService`, `MediaSession` du framework) et passent par JNI dans une file Rust, vidée par le fil `session` (crates/app/src/session.rs) qui agit sur le lecteur même quand l'interface dort. Le fil `session` publie l'état « en cours de lecture » vers Kotlin. L'artiste d'album est une table de réglages (dossier + nom d'album → artiste) appliquée dans `App::set_library` avant le regroupement en albums.

**Tech Stack:** Rust (workspace domain/application/infrastructure/app), Rune UI, Kotlin sans Gradle ni AndroidX (`android.media.session`, `android.app.Notification.MediaStyle`), JNI via la crate `jni`.

**Spec:** `docs/superpowers/specs/2026-12-10-artiste-album-et-lecteur-android-design.md`

## Global Constraints

- Textes d'interface en français, courts, dans le style de l'app.
- Pas d'AndroidX ni de Gradle : API du framework Android uniquement ; le build passe par `scripts/android-build.sh`.
- `startForeground` dans les 5 s sur chaque chemin `startForegroundService` ; aucun appel bloquant sur le fil principal Android ; une exception d'arrière-plan sur un démarrage de service est rattrapée.
- Aucune modification des fichiers audio de l'utilisateur.
- Les tests et la commande `--snap` ne lisent ni n'écrivent jamais le vrai `~/.config` (mécanisme de dossier de configuration temporaire existant, `App::new_with_config_dir`).
- `cargo test --workspace` et `cargo clippy --workspace --all-targets -- -D warnings` passent ; pour toute modification Kotlin ou JNI, `scripts/android-build.sh` (kotlinc dans le PATH) va jusqu'à l'étape `zip`, qui n'est pas installée en local.
- Commits en français, `type(portée): description`, sans aucune mention d'IA.

## Review Focus

1. Commande média alors que la file est vide ou que l'app vient de démarrer sans titre courant : ignorée, sans panique ni notification fantôme. → test `media_command_without_track_is_ignored` (tâche 1).
2. « Suivant » depuis le casque, écran éteint : la notification et l'écran de verrouillage montrent le nouveau titre sans que l'interface se réveille. → test `next_from_media_button_updates_now_playing` (tâche 1).
3. Recherche depuis l'écran de verrouillage hors bornes (négative ou au-delà de la durée) : bornée à [0, durée]. → test `seek_command_is_clamped` (tâche 1).
4. Album réparti sur deux sous-dossiers (CD1/CD2) : une seule association en fait un seul album sous l'artiste choisi. → test `assignment_covers_every_folder_of_the_album` (tâche 4).
5. Fichier d'associations illisible, ou dossier renommé depuis : aucune association appliquée, aucune erreur visible. → test `corrupt_or_stale_assignments_are_ignored` (tâche 3).

---

### Task 1: Commandes média et état « en cours de lecture » côté Rust

**Files:**
- Modify: `crates/app/src/platform.rs` (file de commandes, point d'entrée JNI, `show_playback`)
- Modify: `crates/app/src/session.rs` (trait `Playback`, `Effect`, `Session`, fil `playback`)
- Test: tests unitaires de `session.rs` et `platform.rs`

**Interfaces:**
- Consumes: `PlayerUseCase` (`skip_to_next`, `previous`, `seek`, `stop`, `toggle_play_pause`, `current_track`, `get_state`), `LibraryUseCase::artwork(&TrackId) -> Result<Option<Artwork>, DomainError>`.
- Produces:
  - `platform::MediaCommand { Play, Pause, Toggle, Next, Previous, SeekTo(Duration), Stop }` et `MediaCommand::from_code(code: i32, arg: i64) -> Option<MediaCommand>` ; codes : 0 Play, 1 Pause, 2 Toggle, 3 Next, 4 Previous, 5 SeekTo (`arg` en ms, négatif → 0), 6 Stop ; tout autre code → `None`.
  - `platform::take_media_commands() -> Vec<MediaCommand>` (même modèle que `take_focus_events`).
  - JNI : `Java_com_ajustor_listeningunicorns_PlaybackService_nativeMediaCommand(env, class, code: jint, arg: jlong)` (méthode statique Kotlin `@JvmStatic external fun nativeMediaCommand(code: Int, arg: Long)` du `companion object` de `PlaybackService`) ; réveille l'interface comme `nativeAudioFocus`.
  - `session::NowPlaying { title: String, artist: String, album: String, duration_ms: u64, position_ms: u64, playing: bool, cover: Option<Vec<u8>> }`.
  - `Effect::Show(NowPlaying)` remplace `Effect::Show(String)`.
  - Trait `Playback` : ajoute `next`, `previous`, `seek(Duration)`, `stop`, `now_playing() -> Option<NowPlaying>` (sans pochette) ; retire `title()`.
  - `Session::on_command(&mut self, p: &mut impl Playback, cmd: MediaCommand)` : applique la commande ; vaut action de l'utilisateur (annule la reprise après interruption, comme `user_acted`).
  - `platform::show_playback(now: &NowPlaying)` appelle `MusicActivity.showPlayback(title: String, artist: String, album: String, durationMs: Long, positionMs: Long, playing: Boolean, cover: ByteArray?)` ; `hide_playback()` inchangé.
- Règles de `Session::sync` :
  - la notification reste affichée tant qu'il y a un titre courant, en lecture ou en pause ; `Effect::Hide` seulement quand il n'y a plus de titre courant (fin de file) ou après `Stop` ;
  - `Effect::Show` est émis quand l'affichage change (titre, artiste, album, durée, lecture/pause) ou après une recherche ; un simple avancement de la position n'émet rien ;
  - le focus audio suit la lecture comme aujourd'hui.
- La pochette est jointe par `with_session` quand le titre courant change (octets bruts de `LibraryUseCase::artwork`, réduits côté Kotlin) ; elle est absente des comparaisons.

- [ ] **Step 1:** Écrire les tests, avec le `Fake` de `session.rs` étendu :
  - `media_command_codes_map_to_commands` : `from_code(5, -40)` → `SeekTo(0 ms)`, `from_code(3, 0)` → `Next`, `from_code(9, 0)` → `None` ;
  - `media_command_without_track_is_ignored` : `on_command(Toggle)` puis `sync` sans titre courant → aucun effet, pas de panique ;
  - `next_from_media_button_updates_now_playing` : en lecture, `on_command(Next)` puis `sync` → `[Show(NowPlaying { title: <titre suivant>, playing: true, .. })]` ;
  - `seek_command_is_clamped` : `SeekTo(10 min)` sur un titre de 3 min → le `Fake` reçoit 3 min ;
  - `user_pause_keeps_the_notification_paused` : `on_command(Pause)` → `[AbandonFocus, Show(NowPlaying { playing: false, .. })]`, pas de `Hide` ;
  - `stop_hides_the_notification` : `on_command(Stop)` → contient `Hide` ;
  - `position_alone_does_not_republish` : seule `position_ms` change entre deux `sync` → aucun effet.
  - Adapter les tests existants de `session.rs` au nouveau `Effect::Show(NowPlaying)` et à la règle « pause = notification gardée ».
- [ ] **Step 2:** `cargo test -p listening-unicorns session` : échec de compilation ou d'assertion attendu.
- [ ] **Step 3:** Implémenter les interfaces ci-dessus ; le fil `playback` vide `take_media_commands()` à chaque tour, avant `take_focus_events()`.
- [ ] **Step 4:** `cargo test --workspace` et `cargo clippy --workspace --all-targets -- -D warnings` : succès. Pour le JNI, `PATH=<kotlinc>/bin:$PATH bash scripts/android-build.sh` : la partie Rust aarch64 compile (l'échec Kotlin sur la nouvelle signature de `showPlayback` est attendu tant que la tâche 2 n'est pas faite ; le noter dans le rapport) — ou bien mettre à jour en même temps la signature Kotlin de `MusicActivity.showPlayback` avec un corps qui délègue à `PlaybackService.show` en ignorant les nouveaux champs, pour garder le build vert.
- [ ] **Step 5:** Commit `feat(lecture): commandes média et état en cours de lecture`.

### Task 2: Session média et notification MediaStyle (Kotlin)

**Files:**
- Modify: `android/java/com/ajustor/listeningunicorns/PlaybackService.kt`
- Modify: `android/java/com/ajustor/listeningunicorns/MusicActivity.kt` (`showPlayback` avec la signature de la tâche 1)

**Interfaces:**
- Consumes: `nativeMediaCommand(code, arg)` et les codes de la tâche 1 ; `MusicActivity.showPlayback(...)` / `hidePlayback()` appelés depuis n'importe quel fil.
- Produces : rien pour Rust au-delà de la tâche 1.
- Comportement :
  - une `android.media.session.MediaSession` créée dans `onCreate` du service, `isActive = true`, libérée dans `onDestroy` ;
  - callback : `onPlay` → 0, `onPause` → 1, `onSkipToNext` → 3, `onSkipToPrevious` → 4, `onSeekTo(pos)` → 5, `onStop` → 6 ;
  - `PlaybackState` : `STATE_PLAYING` ou `STATE_PAUSED`, position, vitesse 1 ou 0, actions PLAY, PAUSE, PLAY_PAUSE, SKIP_TO_NEXT, SKIP_TO_PREVIOUS, SEEK_TO, STOP ;
  - `MediaMetadata` : titre, artiste, album, durée, et la pochette décodée par `BitmapFactory` avec `inSampleSize` pour que son grand côté fasse au plus 512 px (pochette absente ou illisible → pas de bitmap) ;
  - notification `Notification.MediaStyle().setMediaSession(token)`, trois actions (précédent, lecture/pause, suivant) en `PendingIntent.getService` immuables vers le service (actions `ACTION_PREVIOUS`, `ACTION_TOGGLE`, `ACTION_NEXT`, traitées dans `onStartCommand` par `nativeMediaCommand`), `setShowActionsInCompactView(0, 1, 2)`, icônes système `android.R.drawable.ic_media_previous` / `ic_media_play` / `ic_media_pause` / `ic_media_next` ;
  - en lecture : service au premier plan (`mediaPlayback`), notification non effaçable ; en pause : `stopForeground(STOP_FOREGROUND_DETACH)`, notification effaçable avec un `deleteIntent` qui envoie `Stop` (code 6) ;
  - tap sur la notification : ouvre l'app (comme aujourd'hui) ;
  - toutes les règles de démarrage du service livrées en 0.2.2 restent vraies (`startForeground` d'abord dans `onStartCommand`, `instance` oublié dans `stop()`, exceptions de démarrage rattrapées).

- [ ] **Step 1:** Implémenter.
- [ ] **Step 2:** `PATH=<kotlinc>/bin:$PATH bash scripts/android-build.sh` : s'arrête à « zip: command not found » ; aucune erreur Kotlin avant ; `nm -D` sur la `.so` montre `Java_com_ajustor_listeningunicorns_PlaybackService_nativeMediaCommand`.
- [ ] **Step 3:** `cargo test --workspace` et clippy : succès.
- [ ] **Step 4:** Commit `feat(android): session média, lecteur du volet et de l'écran de verrouillage`.

### Task 3: Stockage des associations d'artiste d'album

**Files:**
- Create: `crates/app/src/album_artists.rs`
- Modify: `crates/app/src/lib.rs` (module)
- Test: tests unitaires dans `album_artists.rs`

**Interfaces:**
- Produces:
  - `AlbumArtists` : table `(dossier: PathBuf, album: String) → artiste: String` ;
  - `AlbumArtists::load(path: &Path) -> AlbumArtists` (absent ou illisible → vide) ; `save(&self, path: &Path) -> std::io::Result<()>` (atomique : `.tmp` puis renommage) ;
  - `get(&self, folder: &Path, album: &str) -> Option<&str>` ; `set(&mut self, folder: PathBuf, album: String, artist: String)` ; `clear(&mut self, folder: &Path, album: &str)` ;
  - `apply(&self, tracks: &mut [Track]) -> Vec<Option<String>>` : pour chaque titre, l'artiste d'album associé (clé : dossier parent du fichier + `track.album`), et `track.artist` remplacé par cet artiste s'il valait `"Unknown Artist"` ;
  - fichier : `album_artists.json` dans le dossier de configuration de l'app (même dossier que `sources.json`).

- [ ] **Step 1:** Écrire les tests :
  - `unknown_artist_is_replaced_and_others_kept` : deux titres du même dossier et album, artistes `"Unknown Artist"` et `"Nova"`, association `"Les Phares"` → artistes `"Les Phares"` et `"Nova"`, artiste d'album `Some("Les Phares")` pour les deux ;
  - `same_album_name_in_other_folder_is_untouched` : « Best Of » dans `a/` associé, « Best Of » dans `b/` → `None` ;
  - `corrupt_or_stale_assignments_are_ignored` : fichier `{"pas": du json` → table vide ; association sur un dossier qui n'existe plus → `apply` ne change rien ;
  - `save_then_load_round_trips` (dossier temporaire).
- [ ] **Step 2:** FAIL. **Step 3:** Implémenter. **Step 4:** `cargo test -p listening-unicorns album_artists` puis `cargo test --workspace` et clippy : PASS.
- [ ] **Step 5:** Commit `feat(app): associations d'artiste d'album`.

### Task 4: Artiste d'album dans la bibliothèque et l'interface

**Files:**
- Modify: `crates/app/src/state.rs` (`App`, `set_library`, actions), `crates/app/src/ui/library.rs` (`album_page`, sélecteur), `crates/app/src/lib.rs` (scène `--snap` `album-artist`)
- Test: `crates/app/src/tests.rs`

**Interfaces:**
- Consumes: `AlbumArtists` (tâche 3).
- Produces:
  - `App.album_artists: AlbumArtists`, chargé au démarrage depuis le dossier de configuration (en mémoire seulement s'il n'y en a pas) ;
  - `set_library` applique `apply` avant le regroupement ; un album est regroupé par (nom d'album, artiste d'album associé, sinon artiste du titre) ; `Album.artist` est l'artiste d'album ; l'onglet Artistes range l'album sous cet artiste ;
  - `App::assign_album_artist(&mut self, album: usize, artist: String)` : associe l'artiste à chaque dossier distinct contenant des titres de l'album, enregistre, puis recalcule la bibliothèque à partir des titres en mémoire (sans rescanner) ; un nom vide est refusé ;
  - `App::clear_album_artist(&mut self, album: usize)` : retire les associations de ces dossiers, enregistre, recalcule ;
  - l'interface reste sur la page de l'album réassigné (son index peut changer après le recalcul : retrouver l'album par sa nouvelle clé) ;
  - clés et textes : bouton `album/artist` « Artiste de l'album » sur la page d'un album ; feuille `album-artist/sheet` avec la liste des artistes existants (`album-artist/pick/{i}`), un champ `album-artist/name` (« Autre artiste »), `album-artist/save` « Valider », `album-artist/reset` « Rétablir » (visible seulement quand une association existe), `album-artist/cancel` « Annuler » ;
  - scène `--snap` : `album-artist` (feuille ouverte), avec le dossier de configuration temporaire.

- [ ] **Step 1:** Écrire les tests :
  - `assigning_an_artist_merges_a_split_album` : un album dont les 3 titres ont 3 artistes différents (donc 3 albums) → après `assign_album_artist(…, "Divers")`, un seul album de 3 titres, artiste `"Divers"` ;
  - `assignment_covers_every_folder_of_the_album` : album « Live » réparti sur `Live/CD1` et `Live/CD2`, tous `"Unknown Artist"` → après association, un seul album sous l'artiste choisi, et l'association survit à un nouveau `App` sur le même dossier de configuration ;
  - `reset_restores_the_original_albums` ;
  - `album_artist_sheet_picks_an_existing_artist` : `tap("album/artist")`, `tap("album-artist/pick/0")` → l'album est rangé sous cet artiste ;
  - `empty_artist_name_is_refused`.
- [ ] **Step 2:** FAIL. **Step 3:** Implémenter. **Step 4:** PASS (`cargo test --workspace`, clippy), puis capture `album-artist` à `390x844` et `1120x760` avec `HOME`, `XDG_CONFIG_HOME` et `XDG_DATA_HOME` pointés vers un dossier temporaire.
- [ ] **Step 5:** Commit `feat(app): choisir l'artiste d'un album`.
