# Cast entre appareils listeningUnicorns — plan d'implémentation

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Diffuser la lecture vers un autre listeningUnicorns du réseau local.
L'émetteur devient la télécommande, et un appareil inconnu doit être accepté
une fois.

**Architecture:**
- **Protocole :** des types sérialisables dans `domain`. Les ports
  `CastClientPort` et `CastReceiverPort` sont dans `application`, avec la
  sortie distante `RemoteAudio`, la sortie commutable `SwitchableAudio` et la
  lecture d'un titre externe dans `PlayerUseCase`.
- **Réseau :** dans `infrastructure`, un serveur HTTP (`tiny_http`), un client
  (`ureq`), la découverte mDNS (`mdns-sd`), et les fichiers d'identité et
  d'accords.
- **Interface :** dans `app`, l'intégration avec la feuille « Diffuser sur… »,
  la feuille d'accord, le bandeau du récepteur et les appareils autorisés. La
  partie Android (verrou multicast et nom de l'appareil) est en Kotlin.

**Tech Stack:** Rust, serde, `tiny_http` 0.12, `mdns-sd` 0.22, `ureq` 2,
rodio, Rune ; Kotlin sans Gradle.

**Spec:** `docs/superpowers/specs/2026-12-11-cast-entre-appareils-design.md`

## Global Constraints

- **Service mDNS :** `_listeningunicorns._tcp.local.`, TXT `id`, `name` et
  `proto=1`. Un appareil dont le `proto` diffère est listé, grisé (« mise à
  jour nécessaire ») ; un appareil n'est jamais listé chez lui-même.
- **Routes du récepteur :**
  - `POST /pair`, `POST /cast`, `POST /control`, `GET /status` ;
  - toutes, sauf `/pair`, exigent `Authorization: Bearer <token>`, sinon
    `401`.
- **Routes de l'émetteur :** `GET /media/<jeton>` et `GET /cover/<jeton>`.
  - Elles prennent en charge `Range`, et répondent `206` avec
    `Content-Range`.
  - Les jetons font 128 bits et sont tirés au hasard. Au plus deux médias sont
    servis : le courant et le suivant.
- **Délais :**
  - réponse de `/pair` : 60 s au plus ;
  - `/status` est demandé toutes les secondes ;
  - après 3 échecs, l'émetteur revient en local, en pause.
- **Fichiers dans le dossier de configuration :** `device.json` (`{id, name}`),
  `cast-trusted.json` (récepteur), `cast-paired.json` (émetteur).
- **Messages :**
  - « Connexion perdue avec <nom> » ;
  - « <nom> diffuse maintenant un autre appareil » ;
  - « En attente d'acceptation sur <nom>… » ;
  - « Diffusé depuis <nom> » ;
  - « Aucun appareil trouvé — l'app doit être ouverte sur l'autre appareil,
    sur le même Wi-Fi » ;
  - « Accepter « <nom> » ? ».
- **Morceaux distants :** un titre Subsonic non téléchargé n'est pas diffusé.
  Il est sauté avec le message « <titre> n'est pas sur cet appareil : sauté ».
- **Commits :** sous l'identité git de l'utilisateur, sans aucune attribution
  IA. Les tests n'écrivent jamais dans le vrai `~/.config`.

## Review Focus

1. **Récepteur coupé en pleine diffusion** (app fermée, Wi-Fi perdu) :
   l'émetteur revient en local, en pause, après 3 échecs de `/status`, avec
   un message. Testé en tâche 4.
2. **Deux émetteurs sur un même récepteur :** le premier voit un `track_url`
   qui n'est plus le sien, et revient en local, en pause, avec un message.
   Testé en tâche 4.
3. **Requête sans jeton ou avec un mauvais jeton :** `401`, et rien n'est
   joué. Testé en tâche 2.
4. **Demande d'accord alors que personne ne répond sur le récepteur :** `403`
   après 60 s, et l'émetteur affiche le motif. Testé en tâche 2 (délai
   injectable) et en tâche 6.
5. **Déplacement dans le morceau sur le récepteur :** il demande une plage
   `Range` au milieu du fichier ; l'émetteur répond `206` avec les bons
   octets. Testé en tâche 2.

---

### Task 1: Protocole, identité et accords

**Files:**
- Create: `crates/domain/src/entities/cast.rs`, à déclarer dans `entities/mod.rs`
- Create: `crates/infrastructure/src/persistence/cast_store.rs`

