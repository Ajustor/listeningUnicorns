# Cast des titres en streaming — plan d'implémentation

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Diffuser les titres Subsonic et Bandcamp vers la licorne et les Chromecast, le téléphone relayant le fichier du cache de streaming.

**Architecture:** Le lecteur joue déjà un titre distant prêt par `audio.play(<fichier du cache>)` ; pendant un cast, `RemoteAudio` publie ce fichier. Le serveur de cast apprend à servir un fichier encore en téléchargement (taille complète annoncée, attente bornée des octets, réponse coupée si le téléchargement échoue) et une pochette récupérée à la demande. L'app retire ses refus, démarre le cast sur le fichier du cache et sait reprendre un titre distant au retour.

**Tech Stack:** Rust (workspace domain / application / infrastructure / app), tiny_http 0.12, ureq 2.

**Spec:** `docs/superpowers/specs/2026-12-14-cast-streaming-design.md`

## Global Constraints

- Aucune URL de source, aucun jeton, cookie ni identifiant n'est envoyé à l'appareil ni n'apparaît dans un log, un toast ou une erreur ; l'appareil ne voit que `/media/<token>` et `/cover/<token>`.
- Jamais un titre tronqué servi comme complet : un téléchargement qui échoue en route ferme la connexion avant la fin de la réponse.
- Attente des octets bornée à 30 s sans progrès (`CAST_IDLE_LIMIT = Duration::from_secs(30)`).
- Seul un chemin `Ready` (`<clé>.<ext>`) est publié ; `<clé>.part` jamais.
- Ne jamais passer rustfmt sur `crates/app/src/state.rs`, `crates/app/src/update.rs`, `crates/app/src/ui/update.rs`, `crates/application/src/usecases/player_usecase.rs`, ni `cargo fmt` / rustfmt sur un `lib.rs` qui les atteint. Les autres fichiers modifiés : `rustfmt --edition 2024 <fichier>` un par un.
- Tests sans le vrai `~/.config` / `~/.cache` : commande de test
  `T=/tmp/claude-1000/s/901919524709/scratchpad/testhome; HOME=$T XDG_CONFIG_HOME=$T/.config XDG_DATA_HOME=$T/.local/share XDG_CACHE_HOME=$T/.cache CARGO_HOME=/home/alexandre/.cargo RUSTUP_HOME=/home/alexandre/.rustup rtk proxy cargo test -q --workspace`
- Clippy propre : `CARGO_HOME=/home/alexandre/.cargo rtk proxy cargo clippy -q --workspace --all-targets -- -D warnings`
- Commits sous l'identité git configurée, messages en français dans le style du dépôt (`feat(cast): …`), **sans aucune mention d'IA** (pas de Co-Authored-By, pas de Claude-Session). Ne jamais ajouter `.claude/`, `CLAUDE.md`, `.remember/`, `.superpowers/`. Pas de push, pas de merge.
- Textes visibles en français, comme l'existant.

## Review Focus

1. Coupure réseau pendant qu'un titre en streaming est diffusé : l'appareil reçoit une erreur (pas un titre tronqué), le titre est traité comme un titre non lu, la suite continue — test `failed_download_cuts_the_response` (Task 2).
2. Saut loin dans un titre encore en téléchargement pendant le cast : plafonné à ce qui est reçu, comme sur le téléphone — test `received_share_follows_the_published_file` (Task 3).
3. Cast lancé alors que le titre en streaming courant se charge encore : il part sur l'appareil une fois prêt, jamais sur le haut-parleur du téléphone — test `cast_while_a_streamed_track_loads_plays_it_on_the_device` (Task 5).
4. Pause longue sur l'appareil puis modification de la file : le fichier partagé n'est pas effacé du cache — test `shared_files_are_not_evicted` (Task 1).
5. Retour « Cet appareil » sur un titre en streaming : reprise ici à la même position, pause gardée — tests `resume_here_*` (Task 4) et `cast_back_resumes_a_streamed_track_here` (Task 5).

---

### Task 1: Cache de streaming — attente bornée et fichiers partagés

**Files:**
- Create: `crates/infrastructure/src/cast/growing.rs`
- Modify: `crates/infrastructure/src/cast/mod.rs` (déclarer `pub mod growing;`)
- Modify: `crates/infrastructure/src/remote/stream_cache.rs` (`GrowingReader`, `evict`, impl du trait)

