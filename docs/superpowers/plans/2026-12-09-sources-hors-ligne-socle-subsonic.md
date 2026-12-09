# Sources hors ligne : socle + Subsonic. Plan d'implémentation

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Télécharger des titres d'un serveur Subsonic/OpenSubsonic dans un dossier géré par l'app, pour les écouter hors ligne dans la bibliothèque. Sur Android, les téléchargements continuent en arrière-plan.

**Architecture:** Approche « tout finit en fichier local ». Un `DownloadUseCase` (application) tire les octets d'un `MusicSourcePort` (infrastructure : client Subsonic) vers `<fichier>.part`, puis renomme le fichier et l'ajoute au dépôt sans rescan complet. La bibliothèque indexe deux racines : le dossier de musique et le dossier géré. `RemoteRef` garde le lien avec l'origine, pour la lecture en direct plus tard.

**Tech Stack:** Rust 1.99.1 (edition 2024), Rune (UI), ureq 2 (HTTP), serde/serde_json, lofty, md-5 (jeton Subsonic), Kotlin (service Android).

**Spec:** `docs/superpowers/specs/2026-12-09-sources-hors-ligne-design.md` (étapes 1 et 2 du découpage). Podcasts et Jellyfin auront leurs propres plans.

## Global Constraints

- Les textes de l'interface et les messages d'erreur sont en **français**, courts, dans le style de `crates/app/src/update.rs` (« pas de connexion (…) », « serveur : erreur 500 »).
- Rien ne bloque le thread de l'UI : tout appel réseau ou disque passe par un thread et revient par `Msg` + `waker`, comme `App::scan`.
- Un mot de passe ou un jeton n'apparaît jamais dans un log, un toast, un `Display` d'erreur ou une URL affichée.
- Rien n'est écrit dans le dossier de musique de l'utilisateur. Les téléchargements vont dans le dossier géré :
  - desktop : `dirs::data_dir()/listening-unicorns/Hors ligne` ;
  - Android : `getExternalFilesDir(DIRECTORY_MUSIC)`.
- Disposition des fichiers : `Serveurs/<id de la source>/<Artiste>/<Album>/<nn> - <Titre>.<ext>`.
- La file de téléchargements reste **en mémoire**.
- `cargo clippy --workspace --all-targets -- -D warnings` et `cargo test --workspace` passent à chaque commit.
- Messages de commit en français, au format `type(portée): description`, comme dans l'historique.

## Review Focus

1. **Adresse de serveur sous un sous-chemin ou avec `/` final** (`https://h/navidrome/`) : les appels doivent viser `https://h/navidrome/rest/ping.view`, sans `//`. Test dans la tâche 8.
2. **Erreur Subsonic dans une réponse HTTP 200** (`"status":"failed"`, code 40 = identifiants faux) : elle doit donner `SourceError::Auth`, pas un succès vide. Test dans la tâche 8.
3. **Deux titres qui donnent le même nom de fichier une fois nettoyé** (`Live?` et `Live_` sur le même album) : le second ne doit pas écraser le premier. Test dans la tâche 5.
4. **Process tué en plein téléchargement** (Android, ou fermeture) : les `.part` restants sont supprimés au lancement suivant et n'apparaissent jamais dans la bibliothèque. Test dans la tâche 2.
5. **Dossier géré absent** (premier lancement) : le scan ne doit pas échouer ; seule l'absence du dossier de musique est une erreur. Test dans la tâche 2.

---

## Fichiers

| Fichier | Rôle |
|---|---|
| `crates/domain/src/entities/source.rs` (créé) | `SourceId`, `SourceKind`, `Source`, `RemoteRef`, `RemoteArtist`, `RemoteAlbum`, `RemoteTrack`, `SearchResults` |
| `crates/domain/src/errors.rs` | `SourceError` |
| `crates/application/src/ports/music_source_port.rs` (créé) | trait `MusicSourcePort` |
| `crates/application/src/ports/library_port.rs` | `read_track` sur le scanner |
| `crates/application/src/usecases/library_usecase.rs` | scan multi-racines, `index_file`, `remove_file` |
| `crates/application/src/usecases/download_usecase.rs` (créé) | file de téléchargements, `.part`, annulation |
| `crates/application/src/offline_path.rs` (créé) | nettoyage des noms, chemin d'un titre téléchargé |
| `crates/infrastructure/src/persistence/download_index.rs` (créé) | `downloads.json` |
| `crates/infrastructure/src/persistence/source_store.rs` (créé) | `sources.json` + `secrets/` |
| `crates/infrastructure/src/remote/subsonic.rs` (créé) + `tests/fixtures/subsonic/*.json` | client Subsonic |
| `crates/app/src/platform.rs` | `offline_root()`, JNI du service |
| `crates/app/src/state.rs` | messages et état des téléchargements, sources, navigation de parcours |
| `crates/app/src/ui/sources.rs` (créé) | Réglages › Sources, parcours d'un serveur |
| `crates/app/src/ui/downloads.rs` (créé) | pastille et panneau de téléchargements |
| `android/java/com/ajustor/listeningunicorns/DownloadService.kt` (créé), `android/AndroidManifest.xml`, `android/res/xml/network_security_config.xml` (créé) | service en premier plan, trafic en clair autorisé |