**Interfaces — Produces:**
- Dans `domain::entities::cast`, tous en `Serialize`/`Deserialize`, `Clone`,
  `Debug` et `PartialEq` :
  - `CastDevice { id: String, name: String, host: String, port: u16, proto: u32 }` ;
  - `PairRequest { id: String, name: String }` et `PairReply { token: String }` ;
  - `CastMedia { url: String, next_url: Option<String>, title: String, artist: String, album: String, duration_ms: u64, position_ms: u64, playing: bool, cover_url: Option<String> }` ;
  - `CastControl { action: ControlAction, value: Option<f64> }`, avec
    `enum ControlAction { Play, Pause, Seek, Stop, Volume }` sérialisé en
    minuscules ;
  - `CastStatus { state: CastState, position_ms: u64, volume: f32, track_url: Option<String>, error: Option<String> }`,
    avec `enum CastState { Loading, Playing, Paused, Ended, Stopped, Error }`
    en minuscules ;
  - `pub const CAST_PROTO: u32 = 1;`
- Dans `infrastructure::persistence::cast_store` :
  - `DeviceIdentity::load_or_create(dir: &Path, default_name: &str) -> DeviceIdentity { pub id: String, pub name: String }`
    crée `device.json` avec un UUID v4 au premier appel ;
  - `TrustStore::load(path: PathBuf) -> TrustStore`, avec
    `get(&self, id) -> Option<&TrustedDevice>`,
    `insert(&mut self, id, name, token)`, `remove(&mut self, id)`,
    `list(&self) -> Vec<TrustedDevice { id, name, token }>` et
    `save(&self) -> io::Result<()>` (atomique : fichier temporaire puis
    renommage). Le même type sert à `cast-trusted.json` et à
    `cast-paired.json`.

- [ ] **Tests :**
  - `control_action_serializes_lowercase` : `ControlAction::Seek` donne
    `"seek"` ;
  - `identity_is_created_once_and_kept` : deux appels donnent le même `id`,
    avec le nom par défaut au premier ;
  - `trust_store_round_trips_and_removes` ;
  - `garbage_trust_file_is_empty`.
- [ ] Implémenter, puis `cargo test -p domain -p infrastructure`.
- [ ] Commit `feat(cast): protocole, identité et accords`.

### Task 2: Serveur HTTP

**Files:**
- Create: `crates/infrastructure/src/cast/mod.rs` et `crates/infrastructure/src/cast/server.rs`
- Modify: `crates/infrastructure/Cargo.toml` (`tiny_http = "0.12"`)
- Modify: `crates/application/src/ports/` : ajouter `cast_port.rs`

**Interfaces — Produces:**
- `application::ports::cast_port::CastReceiverPort: Send + Sync`, appelé pour
  chaque requête authentifiée ou d'accord :
  - `fn pair(&self, req: PairRequest) -> Result<PairReply, String>`. Il peut
    bloquer jusqu'à 60 s, et `Err` donne `403` avec le motif ;
  - `fn authorized(&self, token: &str) -> bool` ;
  - `fn cast(&self, media: CastMedia)` ;
  - `fn control(&self, c: CastControl)` ;
  - `fn status(&self) -> CastStatus`.
- `infrastructure::cast::server::MediaShare` (`Clone`, `Send + Sync`) :
  - `share(&self, path: PathBuf) -> String` ajoute un média et renvoie le
    jeton ; partager un troisième média retire le plus ancien ;
  - `clear(&self)`.
- `CastServer::start(receiver: Arc<dyn CastReceiverPort>, media: MediaShare) -> io::Result<CastServer>` :
  - écoute sur `0.0.0.0:0` ;
  - `port(&self) -> u16` ;
  - un fil par requête, pour qu'un `/pair` en attente ne bloque pas les
    autres.
- Réponses :
  - JSON avec `Content-Type: application/json` ;
  - les médias avec le type MIME selon l'extension (`audio/mpeg`, `audio/flac`,
    `audio/ogg`, `audio/mp4`, `audio/wav`, sinon `application/octet-stream`) ;
  - `Accept-Ranges: bytes`.