**Interfaces:**
- Produces, dans `crates/infrastructure/src/cast/growing.rs` :
  ```rust
  pub const CAST_IDLE_LIMIT: Duration = Duration::from_secs(30);
  pub trait ReadSeek: Read + Seek + Send {}
  impl<T: Read + Seek + Send> ReadSeek for T {}
  /// Fichiers du cache de streaming vus par le serveur de cast.
  pub trait GrowingMedia: Send + Sync {
      /// Lecteur de `path` s'il se télécharge encore, avec sa taille entière si connue ;
      /// `None` : fichier ordinaire (complet ou hors cache).
      fn open_growing(&self, path: &Path) -> Option<(Box<dyn ReadSeek>, Option<u64>)>;
      /// Part reçue de `path` (voir `StreamCache::received_share`).
      fn received_share(&self, path: &Path) -> Option<f64>;
      /// Les fichiers partagés : jamais effacés du cache tant qu'ils le sont.
      fn keep_shared(&self, paths: Vec<PathBuf>);
  }
  ```
- Produces, dans `stream_cache.rs` : `GrowingReader::with_idle_limit(self, limit: Duration) -> Self` ; `StreamCache::set_shared(&self, paths: Vec<PathBuf>)` ; `impl GrowingMedia for StreamCache` (`open_growing` = `open_reader(path)?.with_idle_limit(CAST_IDLE_LIMIT)` boxé avec `byte_len()`).

- [ ] **Step 1: Tests (module tests de `stream_cache.rs`, avec la fausse source déjà présente)**
  - `idle_limit_times_out_without_bytes` : lecteur avec `with_idle_limit(Duration::from_millis(200))`, aucune donnée envoyée → `read` renvoie `Err` de genre `ErrorKind::TimedOut` en moins de 2 s.
  - `idle_limit_resets_on_progress` : limite 300 ms, envoyer un bloc toutes les 150 ms pendant 1 s → aucune erreur, tous les octets lus.
  - `no_idle_limit_by_default` : sans limite, une lecture attend 500 ms puis reçoit les octets envoyés (comportement actuel conservé).
  - `shared_files_are_not_evicted` : cache plafonné bas, un fichier complet qui n'est ni courant ni suivant, `set_shared(vec![ce fichier])`, puis un nouveau téléchargement qui dépasse le plafond → le fichier partagé existe toujours ; après `set_shared(vec![])` et un nouveau dépassement il est effacé.
- [ ] **Step 2: Lancer, vérifier l'échec** (fonctions absentes).
- [ ] **Step 3: Implémenter.** Attente : `wait_until` / `wait_total` passent à `changed.wait_timeout` quand une limite est posée ; le délai repart à chaque progrès de `received` ; texte d'erreur fixe « aucun octet reçu ». `set_shared` garde les clés (`file_stem`) dans l'état ; `evict` les exclut comme `downloads` et `wanted`.
- [ ] **Step 4: Lancer les tests de l'infrastructure, tout passe.**
- [ ] **Step 5: Commit** `feat(streaming): attente bornée du lecteur et fichiers partagés gardés dans le cache`

### Task 2: Serveur de cast — fichiers en croissance et pochettes à la demande

**Files:**
- Modify: `crates/infrastructure/src/cast/server.rs`

**Interfaces:**
- Consumes: `GrowingMedia`, `ReadSeek` (Task 1).
- Produces :
  ```rust
  pub type CoverFetch = Arc<dyn Fn() -> Option<Vec<u8>> + Send + Sync>;
  pub enum SharedCover { File(PathBuf), Fetch(CoverFetch) }
  impl MediaShare {
      pub fn with_growing(growing: Arc<dyn GrowingMedia>) -> Self;
      pub fn share(&self, path: PathBuf, cover: Option<SharedCover>) -> String; // signature changée
      pub fn received_share(&self, path: &Path) -> Option<f64>; // None sans GrowingMedia
  }
  ```
  `MediaShare` appelle `growing.keep_shared(<chemins partagés>)` après chaque `share`, `remove`, `clear`.