---

## Étape 1 : Socle

### Task 1: Entités des sources

**Files:**
- Create: `crates/domain/src/entities/source.rs`
- Modify: `crates/domain/src/entities/mod.rs`, `crates/domain/src/errors.rs`
- Test: `crates/domain/src/entities/source.rs` (module `tests`)

**Interfaces:**
- Produces:
  - `pub struct SourceId(pub Uuid)`, avec `new()` et `Display` (forme courte : les 8 premiers caractères hexadécimaux, utilisée dans les chemins) ;
  - `pub enum SourceKind { Subsonic }` (Jellyfin viendra plus tard) ;
  - `pub struct Source { id: SourceId, kind: SourceKind, name: String, base_url: String, user: String }` ;
  - `pub struct RemoteRef { source: SourceId, item: String }` ;
  - `pub struct RemoteArtist { r#ref: RemoteRef, name: String, album_count: u32 }` ;
  - `pub struct RemoteAlbum { r#ref: RemoteRef, title: String, artist: String, year: Option<u32>, cover: Option<String>, track_count: u32 }` ;
  - `pub struct RemoteTrack { r#ref: RemoteRef, title: String, artist: String, album: String, track_number: Option<u32>, duration: Option<Duration>, size: Option<u64>, suffix: String, cover: Option<String> }` ;
  - `pub struct SearchResults { artists: Vec<RemoteArtist>, albums: Vec<RemoteAlbum>, tracks: Vec<RemoteTrack> }`.
  - Tous les champs sont `pub`. Tous les types dérivent `Debug, Clone, PartialEq, Serialize, Deserialize` ; `SourceId` et `RemoteRef` dérivent aussi `Eq, Hash`.
  - `pub enum SourceError { Unreachable(String), Auth, NotFound, Server(String), Io(String), Cancelled }`, via `thiserror`, avec des messages en français :
    - « serveur injoignable : {0} » ;
    - « identifiants refusés » ;
    - « introuvable sur le serveur » ;
    - « erreur du serveur : {0} » ;
    - « écriture impossible : {0} » ;
    - « annulé ».

- [ ] **Step 1:** Écrire les tests `source_id_short_display_is_8_hex` (assert `id.to_string().len() == 8`) et `remote_ref_roundtrips_json` (sérialisation, désérialisation, égalité).
- [ ] **Step 2:** `cargo test -p domain source` → échec de compilation.
- [ ] **Step 3:** Implémenter les types (dépendance `serde` déjà présente dans `domain`).
- [ ] **Step 4:** `cargo test -p domain` → PASS.
- [ ] **Step 5:** Commit `feat(domain): entités des sources distantes`.

### Task 2: Bibliothèque sur plusieurs racines

**Files:**
- Modify: `crates/application/src/ports/library_port.rs`, `crates/application/src/usecases/library_usecase.rs`, `crates/infrastructure/src/local/file_scanner.rs`
- Test: `crates/application/tests/library_roots.rs` (créé), avec un faux scanner

**Interfaces:**
- Produces :
  - `LibraryScannerPort::read_track(&self, path: &Path) -> Option<Track>`, qui renvoie `None` par défaut. `LocalFileScanner` l'implémente avec `read_metadata` quand l'extension est prise en charge.
  - `LibraryUseCase::scan_and_index_roots(&self, primary: &Path, extra: &[PathBuf]) -> Result<usize, DomainError>` :
    - si `primary` est absent : `Err`, avec le même message qu'aujourd'hui ;
    - une racine `extra` absente est ignorée ;
    - avant le scan, supprime récursivement les fichiers `*.part` des racines `extra`, et d'elles seulement ;
    - concatène les résultats, dédoublonne par `TrackId`, puis remplace le contenu du dépôt (`clear` + `save_many`).
  - `scan_and_index(path)` reste en place et délègue avec `extra = &[]`.
  - `LibraryUseCase::index_file(&self, path: &Path) -> Result<Track, DomainError>` : appelle `read_track` puis `save` ; si `read_track` renvoie `None`, rend `DomainError::Metadata`.
  - `LibraryUseCase::remove_file(&self, path: &Path) -> Result<(), DomainError>` : supprime le fichier du disque puis `delete(TrackId::from_path(path))`.