- [ ] **Tests**, avec un serveur réel sur la boucle locale, interrogé par
  `ureq`, et un faux récepteur :
  - `unauthorized_requests_get_401` : `/status` sans en-tête, puis avec un
    mauvais jeton : `401`, et `cast` n'est jamais appelé ;
  - `pair_refusal_is_403_with_reason` ;
  - `range_request_returns_the_asked_bytes` : un fichier de 1000 octets et
    `Range: bytes=100-199` donnent `206`, 100 octets identiques au fichier,
    et `Content-Range: bytes 100-199/1000` ;
  - `unknown_media_token_is_404` ;
  - `only_two_media_are_shared` : le premier jeton donne `404` après deux
    autres partages.
- [ ] Implémenter, puis `cargo test -p infrastructure cast`.
- [ ] Commit `feat(cast): serveur HTTP (récepteur et médias)`.

### Task 3: Client HTTP et découverte

**Files:**
- Create: `crates/infrastructure/src/cast/client.rs` et `crates/infrastructure/src/cast/discovery.rs`
- Modify: `crates/infrastructure/Cargo.toml` (`mdns-sd = "0.22"`)
- Modify: `crates/application/src/ports/cast_port.rs`

**Interfaces — Produces:**
- `application::ports::cast_port::CastClientPort: Send + Sync`, chaque
  méthode avec `Err(String)` sur un échec réseau :
  - `fn cast(&self, media: &CastMedia) -> Result<(), String>` ;
  - `fn control(&self, c: &CastControl) -> Result<(), String>` ;
  - `fn status(&self) -> Result<CastStatus, String>`.
- `HttpCastClient::new(device: &CastDevice, token: String) -> HttpCastClient`
  (délai de 3 s par requête) implémente `CastClientPort`.
- `pair(device: &CastDevice, me: PairRequest) -> Result<String, String>` : un
  délai de 65 s, qui renvoie le jeton ou le motif du refus.
- `Discovery::start(me: &DeviceIdentity, port: u16) -> Result<Discovery, String>` :
  - annonce le service ;
  - parcourt le réseau en continu ;
  - `devices(&self) -> Vec<CastDevice>` donne les appareils vus, sans
    soi-même, triés par nom ;
  - `stop(self)`.
- `fn device_from_txt(host: &str, port: u16, txt: &HashMap<String, String>) -> Option<CastDevice>` :
  pure, elle renvoie `None` si `id` ou `name` manque, et `proto` vaut 0 s'il
  est absent.

- [ ] **Tests :**
  - `client_talks_to_server` : le serveur de la tâche 2, un client avec le bon
    jeton, puis `status()`, `cast()` et `control()` arrivent au faux
    récepteur ;
  - `pair_returns_token_or_reason` ;
  - `txt_without_id_is_ignored` ;
  - `missing_proto_is_zero` ;
  - un test `#[ignore]` `discovery_sees_another_instance_on_loopback`, à
    lancer à la main.
- [ ] Implémenter, puis `cargo test -p infrastructure cast`.
- [ ] Commit `feat(cast): client HTTP et découverte mDNS`.

### Task 4: Sortie distante et sortie commutable

**Files:**
- Create: `crates/application/src/cast/mod.rs`, `remote_audio.rs` et `switchable_audio.rs`
- Test: `crates/application/tests/cast_remote.rs`

**Interfaces:**
- Consumes : `CastClientPort` et les types de la tâche 1 ; `AudioPort`.
- Produces :
  - `SwitchableAudio::new(local: Arc<dyn AudioPort>) -> SwitchableAudio`
    implémente `AudioPort` en déléguant à la sortie active ;
  - `set_output(&self, out: Arc<dyn AudioPort>)` ;
  - `local(&self) -> Arc<dyn AudioPort>` ;
  - `is_remote(&self) -> bool`.
- Produces :
  - `trait MediaPublisher: Send + Sync { fn publish(&self, path: &Path) -> Option<(String, Option<String>)>; fn clear(&self); }`
    renvoie l'URL du média et celle de la pochette. Le `MediaShare` de la
    tâche 2, avec l'adresse locale de l'appareil, l'implémentera dans `app` ;
  - `trait TrackInfo: Send + Sync { fn info(&self, path: &Path) -> Option<Track>; }`
    donne les informations à afficher ;
  - `RemoteAudio::new(client: Arc<dyn CastClientPort>, publisher: Arc<dyn MediaPublisher>, info: Arc<dyn TrackInfo>, events: Box<dyn Fn(RemoteEvent) + Send + Sync>) -> Arc<RemoteAudio>`
    démarre un fil qui demande `status()` toutes les secondes, et implémente
    `AudioPort` ;
  - `enum RemoteEvent { Lost, TakenOver }`, émis une seule fois, après quoi le
    fil s'arrête ;
  - `RemoteAudio::shutdown(&self)`.