- [ ] **Step 1: Vérification préalable (test gardé) `reader_error_cuts_the_response`.** Servir avec tiny_http un corps dont le lecteur renvoie `Err` après 1 000 octets, avec `Content-Length: 4000`, puis sans longueur. Côté client `ureq::get(..).call()?.into_reader().read_to_end(..)` doit renvoyer `Err` dans les deux cas. Si tiny_http termine proprement la réponse, écrire la réponse à la main par `Request::into_writer()` (statut, en-têtes, corps) et laisser tomber le flux à l'erreur.
- [ ] **Step 2: Tests (module tests de `server.rs`, avec un faux `GrowingMedia` dont le lecteur est alimenté à la main)**
  - `growing_file_is_served_whole_with_its_full_length` : taille 4 000 connue, 1 000 octets présents puis le reste 200 ms après → `Content-Length: 4000`, `Accept-Ranges: bytes`, corps identique.
  - `range_past_received_waits_for_bytes` : `Range: bytes=3000-` alors que 1 000 octets sont reçus → 206, `Content-Range: bytes 3000-3999/4000`, les 1 000 bons octets.
  - `unknown_length_is_streamed_without_ranges` : taille `None`, `Range: bytes=10-` → 200, pas de `Content-Length` ni d'`Accept-Ranges`, corps entier.
  - `failed_download_cuts_the_response` : lecteur qui échoue après 1 000 octets sur 4 000 → le client obtient une erreur à la lecture du corps.
  - `lazy_cover_is_fetched_on_request` : `SharedCover::Fetch` rendant un PNG → `/cover/<token>` 200, `Content-Type: image/png`, mêmes octets ; la fonction n'est appelée qu'à la requête.
  - `lazy_cover_missing_is_404` : la fonction rend `None` → 404.
  - `shared_paths_are_kept` : `share` ×3 puis `remove` → `keep_shared` reçu en dernier avec exactement les chemins encore partagés.
  - Les tests existants passent `Some(SharedCover::File(..))` là où ils passaient `Some(PathBuf)`.
- [ ] **Step 3: Lancer, vérifier l'échec.**
- [ ] **Step 4: Implémenter.** Route `/media/` : `open_growing` d'abord, sinon `serve_file` actuel. Taille connue : même logique de `Range` que `serve_file` (`parse_range`), `seek` du lecteur puis `take(count)`. Taille inconnue : 200 sans longueur, `Range` ignorée. Type MIME par extension (`mime(path)`). Route `/cover/` : `File` comme aujourd'hui, `Fetch` appelé dans le fil de la requête, type d'après les premiers octets (JPEG `FF D8`, PNG `89 50 4E 47`, WebP `RIFF....WEBP`), sinon 404.
- [ ] **Step 5: Tests de l'infrastructure verts, clippy propre.**
- [ ] **Step 6: Commit** `feat(cast): serveur capable de servir un titre en cours de téléchargement et une pochette à la demande`

### Task 3: Sortie cast — part reçue du titre publié

**Files:**
- Modify: `crates/application/src/cast/remote_audio.rs`
- Test: `crates/application/tests/cast_remote.rs`

**Interfaces:**
- Produces : `MediaPublisher::received_share(&self, path: &Path) -> Option<f64>` (défaut `None`) ; `impl AudioPort for RemoteAudio` : `received_share()` = celle du publieur pour le chemin du morceau en cours (le dernier `play`).

- [ ] **Step 1: Test `received_share_follows_the_published_file`** : un faux publieur qui rend `Some(0.25)` pour `a.mp3` et `None` sinon ; `play("a.mp3")` → `received_share() == Some(0.25)` ; `play("b.mp3")` → `None` ; avant tout `play` → `None`.
- [ ] **Step 2: Échec constaté, Step 3: implémenter, Step 4: tests `application` verts.**
- [ ] **Step 5: Commit** `feat(cast): la sortie cast rapporte la part reçue du titre diffusé`

### Task 4: Lecteur — fichier courant et reprise ici

**Files:**
- Modify: `crates/application/src/usecases/player_usecase.rs` (à la main, jamais rustfmt)
- Test: `crates/application/tests/player.rs` (faux résolveur existant)

**Interfaces:**
- Produces :
  - `PlayerUseCase::current_file(&mut self) -> Option<PathBuf>` : titre local → son chemin ; titre distant → le chemin `Ready` du résolveur, sinon `None` ; rien de courant ou arrêté → `None`.
  - `PlayerUseCase::resume_here(&mut self, position: Duration, paused: bool) -> Result<(), DomainError>` : rejoue le titre courant sur la sortie actuelle à `position`, en pause si `paused`. Arrêté : rien. Local : `play(path, position)`. Distant prêt : `play` à 0 puis `seek(position)` (plafonné par `seek_target`). Distant en attente : `loading = true`, statut `Paused` si `paused` sinon `Playing`, position gardée dans un nouveau champ `resume_at: Option<Duration>` que `start_loaded` applique (`seek`) une fois le titre prêt, puis efface. Échec : `skip_failed`.

