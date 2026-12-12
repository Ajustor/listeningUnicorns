# Cast vers Chromecast — plan d'implémentation

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Les Chromecast et enceintes Google apparaissent dans « Diffuser sur… » et jouent la file de l'app, sans blanc entre les morceaux, téléphone verrouillé compris ; fermer l'app arrête toute diffusion tout de suite.

**Architecture:** Un client Cast v2 maison (TLS rustls + protobuf encodé à la main) implémente le `CastClientPort` de l'étape 1, si bien que `RemoteAudio` pilote un Chromecast comme un listeningUnicorns. Le lecteur annonce le morceau suivant à la sortie audio (`AudioPort::set_next`), que `RemoteAudio` transmet au Chromecast (file de deux éléments) et reconnaît quand le Chromecast enchaîne seul. Sur Android, le service de lecture garde Wi-Fi et processeur éveillés et passe la session multimédia en volume distant pendant toute diffusion.

**Tech Stack:** Rust 2024 (crates domain / application / infrastructure / app), rustls 0.23 (provider ring, déjà dans l'arbre via ureq), mdns-sd 0.22, tiny_http 0.12, rcgen (tests seulement), Kotlin sans Gradle ni AndroidX.

**Spec:** `docs/superpowers/specs/2026-12-12-cast-chromecast-design.md` (étape 1 : `docs/superpowers/specs/2026-12-11-cast-entre-appareils-design.md`).

## Global Constraints

- Tests isolés, jamais le vrai `~/.config` :
  `T=/tmp/claude-1000/s/901919524709/scratchpad/testhome; HOME=$T XDG_CONFIG_HOME=$T/.config XDG_DATA_HOME=$T/.local/share CARGO_HOME=/home/alexandre/.cargo RUSTUP_HOME=/home/alexandre/.rustup rtk proxy cargo test -q --workspace`
  (paquet de l'app : `listening-unicorns`). `cargo clippy -q --workspace --all-targets -- -D warnings` doit rester propre.
- Git : jamais avec le `HOME` de test (mauvais auteur) ; commits sans aucune mention d'IA ; ne jamais indexer `.claude/`, `CLAUDE.md`, `.remember/`, `.superpowers/`.
- Ne jamais passer rustfmt sur `crates/app/src/state.rs`, `crates/app/src/update.rs`, `crates/app/src/ui/update.rs`, `crates/application/src/usecases/player_usecase.rs` (éditer à la main dans le style existant).
- Pas de bibliothèque Cast ni d'OpenSSL : rustls 0.23 avec `default-features = false, features = ["ring", "std", "tls12"]`, certificat du Chromecast accepté sans vérification.
- Récepteur multimédia par défaut : app `CC1AD845`. Espaces de noms : `urn:x-cast:com.google.cast.tp.connection`, `urn:x-cast:com.google.cast.tp.heartbeat`, `urn:x-cast:com.google.cast.receiver`, `urn:x-cast:com.google.cast.media`. Émetteur `sender-0`, récepteur `receiver-0`.
- Battement : PING toutes les 5 s ; connexion morte sans aucun message reçu depuis 15 s.
- Formats envoyés à un Chromecast (extension, insensible à la casse → type) : `mp3`→`audio/mpeg`, `m4a`/`aac`→`audio/mp4`, `flac`→`audio/flac`, `ogg`/`oga`/`opus`→`audio/ogg`, `wav`→`audio/wav`. Tout le reste est sauté.
- Textes exacts (français) :
  - `<titre> : format non lu par <nom> : sauté`
  - `<nom> diffuse maintenant autre chose` (existant, `Msg::CastTakenOver`)
  - `<nom> ne répond plus` (existant, `Msg::CastLost`)
  - `Diffusion arrêtée après 15 minutes de pause`
  - `Diffusion sur <nom> arrêtée : trois morceaux refusés`
  - repère de ligne dans la feuille : `Chromecast`
- Durées : pause maximale d'une diffusion 15 min ; arrêt à la fermeture : 1 s au plus ; trois refus de suite arrêtent la diffusion.
- Volume distant Android : `VolumeProvider.VOLUME_CONTROL_ABSOLUTE`, 20 crans.
- Rien n'est enregistré pour un Chromecast (ni appairage, ni confiance).
- Tout message d'erreur reste sans jeton ni URL de média.

## Review Focus

1. **Le téléphone se verrouille pendant une diffusion en pause** : la musique ne repart pas toute seule et la diffusion n'est pas perdue avant 15 min (Task 7 : test de la limite de pause avec une limite courte ; Task 8 : verrous tenus tant que `casting(true)`).
2. **L'utilisateur saute un morceau pendant que le Chromecast a déjà le suivant en file** : le morceau choisi est joué (LOAD), pas le suivant annoncé (Task 6 : `skipping_while_next_is_queued_loads_the_chosen_track`).
3. **Aléatoire activé ou file changée en pleine lecture** : le suivant en file sur le Chromecast est remplacé, sinon il jouerait le mauvais morceau (Task 5 : `shuffle_announces_the_new_next` ; Task 4 : `set_next_replaces_the_queued_item`).
4. **Fermer l'app alors que le Chromecast est injoignable** : la fermeture ne bloque pas plus de 1 s (Task 7 : `stop_now_gives_up_after_the_budget`).
5. **Une autre app prend le Chromecast** : retour local en pause avec le message, pas une boucle d'erreurs (Task 4 : `another_app_reports_taken_over`).

---

## Fichiers

- Modifier `crates/infrastructure/src/cast/server.rs` — `Range` tolérant, `HEAD`.
- Modifier `crates/domain/src/entities/cast.rs` — `DeviceKind`, `CastDevice.kind`, `CastState::TakenOver`.
- Modifier `crates/infrastructure/src/cast/discovery.rs` — parcours `_googlecast._tcp`.
- Créer `crates/infrastructure/src/cast/chromecast/{mod.rs,codec.rs,channel.rs,client.rs,fake.rs}` — protocole Cast.
- Modifier `crates/application/src/ports/audio_port.rs`, `ports/cast_port.rs`, `cast/remote_audio.rs` — suivant annoncé, refus, volume rapporté.
- Modifier `crates/domain/src/entities/queue.rs`, `crates/application/src/usecases/player_usecase.rs` — annonce du suivant.
- Modifier `crates/app/src/cast/mod.rs`, `crates/app/src/platform.rs`, `crates/app/src/state.rs`, `crates/app/src/ui/cast.rs`, `crates/app/src/lib.rs` (ou là où `start()` rend la main) — branchement.
- Modifier `android/java/com/ajustor/listeningunicorns/{PlaybackService.kt,MusicActivity.kt}`.

---

### Task 1: Serveur de fichiers — `Range` tolérant, `HEAD`, pochette partagée

**Files:**
- Modify: `crates/infrastructure/src/cast/server.rs` (`handle`, `parse_range`, `serve_file`, tests)
- Modify: `crates/app/src/cast/mod.rs` (`SharePublisher::publish`/`clear`)

**Interfaces:**
- Produces: `SharePublisher` gagne un champ `cover: Arc<dyn Fn(&Path) -> Option<Vec<u8>> + Send + Sync>` et un dossier `covers: PathBuf` (`<cast-cache>/covers`) ; `publish` renvoie `Some((url_media, Some(url_pochette)))` quand la pochette existe.

- [ ] **Step 1: Tests serveur.** Dans `server.rs::tests` :
  - modifier `range_edge_cases` : `bytes=500-100` donne maintenant **200** et le fichier entier ; `bytes=1000-` reste **416** ;
  - `multi_range_serves_the_whole_file` : `Range: bytes=0-10,20-30` → 200, corps = les 1000 octets ;
  - `garbage_range_serves_the_whole_file` : `Range: items=1-2` → 200, corps entier ;
  - `head_gives_headers_without_body` : `HEAD /media/<t>` → 200, `Content-Length: 1000`, `Accept-Ranges: bytes`, `Content-Type: audio/mpeg`, corps vide ; `HEAD /media/inconnu` → 404.
- [ ] **Step 2:** Lancer `cargo test -q -p infrastructure cast::server` (commande isolée) : ces tests échouent.
- [ ] **Step 3: Implémenter.** Une en-tête `Range` mal formée, à plusieurs plages ou de forme inversée est ignorée (200 entier) ; seule une plage bien formée mais hors du fichier (début ≥ taille) donne 416. `HEAD` sur `/media/` et `/cover/` répond comme `GET` sans corps.
- [ ] **Step 4: Pochette.** `SharePublisher::publish` écrit les octets de `cover(path)` dans `covers/<jeton>.img`, les partage avec `media.share(path, Some(fichier))` et renvoie `"{base}/cover/{jeton}"` ; `clear` supprime ces fichiers. Le `cover` du hub vient de la même source que `session::cover_of` (pochette de la piste dans la bibliothèque) ; dans les tests de l'app, une pochette absente donne `None`. Le récepteur listeningUnicorns ignore toujours `cover_url` (inchangé).
- [ ] **Step 5:** Test dans `crates/app/src/tests.rs` (module `cast`) `cover_is_shared_and_removed` : un publisher dont `cover` renvoie `Some(b"IMG".to_vec())` → GET de l'URL de pochette rend `IMG` ; après `clear`, 404 et le fichier n'existe plus.
- [ ] **Step 6:** Tests du workspace + clippy verts.
- [ ] **Step 7: Commit** `fix(cast): serveur de médias tolérant aux plages, HEAD et pochette partagée`.

### Task 2: Appareils Chromecast découverts

**Files:**
- Modify: `crates/domain/src/entities/cast.rs`
- Modify: `crates/infrastructure/src/cast/discovery.rs`
- Modify: `crates/app/src/ui/cast.rs`, `crates/app/src/cast/mod.rs` (`Inner::cast_to` : garde de version)

**Interfaces:**
- Produces:
  - `#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)] #[serde(rename_all = "lowercase")] pub enum DeviceKind { #[default] Unicorns, Chromecast }`
  - `CastDevice { …, #[serde(default)] pub kind: DeviceKind }` (tous les constructeurs existants : `DeviceKind::Unicorns`)
  - `pub const GOOGLECAST_TYPE: &str = "_googlecast._tcp.local.";`
  - `pub fn chromecast_from_txt(host: &str, port: u16, txt: &HashMap<String, String>) -> Option<CastDevice>` : `id` ← `id`, `name` ← `fn` (à défaut `md`, à défaut rien → `None`), `proto: 0`, `kind: Chromecast`. Sans `id` → `None`.

- [ ] **Step 1: Tests** dans `discovery.rs::tests` :
  - `chromecast_txt_gives_a_chromecast` : `{id: "abc", fn: "Salon", md: "Chromecast"}` sur `10.0.0.5:8009` → `CastDevice { id: "abc", name: "Salon", host: "10.0.0.5", port: 8009, proto: 0, kind: Chromecast }` ;
  - `chromecast_without_friendly_name_uses_model` ; `chromecast_without_id_is_ignored` ;
  - dans `cast.rs::tests` : `device_without_kind_is_unicorns` (JSON sans `kind` → `Unicorns`).
- [ ] **Step 2:** Les lancer : échec (fonction absente).
- [ ] **Step 3: Implémenter.** `Discovery::start` parcourt aussi `GOOGLECAST_TYPE` (même démon, même table ; on n'annonce rien sous ce type) ; chaque événement va à `device_from_txt` ou `chromecast_from_txt` selon le type du service.
- [ ] **Step 4: Feuille.** Dans `ui/cast.rs`, une ligne Chromecast est active quel que soit `proto` ; son sous-titre est `Chromecast` (ou `Diffusion en cours` quand on y diffuse) ; jamais « En attente d'acceptation… » ni « Mise à jour nécessaire ». Dans `Inner::cast_to`, la garde `device.proto != CAST_PROTO` ne vaut que pour `DeviceKind::Unicorns` (le chemin Chromecast arrive à la Task 7 ; d'ici là un Chromecast choisi donne `Msg::CastFailed("Diffusion sur <nom> impossible : bientôt disponible")`, retiré en Task 7).
- [ ] **Step 5:** Test d'interface existant de la feuille étendu (là où les appareils de démo sont testés) : un appareil de démo `kind: Chromecast, proto: 0` est affiché actif avec le texte `Chromecast`.
- [ ] **Step 6:** Tests + clippy verts. **Commit** `feat(cast): les Chromecast apparaissent parmi les appareils`.

### Task 3: Codec du protocole Cast

**Files:**
- Create: `crates/infrastructure/src/cast/chromecast/mod.rs`, `crates/infrastructure/src/cast/chromecast/codec.rs`
- Modify: `crates/infrastructure/src/cast/mod.rs`

**Interfaces:**
- Produces:
  - `#[derive(Debug, Clone, PartialEq)] pub struct CastMessage { pub source: String, pub destination: String, pub namespace: String, pub payload: String }`
  - `pub fn encode(m: &CastMessage) -> Vec<u8>` — trame complète : longueur big-endian sur 4 octets puis le protobuf.
  - `pub fn decode(body: &[u8]) -> Result<CastMessage, String>` — le protobuf seul (sans les 4 octets).
  - `pub const MAX_FRAME: usize = 64 * 1024;`
  - Champs protobuf : 1 `protocol_version` varint (0), 2 `source_id` chaîne, 3 `destination_id` chaîne, 4 `namespace` chaîne, 5 `payload_type` varint (0 = chaîne), 6 `payload_utf8` chaîne, 7 `payload_binary` octets (lu et ignoré). Champs inconnus sautés selon leur type de fil.

- [ ] **Step 1: Tests** dans `codec.rs` :
  - `encodes_known_bytes` : `CastMessage { source: "sender-0", destination: "receiver-0", namespace: "urn:x-cast:com.google.cast.tp.heartbeat", payload: r#"{"type":"PING"}"# }` → les 4 premiers octets valent la longueur du reste ; le reste commence par `08 00 12 08 73 65 6e 64 65 72 2d 30 1a 0a` ;
  - `round_trips` sur un payload de 300 octets (longueur varint sur 2 octets) ;
  - `skips_unknown_fields` (un champ 9 varint ajouté avant le champ 6) ;
  - `truncated_input_is_an_error` ; `payload_not_utf8_is_an_error`.
- [ ] **Step 2:** Échec attendu. **Step 3:** Implémenter (varints LEB128, pas de crate protobuf). **Step 4:** Tests verts.
- [ ] **Step 5: Commit** `feat(cast): codec du protocole Cast`.

### Task 4: Client Chromecast et faux Chromecast

**Files:**
- Create: `crates/infrastructure/src/cast/chromecast/channel.rs`, `client.rs`, `fake.rs`
- Modify: `crates/infrastructure/Cargo.toml` (rustls direct ; `rcgen` optionnel), `crates/app/Cargo.toml` (`[dev-dependencies]` : `infrastructure` avec la fonctionnalité `cast-fake`)

**Interfaces:**
- Consumes: `encode`/`decode`/`CastMessage` (Task 3), `CastClientPort`, `CastMedia`, `CastControl`, `CastStatus`, `CastState` (+ `TakenOver`, ajouté ici).
- Produces:
  - `CastState::TakenOver` (domaine) : le Chromecast fait autre chose (autre app ou autre session).
  - `CastClientPort` gagne `fn set_next(&self, next: Option<&CastMedia>) -> Result<(), String> { Ok(()) }` (défaut ; `HttpCastClient` garde le défaut).
  - `pub struct ChromecastClient` ; `pub fn ChromecastClient::connect(device: &CastDevice, timeout: Duration) -> Result<Arc<ChromecastClient>, String>` : TLS, CONNECT vers `receiver-0`, LAUNCH `CC1AD845` (ou reprise s'il tourne déjà), CONNECT vers son `transportId`. `impl CastClientPort for ChromecastClient`. `pub fn close(&self)` (CLOSE puis fin du fil).
  - Feature `cast-fake` : `pub struct FakeChromecast` dans `fake.rs` — serveur TLS local (certificat rcgen autosigné) qui répond au protocole ; `FakeChromecast::start() -> FakeChromecast`, `.device() -> CastDevice`, `.received() -> Vec<serde_json::Value>` (charges reçues, sans PING), `.set_player_state(&str, Option<&str>)` (état et `idleReason`), `.advance()` (passe à l'élément suivant de la file), `.take_over()` (une autre app remplace la nôtre), `.refuse_queue(bool)`, `.go_silent()` (n'écrit plus rien, PONG compris), `.volume() -> f32`.
- Correspondances (dans `client.rs`) :
  - `cast(media)` → LOAD `{ media: { contentId: url, contentType, streamType: "BUFFERED", metadata: { metadataType: 3, title, artist, albumName, images: [{url: cover}] } }, currentTime: position_ms/1000, autoplay: playing }` ; si `media.next_url` est présent, la LOAD porte `queueData: { items: [courant, suivant] }` (le suivant : `media` avec `contentId = next_url`, métadonnées si connues). Si la LOAD avec `queueData` est refusée (`INVALID_REQUEST`), une LOAD simple est renvoyée.
  - `contentType` selon l'extension de l'URL du **fichier** n'est pas visible : `CastMedia` gagne `#[serde(default)] pub content_type: Option<String>` rempli par `RemoteAudio` (Task 6) ; absent → `audio/mpeg`.
  - `set_next(Some(m))` → QUEUE_REMOVE des éléments après l'élément courant (s'il y en a), puis QUEUE_INSERT de `m` en fin ; `set_next(None)` → QUEUE_REMOVE seulement. Un refus renvoie `Err`.
  - `control` : Play → PLAY, Pause → PAUSE, Seek → SEEK `currentTime = value/1000`, Volume → `receiver` SET_VOLUME `{ volume: { level } }`, Stop → `receiver` STOP `{ sessionId }` (l'app de Google se ferme).
  - `status()` → GET_STATUS sur `media` (réponse attendue au plus 3 s) traduit en `CastStatus` : PLAYING/BUFFERING → `Playing`, PAUSED → `Paused`, IDLE+FINISHED → `Ended`, IDLE+ERROR → `Error`, IDLE+CANCELLED/INTERRUPTED → `Stopped` ; `track_url` = `contentId` de l'élément courant ; `position_ms` = `currentTime*1000` ; `volume` = dernier niveau du RECEIVER_STATUS. RECEIVER_STATUS avec une autre app ou une autre session, ou CLOSE reçu sur notre transport → `TakenOver`. Connexion tombée ou silence de 15 s → `Err`.
  - `requestId` croissant ; une réponse est rattachée par `requestId`. Les PING reçus ont leur PONG ; un fil envoie PING toutes les 5 s.

- [ ] **Step 1: Tests** (`client.rs`, avec `FakeChromecast`, fonctionnalité activée pour les tests du crate) :
  - `load_plays_with_metadata` : `cast` → le faux a reçu un LOAD avec `contentId`, `contentType`, `metadata.title`, `autoplay: true` ; `status()` → `Playing`, `track_url` = l'URL ;
  - `load_with_next_sends_a_two_item_queue` ; `queue_refused_falls_back_to_plain_load` (`refuse_queue(true)`) ;
  - `set_next_replaces_the_queued_item` : après une file [A, B], `set_next(C)` → le faux a reçu QUEUE_REMOVE de B puis QUEUE_INSERT de C ;
  - `advance_reports_the_next_url` : `advance()` → `status().track_url` = URL de B ;
  - `finished_with_nothing_queued_is_ended` ; `idle_error_is_error` ;
  - `controls_map_to_cast_commands` (PAUSE, PLAY, SEEK 12.5 s pour 12 500, SET_VOLUME 0.4 → `fake.volume() == 0.4`, STOP du récepteur) ;
  - `another_app_reports_taken_over` (`take_over()` → `TakenOver`) ;
  - `silent_device_fails_status` (`go_silent()` → `status()` en `Err` au plus 16 s après) — test marqué lent mais pas `#[ignore]` : le délai de 15 s est paramétrable par une constante de module surchargée en test à 1 s.
- [ ] **Step 2:** Échec attendu. **Step 3:** Implémenter `channel.rs` (TLS + fils lecture/battement, attente par `requestId`) puis `client.rs`, puis `fake.rs`. Vérificateur de certificat : accepte tout (`ServerCertVerifier` maison, schémas de signature du provider ring).
- [ ] **Step 4:** Tests + clippy verts.
- [ ] **Step 5: Commit** `feat(cast): client du protocole Cast`.

### Task 5: Le lecteur annonce le morceau suivant

**Files:**
- Modify: `crates/domain/src/entities/queue.rs`
- Modify: `crates/application/src/ports/audio_port.rs`
- Modify: `crates/application/src/usecases/player_usecase.rs` (sans rustfmt)
- Test: `crates/application/tests/` (fichier existant des tests du lecteur, ou nouveau `next_announce.rs`)

**Interfaces:**
- Produces:
  - `Queue::peek_next(&self, repeat: RepeatMode) -> Option<&TrackId>` — sans modifier la file : `One` → le courant ; `All` → suivant avec retour au début ; `None` → suivant ou `None`.
  - `AudioPort::set_next(&self, _next: Option<&Path>) {}` (défaut vide ; `SwitchableAudio` le transmet à la sortie courante et `set_output` le retransmet à la nouvelle).
  - `PlayerUseCase` appelle `audio.set_next(chemin du suivant)` **avant** chaque `audio.play` d'un morceau de la file, et après `set_queue`, `toggle_shuffle`, `cycle_repeat`. Jamais pour une lecture externe (`play_external` → `set_next(None)`).
  - `PlayerUseCase::follow_volume(&mut self, v: f32)` : met à jour le volume affiché sans rien envoyer à la sortie.

- [ ] **Step 1: Tests** (fausse sortie qui enregistre les appels) :
  - `play_announces_next_before_playing` : file [A, B, C], `play_queue(…, 0)` → appels `set_next(B)` puis `play(A)` ;
  - `last_track_announces_nothing` ; `repeat_all_announces_the_first` ; `repeat_one_announces_itself` ;
  - `shuffle_announces_the_new_next` : après `toggle_shuffle`, le dernier `set_next` est le nouveau suivant ;
  - `follow_volume_changes_state_only` : `get_state().volume` change, la sortie ne reçoit pas `set_volume`.
  - `peek_next` testé dans `queue.rs` pour les trois modes et la file vide.
- [ ] **Step 2:** Échec. **Step 3:** Implémenter. **Step 4:** Tests + clippy verts.
- [ ] **Step 5: Commit** `feat(lecteur): le morceau suivant est annoncé à la sortie audio`.

### Task 6: `RemoteAudio` enchaîne, saute les refus et rapporte le volume

**Files:**
- Modify: `crates/application/src/cast/remote_audio.rs`
- Test: `crates/application/tests/cast_remote.rs`

**Interfaces:**
- Consumes: `AudioPort::set_next` (Task 5), `CastClientPort::set_next`, `CastState::TakenOver`, `CastMedia.content_type` (Task 4).
- Produces:
  - `pub fn content_type_of(path: &Path) -> Option<&'static str>` dans `application::cast` : la table des Global Constraints.
  - `MediaPublisher::content_type(&self, path: &Path) -> Option<String>` : `None` = format non diffusable vers cet appareil. Implémentation par défaut : `Some(content_type_of(path).unwrap_or("audio/mpeg").into())` (tout accepté, cas des listeningUnicorns) ; le publisher Chromecast du hub renvoie `content_type_of(path).map(Into::into)` (Task 7). `RemoteAudio` en remplit `CastMedia.content_type`.
  - `RemoteAudio::play` : si `content_type` est `None` → `Err(DomainError::Audio(UNSUPPORTED.into()))` avec `pub const UNSUPPORTED: &str = "format non pris en charge";` (avant tout envoi).
  - Suivant : `set_next(path)` publie le fichier (si son format passe), garde `(chemin, url)` et appelle `client.set_next` avec le `CastMedia` du suivant (erreur ignorée : le Chromecast finira simplement le morceau). `play` met le suivant connu dans `CastMedia.next_url`.
  - Enchaînement : un statut dont `track_url` est l'URL du suivant annoncé n'est **pas** une prise : l'état passe à `Ended` (morceau courant fini) et le suivant devient « déjà joué là-bas ». Le `play(chemin)` qui suit pour ce même chemin adopte la lecture (aucun envoi, `last_url` = URL du suivant, état `Playing`) ; un autre chemin fait une LOAD normale.
  - `CastState::TakenOver` → événement `TakenOver`.
  - Refus : avec `RemoteAudio::refusals(true)` (option du constructeur, faux par défaut pour les listeningUnicorns), un statut `Error` sur notre morceau ne tue pas la sortie : état `Ended`, événement `RemoteEvent::Refused` ; au troisième refus consécutif (remis à zéro dès qu'un morceau atteint `Playing`) → sortie morte et `RemoteEvent::Failed`.
  - `pub fn reported_volume(&self) -> Option<f32>` : dernier `volume` reçu ; `RemoteEvent::Volume` émis quand il change de plus de 0,01.

- [ ] **Step 1: Tests** dans `cast_remote.rs` (faux client existant étendu à `set_next`) :
  - `play_sends_the_known_next` ; `set_next_forwards_to_the_client` ;
  - `device_advancing_to_next_is_not_a_takeover` puis `play_of_that_next_is_adopted_without_sending` ;
  - `skipping_while_next_is_queued_loads_the_chosen_track` ;
  - `unsupported_format_fails_before_sending` ;
  - `taken_over_state_is_a_takeover` ;
  - `refusal_skips_then_three_stop` (refus 1 et 2 → `Refused` et `is_finished()` ; refus 3 → `Failed`) ; `playing_resets_the_refusal_count` ;
  - `reported_volume_follows_status`.
- [ ] **Step 2:** Échec. **Step 3:** Implémenter. **Step 4:** Tests + clippy verts (tous les tests existants de `cast_remote.rs` passent encore).
- [ ] **Step 5: Commit** `feat(cast): enchaînement sans blanc, morceaux refusés sautés, volume rapporté`.

### Task 7: Diffuser vers un Chromecast depuis le hub

**Files:**
- Modify: `crates/app/src/cast/mod.rs`, `crates/app/src/cast/receiver.rs` (janitor), `crates/app/src/platform.rs`, `crates/app/src/state.rs`, `crates/app/src/lib.rs` (sortie de bureau)
- Test: `crates/app/src/tests.rs` (module `cast`)

**Interfaces:**
- Consumes: tout ce qui précède ; `FakeChromecast` (fonctionnalité `cast-fake` en dev-dependency).
- Produces:
  - `Inner::cast_to` : pour `DeviceKind::Chromecast`, pas de jeton ni d'appairage ; `ChromecastClient::connect(&device, 5 s)` puis `switch_to` avec ce client, `RemoteAudio` en mode `refusals(true)`, et un publisher dont `content_type` suit la table des Global Constraints. Les listeningUnicorns gardent leur chemin (publisher : tout format accepté).
  - Sorties/événements : `CastOutput::play` traduit l'erreur `UNSUPPORTED` en morceau sauté avec `Msg::CastToast("<titre> : format non lu par <nom> : sauté")` ; `RemoteEvent::Refused` → même message pour le morceau refusé ; `RemoteEvent::Failed` d'un Chromecast → `Msg::CastStopped("Diffusion sur <nom> arrêtée : trois morceaux refusés")` ; `RemoteEvent::Volume` → `PlayerUseCase::follow_volume` + `platform::remote_volume(v)`. `Msg::CastToast(String)` est nouveau (affiche le texte tel quel) ; `Msg::CastSkipped` reste pour « n'est pas sur cet appareil ».
  - `CastOptions.paused_limit: Duration` (défaut 15 min). Le janitor (chaque seconde) arrête une diffusion en pause depuis `paused_limit` : stop distant, retour local en pause, `Msg::CastStopped("Diffusion arrêtée après 15 minutes de pause")`.
  - `CastHub::stop_now(&self, budget: Duration)` : retire la diffusion, retour local en pause, envoie `stop` dans un fil et l'attend au plus `budget`. `pub fn stop_on_exit(budget: Duration)` (fonction du module `cast`) l'appelle sur le hub vivant (référence faible globale posée par `start`).
  - `platform::set_casting(on: bool)` et `platform::remote_volume(level: f32)` : rien hors Android ; sur Android, appels aux méthodes statiques `PlaybackService.casting(Boolean)` et `PlaybackService.remoteVolume(Float)` (Task 8). `set_casting(true)` à chaque diffusion qui démarre, `false` à **chaque** fin (cast_back, perte, prise, refus, coincé, pause trop longue, stop_now, `Drop`).
  - JNI : `Java_com_ajustor_listeningunicorns_PlaybackService_nativeCastStop` → `cast::stop_on_exit(Duration::from_secs(1))` ; `Java_com_ajustor_listeningunicorns_PlaybackService_nativeRemoteVolume(level: f32)` → `set_volume(level)` du lecteur quand on diffuse.
  - Bureau : après la fin de la boucle de l'app dans `start()`, `cast::stop_on_exit(Duration::from_secs(1))`.
  - Le volume distant par la session multimédia vaut pour **toute** diffusion (Chromecast et listeningUnicorns) : un seul mécanisme, et le volume du téléphone ne bouge plus non plus pendant une diffusion vers un PC.
  - Retirer de `state.rs` le relais « volume système → appareil distant » de l'étape 1 (bloc `// Android, while cast: the volume keys move the system volume…`) : le volume distant passe désormais par la session multimédia (Task 8).
  - Feuille : plus de message provisoire « bientôt disponible » (Task 2).

- [ ] **Step 1: Tests** (`tests.rs`, `Device` de l'étape 1 + `FakeChromecast`) :
  - `casting_to_a_chromecast_loads_the_current_track` : `a.hub.cast_to(fake.device())` → `CastStarted("<nom du faux>")`, LOAD reçue avec le titre, pas de `CastWaiting`, rien d'écrit dans `cast-paired.json` ;
  - `queue_advances_on_the_chromecast_without_reloading` : file [A, B] ; le faux reçoit la file [A, B] ; `fake.advance()` → le lecteur passe à B sans nouvelle LOAD ;
  - `unsupported_track_is_skipped_with_message` : file [A.wma, B.mp3] → toast `A : format non lu par <nom> : sauté`, LOAD de B ;
  - `three_refusals_stop_the_cast` ;
  - `paused_cast_stops_after_the_limit` (limite 2 s) → message exact, sortie locale, en pause ;
  - `stop_now_stops_the_chromecast` (STOP du récepteur reçu) et `stop_now_gives_up_after_the_budget` (`go_silent()`, `stop_now(1 s)` rend la main en moins de 1,5 s) ;
  - `chromecast_volume_change_is_followed` : volume changé côté faux → `get_state().volume` suit ;
  - les tests de l'étape 1 restent verts.
- [ ] **Step 2:** Échec. **Step 3:** Implémenter. **Step 4:** Tests + clippy verts.
- [ ] **Step 5: Commit** `feat(cast): diffusion vers un Chromecast`.

### Task 8: Android — éveillé, volume distant, arrêt à la fermeture

**Files:**
- Modify: `android/java/com/ajustor/listeningunicorns/PlaybackService.kt`, `MusicActivity.kt`

**Interfaces:**
- Consumes: `nativeCastStop()`, `nativeRemoteVolume(level: Float)` (Task 7) ; appels Rust vers `casting(on: Boolean)` et `remoteVolume(level: Float)`.
- Produces (compagnon de `PlaybackService`, fil principal ; un appel depuis un autre fil passe par `Handler(Looper.getMainLooper())`) :
  - `@JvmStatic fun casting(on: Boolean)` : `on` → verrou de réveil partiel `listeningUnicorns:cast` et verrou Wi-Fi `WIFI_MODE_FULL_HIGH_PERF` `listeningUnicorns:cast` (mêmes API que `DownloadService`), service au premier plan même en pause, `session.setPlaybackToRemote(VolumeProvider(VOLUME_CONTROL_ABSOLUTE, 20, courant))` dont `onSetVolumeTo`/`onAdjustVolume` appellent `nativeRemoteVolume(cran / 20f)` ; l'activité passe `volumeControlStream` à `AudioManager.USE_DEFAULT_STREAM_TYPE`. `off` → verrous rendus, `setPlaybackToLocal(STREAM_MUSIC)`, `volumeControlStream = STREAM_MUSIC`, retour à la règle « premier plan seulement en lecture ».
  - `@JvmStatic fun remoteVolume(level: Float)` : `currentVolume = round(level * 20)` du fournisseur actif.
  - `closeApp` appelle `nativeCastStop()` (protégé contre `UnsatisfiedLinkError` comme `command`) **avant** `command(CMD_STOP, 0)`.

- [ ] **Step 1:** Implémenter `PlaybackService` (verrous tenus seulement pendant une diffusion, rendus aussi dans `onDestroy`), `MusicActivity`.
- [ ] **Step 2: Vérifier** la compilation Android :
  `ANDROID_HOME=~/Android/Sdk PATH=/tmp/claude-1000/s/901919524709/scratchpad/bin:/tmp/claude-1000/s/901919524709/scratchpad/kotlin/kotlinc/bin:$PATH bash scripts/android-build.sh` → APK produit, sans erreur Kotlin.
- [ ] **Step 3:** Les permissions `WAKE_LOCK` et `ACCESS_WIFI_STATE` (déjà demandées pour les téléchargements) sont présentes dans le manifeste ; sinon les ajouter.
- [ ] **Step 4: Commit** `feat(android): diffusion tenue éveillée, volume distant, arrêt à la fermeture`.

---

## Laissé à l'exécution

- Découpage interne du client (fils, files d'attente des réponses), forme exacte du faux Chromecast.
- Où ranger `content_type_of` (application) et comment le publisher du hub l'utilise.
- Icône du repère Chromecast (texte `Chromecast` suffit).
- Essai réel sur Chromecast : par l'utilisateur, sur la version publiée.