- Comportement de `RemoteAudio` :
  - `play(path, start)` publie, puis envoie `CastMedia`, avec le titre,
    l'artiste et l'album de `TrackInfo`, `position_ms = start` et
    `playing = true` ; un échec de `publish` donne `DomainError::NotFound` ;
  - `position()` extrapole : la dernière position lue, plus le temps écoulé
    si l'état est `playing` ;
  - `is_finished()` est vrai sur `ended` ;
  - `is_paused()` et `is_playing()` suivent `/status` ;
  - un `/status` dont le `track_url` diffère de la dernière URL envoyée émet
    `TakenOver`.

- [ ] **Tests :** un faux client scriptable, une horloge injectable
  (`RemoteAudio::with_clock` en `pub(crate)`, ou une méthode `poll_once()`
  exposée pour les tests), et des faux `publisher` et `info`.
  - `play_sends_media_with_track_info` ;
  - `position_extrapolates_while_playing_not_while_paused` ;
  - `ended_status_finishes_the_track` ;
  - `three_failed_polls_emit_lost_once` ;
  - `foreign_track_url_emits_taken_over` ;
  - `switchable_delegates_to_current_output`.
- [ ] Implémenter, puis `cargo test -p application`.
- [ ] Commit `feat(cast): sortie audio distante et commutable`.

### Task 5: Titre externe côté récepteur

**Files:**
- Modify: `crates/application/src/usecases/player_usecase.rs` et
  `crates/application/tests/player.rs`

**Interfaces — Produces:**
- `PlayerUseCase::play_external(&mut self, track: Track, start: Duration, playing: bool) -> Result<(), DomainError>`
  joue `track.path`, qui n'est pas dans la bibliothèque :
  - il garde la file d'attente intacte, mais le titre externe la remplace
    comme titre courant ;
  - `current_track()` le renvoie ;
  - à sa fin, `tick` le passe à `Stopped` sans avancer la file.
- `PlayerUseCase::external(&self) -> Option<&Track>`.
- `PlayerUseCase::end_external(&mut self)` arrête l'audio et oublie le titre
  externe.

- [ ] **Tests :**
  - `external_track_is_current_without_touching_the_queue` ;
  - `external_track_end_stops_without_advancing` ;
  - `end_external_forgets_it`.
- [ ] Implémenter, puis `cargo test -p application`.
- [ ] Commit `feat(lecteur): lecture d'un titre externe`.

### Task 6: Intégration dans l'app

**Files:**
- Create: `crates/app/src/cast.rs`, pour l'état du cast et son câblage
- Modify: `crates/app/src/lib.rs` : `install_services` enveloppe la sortie
  locale dans `SwitchableAudio`, et `Services` y gagne
  `audio: Arc<SwitchableAudio>`
- Modify: `crates/app/src/state.rs` (messages et champs) et `crates/app/src/tests.rs`

**Interfaces — Produces** (dans `crate::cast`) :
- `CastHub::start(config_dir: &Path, default_name: &str, tx: Sender<Msg>) -> Option<CastHub>`. Il :
  - charge l'identité et les accords ;
  - démarre le serveur et la découverte ;
  - implémente `CastReceiverPort` (voir plus bas).
- `CastHub::devices(&self) -> Vec<CastDevice>`.
- `CastHub::cast_to(&self, device: CastDevice)`, qui tourne dans un fil :
  - s'il n'y a pas de jeton, il passe par l'accord : `Msg::CastWaiting(name)`,
    puis `pair`, puis enregistre dans `cast-paired.json` ;
  - il relève la position et le titre du lecteur, met la sortie locale en
    pause, puis bascule sur un `RemoteAudio` et lui fait `play(path, position)` ;
  - il envoie ensuite `Msg::CastStarted(name)` ;
  - en cas d'échec, `Msg::CastFailed(reason)`.
- `CastHub::cast_back(&self)` : `stop` sur le distant, retour à la sortie
  locale, `play(path, position)` en local, et pause si le distant l'était.
- Les `RemoteEvent` donnent `Msg::CastLost(name)` ou `Msg::CastTakenOver(name)`,
  avec retour local en pause.