- [ ] **Step 1:** Écrire les tests dans `library_roots.rs` :
  - `missing_extra_root_is_ignored` : `primary` existe, `extra` n'existe pas → `Ok` ;
  - `missing_primary_root_is_an_error` ;
  - `same_file_under_two_roots_is_indexed_once` : `extra` est un sous-dossier de `primary` ;
  - `leftover_part_files_are_deleted_from_extra_roots` : `a.mp3.part` dans `extra` disparaît, alors qu'un `b.part` dans `primary` reste ;
  - `index_file_adds_one_track_without_rescan` ;
  - `remove_file_deletes_file_and_track`.

  Utiliser `tempfile` (à ajouter en dev-dependency de `application`).
- [ ] **Step 2:** `cargo test -p application --test library_roots` → FAIL.
- [ ] **Step 3:** Implémenter.
- [ ] **Step 4:** `cargo test -p application` → PASS.
- [ ] **Step 5:** Commit `feat(library): scan sur plusieurs racines et indexation d'un fichier`.

### Task 3: Dossier géré et branchement dans l'app

**Files:**
- Modify: `crates/app/src/platform.rs`, `crates/app/src/lib.rs` (`Services`, `install_services`), `crates/app/src/state.rs` (`App::scan`, `demo_scene`), `android/java/com/ajustor/listeningunicorns/MusicActivity.kt`

**Interfaces:**
- Produces :
  - `platform::offline_root() -> PathBuf` :
    - desktop : `dirs::data_dir()` (à défaut le dossier courant) + `listening-unicorns/Hors ligne` ;
    - Android : la valeur de `MusicActivity.offlineDir(): String`, qui renvoie `getExternalFilesDir(Environment.DIRECTORY_MUSIC)!!.absolutePath`. Elle est lue par un nouvel assistant JNI `android::call_string(method) -> Option<String>`, sur le modèle de `call` ; si l'appel échoue, on prend `/storage/emulated/0/Android/data/com.ajustor.listeningunicorns/files/Music`.
  - `Services.offline_dir: PathBuf`.
  - `App::scan` appelle `scan_and_index_roots(&dir, &[offline_dir])`.

- [ ] **Step 1:** Écrire le test `offline_root_is_under_data_dir` dans `crates/app/src/tests.rs`, sous `#[cfg(not(target_os = "android"))]` : assert `ends_with("listening-unicorns/Hors ligne")`.
- [ ] **Step 2:** Lancer `cargo test -p listening-unicorns offline_root` et vérifier qu'il échoue.
- [ ] **Step 3:** Implémenter, y compris `offlineDir()` en Kotlin.
- [ ] **Step 4:** `cargo test --workspace` → PASS. Puis lancer `cargo run`, déposer un `.mp3` dans le dossier géré, et vérifier qu'il apparaît dans Titres après « Analyser ».
- [ ] **Step 5:** Commit `feat(app): dossier hors ligne géré, indexé avec la bibliothèque`.

### Task 4: Index des téléchargements

**Files:**
- Create: `crates/infrastructure/src/persistence/download_index.rs`
- Modify: `crates/infrastructure/src/persistence/mod.rs`

**Interfaces:**
- Produces : `pub struct DownloadIndex`, qui contient une map chemin → `RemoteRef` et le chemin du fichier JSON.
  - `DownloadIndex::load(file: PathBuf) -> Self` : un fichier absent ou invalide donne un index vide.
  - `save(&self) -> Result<(), DomainError>` : écriture atomique dans `.tmp`, puis renommage.
  - `insert(&mut self, path: PathBuf, r: RemoteRef)`.
  - `remove(&mut self, path: &Path)`.
  - `contains_ref(&self, r: &RemoteRef) -> Option<&Path>`.
  - `paths_of_source(&self, s: &SourceId) -> Vec<PathBuf>`.
  - `prune_missing(&mut self) -> usize` : retire les chemins qui n'existent plus et renvoie le nombre retiré.
  - Le fichier est `<config>/listening-unicorns/downloads.json`.

- [ ] **Step 1:** Écrire les tests :
  - `roundtrip_save_load` ;
  - `corrupt_file_loads_empty` ;
  - `prune_missing_drops_deleted_files` (crée deux fichiers temporaires, en supprime un, puis assert le retour 1) ;
  - `contains_ref_finds_downloaded_track`.