- [ ] **Step 1: Tests**
  - `current_file_of_a_ready_remote_track_is_its_cache_file`, `current_file_of_a_loading_remote_track_is_none`, `current_file_of_a_local_track_is_its_path`.
  - `resume_here_replays_a_local_track_at_position_paused` : faux audio reçoit `play(path, 42 s)` puis `pause` ; statut `Paused`.
  - `resume_here_on_a_ready_remote_track_seeks_within_received` : part reçue 0,5 d'un titre de 200 s, `resume_here(150 s, false)` → position plafonnée comme `seek_target` l'exige, statut `Playing`.
  - `resume_here_on_a_loading_remote_track_seeks_once_ready` : résolveur `Pending`, `resume_here(30 s, false)` → `loading` ; résolveur passe `Ready`, `tick` → `play` à 0 puis position 30 s.
  - `resume_here_paused_while_loading_waits_for_play` : `Pending`, `resume_here(30 s, true)` → statut `Paused`, rien joué au `tick` même prêt ; `toggle_play_pause` → joue et position 30 s.
- [ ] **Step 2: Échec constaté, Step 3: implémenter, Step 4: tests `application` verts.**
- [ ] **Step 5: Commit** `feat(lecteur): fichier courant et reprise ici d'un titre en streaming`

### Task 5: App — cast des titres en streaming

**Files:**
- Modify: `crates/app/src/cast/mod.rs` (contexte, `LibraryInfo`, `SharePublisher`, démarrage du cast ~l.544-556, `back_to_local` ~l.812-840)
- Modify: `crates/app/src/state.rs` (à la main, jamais rustfmt) : retirer le refus de `cast_to` (~l.1546-1561) et `refused_while_casting` (~l.1397-1405) avec ses appels
- Test: `crates/app/src/tests.rs` (remplacer `remote_tracks_are_refused_while_casting`), tests de `cast/mod.rs`

**Interfaces:**
- Consumes : `MediaShare::with_growing`, `SharedCover`, `CoverFetch` (Task 2) ; `GrowingMedia` (Task 1) ; `MediaPublisher::received_share` (Task 3) ; `current_file`, `resume_here` (Task 4).
- Produces, dans `CastContext` :
  - `growing: Option<Arc<dyn GrowingMedia>>` (`Some(services().stream_cache.clone())` dans `CastHub::start`, `None` ou un faux dans les tests) ;
  - `streamed: StreamedLookup` avec `pub type StreamedLookup = Arc<dyn Fn(&Path) -> Option<Track> + Send + Sync>` : le titre distant dont `cache_key(remote) == path.file_stem()` dans `services().remote_tracks` ;
  - `remote_cover: RemoteCoverSource` avec `pub type RemoteCoverSource = Arc<dyn Fn(&Track) -> Option<Vec<u8>> + Send + Sync>` : la pochette déjà tenue par `session` pour ce titre, sinon `client.cover(&cover, 320)` via `remote_covers` et `stream_cache.client(source)`.

- [ ] **Step 1: Tests**
  - `library_info_finds_a_streamed_track_by_its_cache_file`.
  - `streamed_track_is_published_with_a_lazy_cover` : publier un fichier du cache → URL de pochette présente ; `remote_cover` appelé seulement au GET de `/cover/…`.
  - `cast_to_accepts_a_queue_with_streamed_tracks` (remplace `remote_tracks_are_refused_while_casting`) : plus de toast « Cast des titres en streaming : bientôt », le cast démarre.
  - `enqueue_streamed_while_casting_is_accepted`.
  - `cast_while_a_streamed_track_loads_plays_it_on_the_device` : titre distant en chargement au démarrage du cast → rien publié ni joué localement ; une fois prêt, le faux appareil reçoit le média.
  - `cast_back_resumes_a_streamed_track_here` : retour « Cet appareil » pendant un titre distant prêt → le lecteur local rejoue le fichier du cache à la position, pause gardée.
- [ ] **Step 2: Échec constaté.**
- [ ] **Step 3: Implémenter.** `LibraryInfo` : dépôt d'abord, puis `streamed`. `SharePublisher::publish` : si `streamed(path)` → `SharedCover::Fetch` qui appelle `remote_cover`, sinon `write_cover` comme aujourd'hui ; `received_share` délègue à `MediaShare`. Démarrage du cast : `p.current_file()` remplace le filtre `remote.is_none()`. `back_to_local` : `p.resume_here(position, paused || status == Paused)` remplace `local.play` et la reprise à la main ; la remarque « A server's title is never cast » disparaît.
- [ ] **Step 4: Toute la suite verte, clippy propre, APK construit** : `ANDROID_HOME=~/Android/Sdk PATH=/tmp/claude-1000/s/901919524709/scratchpad/bin:/tmp/claude-1000/s/901919524709/scratchpad/kotlin/kotlinc/bin:$PATH bash scripts/android-build.sh`
- [ ] **Step 5: Commit** `feat(cast): diffusion des titres en streaming Subsonic et Bandcamp`