- **Côté récepteur** (`CastReceiverPort` du hub) :
  - `pair` envoie `Msg::PairAsked { id, name, reply: SyncSender<bool> }` et
    attend la réponse 60 s au plus ; il refuse tout de suite avec « Ouvre
    listeningUnicorns sur cet appareil pour accepter » si l'app n'est pas au
    premier plan (`platform::is_foreground()`, toujours vrai sur ordinateur) ;
  - `cast` télécharge `url` (puis `next_url` en tâche de fond) dans
    `<cache>/cast/`, puis appelle `play_external` sous le verrou du lecteur,
    puis envoie `Msg::Receiving(sender_name)` ;
  - `control` agit sur le lecteur ;
  - `status` lit le lecteur ;
  - quand le titre externe est fini et que l'émetteur ne s'est plus manifesté
    depuis 30 s, il appelle `end_external` et vide le cache.
- Champs de l'`App` :
  - `cast: Option<CastHub>` ;
  - `cast_sheet: bool` ;
  - `casting_to: Option<String>` ;
  - `receiving_from: Option<String>` ;
  - `pair_ask: Option<PairAsk>`.

- [ ] **Tests**, dans `tests.rs`, avec deux hubs sur la boucle locale, chacun
  avec son dossier de configuration temporaire, sans mDNS (le
  `CastDevice` est construit avec le port du serveur) :
  - `pairing_accepted_then_remembered` : le premier `cast_to` déclenche
    `PairAsked`, on répond `true` ; un second `cast_to` ne demande plus rien ;
  - `pairing_refused_reports_reason` ;
  - `cast_to_plays_on_receiver_at_same_position` : `play_external` est appelé
    côté récepteur à ±1 s de la position de l'émetteur, et l'émetteur
    `is_remote()` ;
  - `cast_back_resumes_locally` ;
  - `remote_only_track_is_skipped_with_message`.
- [ ] Implémenter, puis `cargo test -p listening-unicorns cast`.
- [ ] Commit `feat(cast): diffusion et réception dans l'app`.

### Task 7: Interface et Android

**Files:**
- Create: `crates/app/src/ui/cast.rs` : feuille « Diffuser sur… », feuille
  d'accord, bandeau « Diffusé depuis »
- Modify: `crates/app/src/ui/player.rs` (bouton « Diffuser » et « Sur <nom> »),
  `crates/app/src/ui/settings.rs` (« Appareils autorisés » avec Retirer),
  `crates/app/src/ui/mod.rs`
- Modify: `crates/app/src/platform.rs` :
  - `device_name() -> String` : sur Android via
    `MusicActivity.deviceName()`, sinon le nom de la machine ;
  - `is_foreground() -> bool` ;
  - `set_multicast(on: bool)`.
- Modify: `android/java/com/ajustor/listeningunicorns/MusicActivity.kt` :
  - `deviceName()` : `Settings.Global.DEVICE_NAME`, sinon `Build.MODEL` ;
  - `setMulticast(on)` : un `WifiManager.MulticastLock` à compteur interne
    désactivé ;
  - le suivi du premier plan dans `onResume`/`onPause`, transmis par
    `nativeForeground(Boolean)`.
- Modify: `android/AndroidManifest.xml` : `CHANGE_WIFI_MULTICAST_STATE` et
  `ACCESS_WIFI_STATE`.

- [ ] **Tests :**
  - avec le runtime Rune, comme les tests existants (`tap` et
    `rt.find(key)`) :
    - `cast_button_opens_device_sheet_with_this_device_first` ;
    - `empty_device_list_explains_why` (le texte « Aucun appareil trouvé… ») ;
    - `pair_sheet_accept_answers_true` ;
    - `trusted_devices_can_be_removed` ;
  - clés : `cast/open`, `cast/sheet`, `cast/device/{id}`, `cast/here`,
    `cast/pair/accept`, `cast/pair/refuse`, `cast/stop`,
    `settings/trusted/{id}/remove`.
- [ ] Ajouter les scènes `cast` et `pair` dans `spec()`, pour les aperçus.
- [ ] Vérifications :
  - `cargo test --workspace` (environnement isolé) ;
  - `cargo clippy --workspace --all-targets -- -D warnings` ;
  - le build Android.
- [ ] Commit `feat(cast): interface de diffusion et réglages Android`.
- [ ] Essai manuel : ordinateur et téléphone sur le même Wi-Fi. Il couvre la
  découverte, l'accord, la diffusion, la télécommande, le retour, et la
  coupure du récepteur.