- [ ] **Step 2:** `cargo test -p infrastructure download_index` → FAIL.
- [ ] **Step 3:** Implémenter (`serde_json` déjà présent ; `tempfile` en dev-dependency).
- [ ] **Step 4:** PASS.
- [ ] **Step 5:** Commit `feat(infra): index des téléchargements`.

### Task 5: Chemins hors ligne et file de téléchargements

**Files:**
- Create: `crates/application/src/offline_path.rs`, `crates/application/src/ports/music_source_port.rs`, `crates/application/src/usecases/download_usecase.rs`
- Test: `crates/application/tests/downloads.rs`

**Interfaces:**
- Consumes : les types de la tâche 1.
- Produces :
  - `offline_path::sanitize(name: &str) -> String` :
    - remplace `/ \ : * ? " < > |` et les caractères de contrôle par `_` ;
    - retire les points et espaces de début et de fin ;
    - tronque à 100 caractères, sur une frontière de caractère ;
    - une chaîne vide donne `Sans titre`.
  - `offline_path::track_path(root: &Path, t: &RemoteTrack) -> PathBuf` :
    - forme `root/Serveurs/<source short id>/<Artiste>/<Album>/<nn> - <Titre>.<suffix>` ;
    - `nn` est sur deux chiffres, et la partie `nn - ` est absente quand il n'y a pas de numéro ;
    - en cas de collision avec un fichier existant d'une **autre** origine, on suffixe ` (2)`, ` (3)`… Cette fonction reçoit `is_taken: &dyn Fn(&Path) -> bool`.
  - Le trait `MusicSourcePort: Send + Sync` :
    - `ping(&self) -> Result<(), SourceError>` ;
    - `artists(&self) -> Result<Vec<RemoteArtist>, SourceError>` ;
    - `artist_albums(&self, artist: &RemoteRef) -> Result<Vec<RemoteAlbum>, SourceError>` ;
    - `album_tracks(&self, album: &RemoteRef) -> Result<Vec<RemoteTrack>, SourceError>` ;
    - `search(&self, q: &str) -> Result<SearchResults, SourceError>` ;
    - `cover(&self, cover: &str, size: u32) -> Result<Vec<u8>, SourceError>` ;
    - `download(&self, track: &RemoteRef, out: &mut dyn std::io::Write, progress: &mut dyn FnMut(u64, Option<u64>) -> bool) -> Result<(), SourceError>`. `progress` reçoit (octets reçus, total connu) ; s'il renvoie `false`, le téléchargement s'arrête avec `Cancelled`.
  - `pub type JobId = u64`.
  - `pub enum DownloadEvent { Queued { id, title }, Progress { id, done: u64, total: Option<u64> }, Finished { id, path: PathBuf, r#ref: RemoteRef }, Failed { id, title, error: String }, Cancelled { id }, Idle }`. `Idle` est émis quand la file devient vide.
  - `DownloadUseCase::new(on_event: Arc<dyn Fn(DownloadEvent) + Send + Sync>) -> Self`. La file est en mémoire, servie par **un** thread de travail, démarré à la première mise en file.
  - `enqueue(&self, source: Arc<dyn MusicSourcePort>, track: RemoteTrack, dest: PathBuf) -> JobId`.
  - `cancel(&self, id: JobId)`.
  - `cancel_all(&self)`.
  - `pending(&self) -> usize`.
  - Le travail écrit dans `dest + ".part"` (dossiers parents créés), puis renomme vers `dest` en cas de succès. En cas d'échec ou d'annulation, il supprime le `.part`.

- [ ] **Step 1:** Écrire les tests dans `downloads.rs` avec `FakeSource`, qui écrit N octets par morceaux et peut échouer après K octets :
  - `sanitize_replaces_forbidden_chars` (`"AC/DC: Live?"` → `"AC_DC_ Live_"`) ;
  - `sanitize_empty_is_sans_titre` ;
  - `sanitize_truncates_to_100_chars_on_char_boundary` (avec des `é`) ;
  - `track_path_layout` ;
  - `track_path_without_number_has_no_prefix` ;
  - `colliding_names_get_suffix` (Review Focus 3) ;
  - `success_renames_part_and_emits_finished` ;
  - `failure_removes_part_and_emits_failed` ;
  - `cancel_stops_and_removes_part` ;
  - `idle_emitted_when_queue_drains`.

  Les événements sont collectés dans un `Mutex<Vec<_>>`, avec une attente bornée de 5 s.
- [ ] **Step 2:** `cargo test -p application --test downloads` → FAIL.
- [ ] **Step 3:** Implémenter.
- [ ] **Step 4:** PASS.
- [ ] **Step 5:** Commit `feat(download): file de téléchargements avec fichiers .part`.

### Task 6: Téléchargements dans l'app (état et UI)

**Files:**
- Modify: `crates/app/src/state.rs`, `crates/app/src/lib.rs`, `crates/app/src/ui/mod.rs`, `crates/app/src/ui/nav.rs`
- Create: `crates/app/src/ui/downloads.rs`
- Test: `crates/app/src/tests.rs`

**Interfaces:**
- Consumes : `DownloadUseCase`, `DownloadEvent` (tâche 5), `DownloadIndex` (tâche 4), `LibraryUseCase::index_file` / `remove_file` (tâche 2).
- Produces :
  - `Services.downloads: Arc<DownloadUseCase>`, dont le callback envoie `Msg::Download(DownloadEvent)` puis appelle le waker. Le waker est mémorisé dans un `OnceLock` rempli par `setup`.
  - `App.downloads: Vec<DownloadRow>`, avec `DownloadRow { id, title, done, total, state }`, ainsi que `App.show_downloads: bool` et `App.index: DownloadIndex`.
  - Traitement des événements :
    - `Finished` : `index_file`, `index.insert` + `save`, `set_library` avec les titres à jour, puis un toast « Téléchargé : {titre} » quand la file devient vide (un seul toast par lot : « {n} titres téléchargés ») ;
    - `Failed` : toast « Échec : {titre} ({erreur}) ».
  - `App::delete_download(&mut self, path: &Path)` : `remove_file` puis `index.remove` + `save`.
  - Au lancement, `index.prune_missing()` puis `save`.
  - UI : une pastille avec le nombre en cours (`downloads/badge`), dans la barre latérale sous les stats et à droite du mini-lecteur sur mobile. Un tap ouvre le panneau `downloads/panel` : une ligne par téléchargement (titre, barre de progression), un bouton `downloads/cancel/{id}` et un bouton `downloads/cancel-all`.
  - Scène `--snap` : `downloads`.

- [ ] **Step 1:** Écrire les tests :
  - `download_badge_shows_pending_count` : injecter deux `Queued` dans l'état de démo, puis vérifier que `rt.find("downloads/badge")` renvoie `Some` ;
  - `finished_download_joins_library` : injecter `Finished` vers un mp3 généré dans un dossier temporaire (copie d'un fichier de test minimal) et vérifier que `s.tracks` le contient.
- [ ] **Step 2:** `cargo test -p listening-unicorns download` → FAIL.
- [ ] **Step 3:** Implémenter. Les couleurs viennent de `Palette`, et la progression est dessinée avec la barre de `widgets.rs`.
- [ ] **Step 4:** PASS. Puis `MUSIC_DEMO_DIR=… cargo run -- --snap /tmp/dl.png --scene downloads --size 390x844`, et regarder la capture.
- [ ] **Step 5:** Commit `feat(app): suivi des téléchargements`.

### Task 7: Service Android en premier plan

**Files:**
- Create: `android/java/com/ajustor/listeningunicorns/DownloadService.kt`, `android/res/xml/network_security_config.xml`
- Modify: `android/AndroidManifest.xml`, `crates/app/src/platform.rs`, `crates/app/src/state.rs`, `scripts/android-build.sh` (le Kotlin compilé couvre déjà `*.kt`, à vérifier)

**Interfaces:**
- Consumes : `DownloadEvent` (le nombre en cours et le titre courant).
- Produces :
  - Kotlin `DownloadService : Service` :
    - démarré par `MusicActivity.startDownloads()` via `startForegroundService` ;
    - `startForeground` avec le type `FOREGROUND_SERVICE_TYPE_DATA_SYNC` ;
    - canal de notification `downloads`, nommé « Téléchargements » ;
    - texte « Téléchargement {n}/{total} · {titre} » ;
    - action « Annuler tout », qui appelle le `external fun nativeCancelAll()` de `MusicActivity`.
  - `MusicActivity.updateDownloads(done: Int, total: Int, title: String)` et `stopDownloads()`.
  - Sur Android 13+, `POST_NOTIFICATIONS` est demandée au premier `startDownloads`.
  - Rust :
    - `platform::downloads_started()`, `platform::downloads_progress(done: u32, total: u32, title: &str)` et `platform::downloads_stopped()`, sans effet hors Android ;
    - `Java_com_ajustor_listeningunicorns_MusicActivity_nativeCancelAll`, qui appelle `services().downloads.cancel_all()` ;
    - un nouvel assistant JNI `call_with(method, sig, args)`.
  - Branchement : `state.rs` appelle `downloads_started` au premier `Queued` d'un lot, `downloads_progress` à chaque `Finished`, `Failed` ou `Cancelled`, et `downloads_stopped` sur `Idle`.
  - Manifeste :
    - permissions `FOREGROUND_SERVICE`, `FOREGROUND_SERVICE_DATA_SYNC` et `POST_NOTIFICATIONS` ;
    - `<service android:name=".DownloadService" android:foregroundServiceType="dataSync" android:exported="false"/>` ;
    - `android:networkSecurityConfig="@xml/network_security_config"`, avec `cleartextTrafficPermitted="true"` sur `base-config`.

- [ ] **Step 1:** `cargo clippy --workspace --all-targets -- -D warnings` → PASS. Les fonctions `platform` sont des no-op sur desktop.
- [ ] **Step 2:** Build Android : `scripts/android-build.sh --abi arm64-v8a` (ou le job `android` de la CI si `kotlinc` est absent en local) → APK produit, et `aapt2 dump xmltree` montre le service.
- [ ] **Step 3:** Sur téléphone : lancer un album, éteindre l'écran 2 minutes, rallumer. Tous les titres doivent être téléchargés, et la notification doit avoir disparu.
- [ ] **Step 4:** Commit `feat(android): téléchargements en arrière-plan (service en premier plan)`.

---

## Étape 2 : Subsonic

### Task 8: Client Subsonic / OpenSubsonic

**Files:**
- Create: `crates/infrastructure/src/remote/mod.rs`, `crates/infrastructure/src/remote/subsonic.rs`, `crates/infrastructure/tests/fixtures/subsonic/{ping_ok,ping_auth_failed,artists,artist,album,search3}.json`
- Modify: `crates/infrastructure/Cargo.toml` (`ureq = { version = "2", default-features = false, features = ["tls", "json"] }`, `md-5 = "0.10"`, `rand = "0.8"`), `crates/infrastructure/src/lib.rs`
- Test: `crates/infrastructure/tests/subsonic.rs`

**Interfaces:**
- Consumes : `MusicSourcePort` (tâche 5) et les entités (tâche 1).
- Produces :
  - `SubsonicClient::new(source: &Source, password: String) -> Self`, qui implémente `MusicSourcePort`.
  - `pub fn token(password: &str, salt: &str) -> String` : `md5(password + salt)` en hexadécimal minuscule.
  - `fn endpoint(base: &str, method: &str) -> String` : retire les `/` finaux de `base`, puis ajoute `/rest/{method}.view`.
  - Paramètres communs : `u`, `t`, `s` (sel aléatoire de 12 caractères hexadécimaux, nouveau à chaque requête), `v=1.16.1`, `c=listeningUnicorns`, `f=json`.
  - Correspondance des méthodes :
    - `ping` → `ping` ;
    - `artists` → `getArtists` (à plat sur les `index[].artist[]`) ;
    - `artist_albums` → `getArtist` ;
    - `album_tracks` → `getAlbum` ;
    - `search` → `search3` (`artistCount=20&albumCount=20&songCount=50`) ;
    - `cover` → `getCoverArt?id=&size=` ;
    - `download` → `download?id=` (le fichier original, par morceaux de 64 Kio).
  - Les tailles et le total viennent de `Content-Length` quand il est présent.
  - Erreurs :
    - erreur de transport → `Unreachable(court)` ;
    - HTTP 401/403, ou `subsonic-response.status == "failed"` avec `error.code` 40, 41, 44 ou 50 → `Auth` ;
    - code 70 → `NotFound` ;
    - autre code → `Server(message)` ;
    - un `Display` ne contient jamais `t=`, `s=` ni le mot de passe.

- [ ] **Step 1:** Écrire les tests :
  - `token_matches_reference_vector` : `token("sesame", "c19b2d") == "26719a1196d2a940705a59634eb18eab"`, le vecteur de la doc Subsonic ;
  - `endpoint_handles_subpath_and_trailing_slash` (Review Focus 1) : `endpoint("https://h/navidrome/", "ping") == "https://h/navidrome/rest/ping.view"` ;
  - `parse_artists_fixture` (le nombre d'artistes, et le nom du premier) ;
  - `parse_album_fixture` (les titres, `track`, `duration`, `suffix`, `size`) ;
  - `failed_status_in_200_is_auth_error` (Review Focus 2, fixture `ping_auth_failed`) ;
  - `download_streams_body_and_reports_progress` : serveur local `std::net::TcpListener` sur un port éphémère, dans un thread, qui sert 200 Kio avec `Content-Length` ; vérifier les octets reçus et que le dernier progrès vaut `(204800, Some(204800))` ;
  - `progress_false_cancels_download`.

  Les fonctions d'analyse (`parse_artists(&str)`, etc.) sont `pub(crate)` et exposées aux tests par `#[doc(hidden)] pub mod testing`.
- [ ] **Step 2:** `cargo test -p infrastructure --test subsonic` → FAIL.
- [ ] **Step 3:** Implémenter.
- [ ] **Step 4:** PASS.
- [ ] **Step 5:** Commit `feat(subsonic): client Subsonic/OpenSubsonic`.

### Task 9: Stockage des sources et des secrets

**Files:**
- Create: `crates/infrastructure/src/persistence/source_store.rs`
- Test: module `tests` du fichier

**Interfaces:**
- Produces : `SourceStore::load(dir: PathBuf) -> Self`, où `dir` est le dossier de configuration de l'app.
  - `sources(&self) -> &[Source]`.
  - `add(&mut self, s: Source, secret: &str) -> Result<(), DomainError>`.
  - `update(&mut self, s: Source, secret: Option<&str>) -> Result<(), DomainError>`.
  - `remove(&mut self, id: &SourceId) -> Result<(), DomainError>` : supprime aussi le secret.
  - `secret(&self, id: &SourceId) -> Option<String>`.
  - Fichiers : `sources.json` (sans secret), et `secrets/<uuid>` écrit en droits 0600 sous Unix (`OpenOptions` + `mode(0o600)`), avec le dossier `secrets` en 0700.

- [ ] **Step 1:** Écrire les tests :
  - `add_then_reload_keeps_sources` ;
  - `secret_never_written_to_sources_json` (assert que le JSON ne contient pas le mot de passe) ;
  - `secret_file_is_0600` (`#[cfg(unix)]`) ;
  - `remove_deletes_secret`.
- [ ] **Step 2:** FAIL. **Step 3:** Implémenter. **Step 4:** PASS.
- [ ] **Step 5:** Commit `feat(infra): stockage des sources et des secrets`.

### Task 10: Réglages › Sources

**Files:**
- Create: `crates/app/src/ui/sources.rs`
- Modify: `crates/app/src/ui/settings.rs`, `crates/app/src/state.rs`, `crates/app/src/lib.rs` (scènes)
- Test: `crates/app/src/tests.rs`

**Interfaces:**
- Consumes : `SourceStore` (tâche 9), `SubsonicClient` (tâche 8), `DownloadIndex::paths_of_source` (tâche 4), `App::delete_download` (tâche 6).
- Produces :
  - `App.sources: SourceStore`.
  - `App.source_form: Option<SourceForm>`, où `SourceForm { editing: Option<SourceId>, name, url, user, password: TextEdit, testing: bool, result: Option<Result<(), String>> }`.
  - `App::client(&self, id: &SourceId) -> Option<Arc<dyn MusicSourcePort>>`.
  - `Msg::SourceTested(Result<(), String>)`.
  - Clés de l'UI :
    - `settings/sources` (la section) et `sources/add` ;
    - `sources/form/{name,url,user,password,test,save,cancel}` ;
    - `sources/row/{id}`, `sources/browse/{id}` et `sources/delete/{id}`.
  - Textes :
    - avertissement sous l'URL quand elle commence par `http://` : « Connexion non chiffrée : le mot de passe circule en clair sur le réseau. » ;
    - « Tester » affiche « Connexion réussie » ou le message de `SourceError`.
  - Suppression : la boîte « Supprimer aussi les {n} fichiers téléchargés ? » propose « Supprimer les fichiers », « Garder les fichiers » et « Annuler ». Si on garde les fichiers, ils restent dans la bibliothèque et leurs entrées d'index sont retirées.
  - Le champ mot de passe est masqué, et il n'est jamais prérempli en édition. Laisser le champ vide garde l'ancien mot de passe.
  - Bouton `settings/offline-folder` « Ouvrir le dossier hors ligne », qui fait `tx.open_url("file://…")` sur desktop et n'est pas affiché sur Android.
  - Scène `--snap` : `sources`.

- [ ] **Step 1:** Écrire les tests :
  - `add_source_form_validates_url` : refuse une URL vide ou sans `http(s)://`, avec le message « Adresse invalide » ;
  - `http_url_shows_cleartext_warning` ;
  - `saved_source_appears_in_settings` : `tap("sources/add")`, remplir, puis `tap("sources/form/save")`, et vérifier que `find("sources/row/…")` renvoie `Some`.

  Le store pointe sur un dossier temporaire. Pour cela, `App::new_with_config_dir(PathBuf)` est réservé aux tests, et `App::new` délègue à cette fonction.
- [ ] **Step 2:** FAIL. **Step 3:** Implémenter. **Step 4:** PASS, puis capture de la scène `sources` à `390x844` et `1120x760`.
- [ ] **Step 5:** Commit `feat(app): réglages des sources (Subsonic)`.

### Task 11: Parcourir un serveur et télécharger

**Files:**
- Modify: `crates/app/src/state.rs` (`View`), `crates/app/src/ui/sources.rs`, `crates/app/src/ui/library.rs` (bouton « Serveurs » en tête de la vue Albums), `crates/app/src/lib.rs` (scène)
- Test: `crates/app/src/tests.rs`, avec un `FakeSource` (réutiliser l'idée de la tâche 5 dans un module de test de l'app)

**Interfaces:**
- Consumes : `App::client` (tâche 10), `DownloadUseCase::enqueue` (tâche 5), `offline_path::track_path` (tâche 5), `DownloadIndex::contains_ref` (tâche 4).
- Produces :
  - Les vues `View::Remote(SourceId)` (artistes et recherche), `View::RemoteArtist(SourceId, RemoteRef)` et `View::RemoteAlbum(SourceId, RemoteRef)`. Ce ne sont pas des racines : le bouton retour suit `history`.
  - `App.remote: RemoteState { loading: bool, error: Option<String>, artists: Vec<RemoteArtist>, albums: Vec<RemoteAlbum>, tracks: Vec<RemoteTrack>, query: TextEdit }`, rempli par `Msg::Remote(...)` depuis un thread.
  - `App::download_tracks(&mut self, source: SourceId, tracks: Vec<RemoteTrack>)` : ignore les titres déjà présents dans l'index, calcule `track_path`, puis appelle `enqueue`.
  - Le bouton « Tout télécharger » d'un artiste charge d'abord ses albums et leurs titres dans un thread, puis met tout en file.
  - Clés de l'UI :
    - `remote/artist/{item}`, `remote/album/{item}` et `remote/track/{item}` ;
    - `remote/download/album/{item}`, `remote/download/artist/{item}` et `remote/download/track/{item}` ;
    - `remote/badge/{item}` (« Téléchargé ») ;
    - `remote/delete/track/{item}` et `remote/delete/album/{item}`, visibles quand le titre ou l'album est téléchargé : ils appellent `App::delete_download` pour chaque chemin, après confirmation « Supprimer {n} titres téléchargés ? ».
  - Erreur réseau : message et bouton `remote/retry`.
  - Pochettes : `cover()` passe par le même chemin que les pochettes locales (`ImageCache::load_scaled`, taille 320).
  - Scène `--snap` : `browse`, avec un faux client.

- [ ] **Step 1:** Écrire les tests :
  - `browse_lists_artists_then_albums_then_tracks` (taps successifs) ;
  - `download_album_enqueues_only_missing_tracks` : 3 titres, dont 1 déjà dans l'index → 2 `Queued` ;
  - `delete_downloaded_album_removes_files_and_badges` ;
  - `downloaded_track_shows_badge` ;
  - `network_error_shows_retry`.
- [ ] **Step 2:** FAIL. **Step 3:** Implémenter. **Step 4:** PASS, puis captures `browse` à `390x844` et `1120x760`.
- [ ] **Step 5:** Vérification de bout en bout avec un vrai Navidrome :

  ```
  docker run -d -p 4533:4533 -v $PWD/demo:/music:ro deluan/navidrome
  ```

  Créer l'admin, ajouter la source `http://localhost:4533`, télécharger un album, couper le réseau, puis le lire. Supprimer un titre depuis l'app et vérifier qu'il disparaît du disque et de la bibliothèque.
- [ ] **Step 6:** Commit `feat(app): parcours d'un serveur et téléchargement hors ligne`.

### Task 12: README et captures

**Files:** `README.md`, `docs/screenshots/`

- [ ] **Step 1:** Ajouter au README une section « Sources et hors ligne » : serveurs pris en charge (Navidrome, Gonic, Airsonic, Ampache…), emplacement du dossier géré par plateforme, comportement sur Android (notification), et ce qui n'est pas pris en charge (YouTube, Spotify) en une phrase.
- [ ] **Step 2:** Captures `sources` et `browse` dans `docs/screenshots/`.
- [ ] **Step 3:** Commit `docs: sources distantes et hors ligne`.
