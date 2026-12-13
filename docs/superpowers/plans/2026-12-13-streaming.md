# Streaming depuis les serveurs (v0.8.0) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Faire entrer le catalogue de chaque source Subsonic dans la bibliothèque (Albums, Artistes, recherche), le lire en streaming via un cache progressif, et permettre une file mêlant titres locaux et distants.

**Architecture:** `Track` gagne `remote: Option<RemoteRef>`. Les titres distants vivent dans une table à part, que le lecteur consulte via un dépôt en couches (local puis distant) ; l'analyse des fichiers ne les touche donc jamais. Le lecteur résout un titre distant en chemin de cache par un port `MediaResolver`. `StreamCache` (infrastructure) télécharge dans ce cache, et `RodioPlayer` lit un fichier en cours de téléchargement par un lecteur qui attend les octets.

**Tech Stack:** Rust (workspace : domain, application, infrastructure, app/Rune UI), ureq 2, rodio 0.19 (symphonia), serde_json. Shell Android en Kotlin, non touché.

**Spec:** `docs/superpowers/specs/2026-12-13-streaming-design.md`

## Global Constraints

- **Tests :** `T=/tmp/claude-1000/s/901919524709/scratchpad/testhome; HOME=$T XDG_CONFIG_HOME=$T/.config XDG_DATA_HOME=$T/.local/share CARGO_HOME=/home/alexandre/.cargo RUSTUP_HOME=/home/alexandre/.rustup rtk proxy cargo test -q --workspace`. Les tests ne touchent jamais le vrai `~/.config`.
- **Clippy :** `CARGO_HOME=/home/alexandre/.cargo rtk proxy cargo clippy -q --workspace --all-targets -- -D warnings` doit rester propre.
- **Formatage :** ne jamais lancer rustfmt sur `crates/app/src/state.rs`, `crates/app/src/update.rs`, `crates/app/src/ui/update.rs` ni `crates/application/src/usecases/player_usecase.rs`. Les autres fichiers touchés se formatent fichier par fichier.
- **Commits :** sous l'identité git configurée, sans aucune mention d'IA (pas de Co-Authored-By, pas de Claude-Session). Ne jamais indexer `.claude/`, `CLAUDE.md`, `.remember/` ni `.superpowers/`.
- **Secrets :** les URLs de streaming portent `u=`, `t=` et `s=` ; elles n'apparaissent jamais dans un `Debug`, une erreur, un toast ni un log, comme les URLs de téléchargement aujourd'hui.
- **Dépendances :** `application` ne dépend ni de `ureq` ni de `rodio`. Aucune nouvelle dépendance externe.
- **Textes exacts (français) :**
  - « Tout » et « Sur l'appareil » (filtre) ;
  - « Hors connexion » ;
  - « Chargement… » ;
  - « Ajouter à la file », « Ajouté à la file » et « <n> titres ajoutés à la file » ;
  - « Cast des titres en streaming : bientôt » ;
  - « <titre> : lecture impossible (réseau) » ;
  - « Qualité en streaming », avec les choix « Origine », « MP3 320 », « MP3 192 » et « MP3 128 » ;
  - « Actualiser » ;
  - « <n> titres · il y a <durée> ».
- **Valeurs :**
  - synchronisation toutes les 6 h, et une nouvelle tentative toutes les 2 min sans réseau ;
  - `search3` paginé par `songCount=500` ;
  - début de lecture à 512 Kio reçus ou au fichier complet ;
  - 3 reprises réseau espacées de 1, 3 puis 10 s ;
  - au plus 2 téléchargements de streaming à la fois ;
  - plafond du cache de 500 Mo ;
  - icône nuage de 12 px en `p.dim` ;
  - opacité de 0,5 hors connexion.
- **Clés de qualité dans `Source.format` :** `None` pour Origine, puis `"mp3-320"`, `"mp3-192"` et `"mp3-128"`.

## Review Focus

1. **Une analyse des fichiers en plein streaming** ne doit ni retirer les titres distants de la bibliothèque ni couper la lecture. Test : Task 6, `scan_keeps_remote_tracks`.
2. **Supprimer une source** dont un titre est dans la file, ou en cours de lecture : ses titres quittent la file, la lecture passe au suivant ou s'arrête, et aucune ligne de la bibliothèque ne pointe vers elle. Test : Task 6, `removing_a_source_drops_its_remote_tracks`.
3. **Un serveur qui renvoie une page vide ou une erreur au milieu de la synchronisation** : l'ancienne copie reste en place, et rien n'est à moitié remplacé. Test : Task 2, `catalog_stops_at_first_error_without_partial_result`, et Task 6, `failed_sync_keeps_the_old_catalog`.
4. **Un saut au-delà des octets reçus, et une coupure réseau en cours de titre** : le saut attend sans erreur, la coupure reprend avec `Range`. Test : Task 4, `seek_past_received_waits` et `resumes_with_range_after_cut`.
5. **Un catalogue de plusieurs milliers d'albums** : `set_library` reste en dessous de 200 ms pour 20 000 titres distants. Test : Task 6, `merge_of_20k_remote_tracks_is_fast`, en version optimisée et marqué `#[ignore]` en debug si besoin.

---

### Task 1: Le modèle — titres distants, fusion du catalogue, dépôt en couches

**Files:**
- Modify: `crates/domain/src/entities/track.rs`
- Modify: `crates/domain/src/entities/player_state.rs`
- Create: `crates/application/src/catalog.rs` (et `pub mod catalog;` dans `crates/application/src/lib.rs`)
- Create: `crates/application/src/layered_repository.rs`
- Test: `crates/application/tests/catalog.rs`

**Interfaces:**
- Produces :
  - `Track.remote: Option<RemoteRef>`, avec `#[serde(default)]`. Chaque constructeur existant met `None`.
  - `PlayerState.loading: bool`, à `false` par défaut.
  - `catalog::remote_track_id(r: &RemoteRef) -> TrackId` : UUID v5 sur `remote:<source>/<item>`, avec `NAMESPACE_URL`.
  - `catalog::to_track(t: &RemoteTrack) -> Track` : `path` vide, `remote: Some(t.r#ref)`, `year` et `genre` à `None`.
  - `catalog::merge(local: &[Track], remote: &[RemoteTrack], downloaded: &dyn Fn(&RemoteRef) -> bool) -> Vec<Track>` : renvoie les titres distants **à ajouter** (les locaux ne changent pas).
  - `LayeredRepository::new(local: Arc<RwLock<dyn TrackRepository>>, remote: Arc<RwLock<HashMap<TrackId, Track>>>) -> Self`, qui implémente `TrackRepository`.
    - `find_by_id` cherche dans `local`, puis dans `remote`.
    - Toutes les autres méthodes délèguent à `local`.
  - `pub type RemoteTracks = Arc<RwLock<HashMap<TrackId, Track>>>;` dans `layered_repository.rs`.

- [ ] **Step 1 : écrire les tests qui échouent**, dans `crates/application/tests/catalog.rs` :
  - `remote_ids_are_stable_and_distinct` : la même ref donne le même id, deux items donnent deux ids, et l'id diffère de `TrackId::from_path("remote:<s>/<i>")`.
  - `downloaded_remote_tracks_are_hidden` : `merge` avec `downloaded` qui renvoie vrai pour `t1` ne renvoie pas `t1`.
  - `remote_tracks_join_the_local_album_and_hide_duplicates` :
    - en local, l'album « Marées » de « Nova Lune » a le titre 1 « Sel » ;
    - à distance, « marees » de « NOVA LUNE » a « Sel » n°1 et « Phare » n°2 ;
    - `merge` ne renvoie que « Phare », avec `album == "Marées"` et `artist == "Nova Lune"`. Les champs du titre distant prennent ceux de l'album local qu'il rejoint, pour tomber dans la même clé d'album de `set_library`.
  - `remote_album_without_local_match_is_kept_whole` : tous les titres sont renvoyés.
  - `layered_repository_finds_remote_after_local` : `find_by_id` trouve un titre local et un titre distant, et `count` ne compte que les titres locaux.
- [ ] **Step 2 : lancer les tests.** Attendu : FAIL, `catalog` n'existe pas.
- [ ] **Step 3 : implémenter.** Pour la comparaison des clés d'album, `merge` utilise la même normalisation que l'app : minuscules et accents retirés. Recopier `normalize` de `crates/app/src/state.rs` dans `catalog::normalize`, puis faire appeler cette version par `state.rs` pour qu'il n'y en ait qu'une.
- [ ] **Step 4 : lancer toute la suite.** Attendu : PASS, et clippy propre.
- [ ] **Step 5 : committer** `feat(bibliothèque): titres distants dans le modèle et fusion du catalogue`.

### Task 2: Le port des sources — catalogue et flux, implémentés pour Subsonic

**Files:**
- Modify: `crates/application/src/ports/music_source_port.rs`
- Modify: `crates/infrastructure/src/remote/subsonic.rs`
- Test: `crates/infrastructure/src/remote/subsonic.rs` (module de tests existant) et `crates/application/tests/downloads.rs` (fausse source)

**Interfaces:**
- Produces, avec des implémentations par défaut pour que Bandcamp et les fausses sources compilent sans changement :
  - `fn catalog(&self, progress: &mut dyn FnMut(usize)) -> Result<Vec<RemoteTrack>, SourceError>`. Par défaut : `Ok(Vec::new())`. `progress` reçoit le nombre de titres lus jusque-là.
  - `fn open_stream(&self, track: &RemoteRef, from: u64) -> Result<StreamBody, SourceError>`. Par défaut : `Err(SourceError::NotFound)`.
  - `pub struct StreamBody { pub reader: Box<dyn Read + Send>, pub total: Option<u64>, pub ext: String }`, dans `music_source_port.rs`. `total` est la taille du fichier **entier** : la `Content-Length` plus `from`, ou la fin de `Content-Range`.
- **Subsonic :**
  - `catalog` : `search3` avec `query=""`, `artistCount=0`, `albumCount=0`, `songCount=500` et `songOffset=0,500,…`, jusqu'à une page de moins de 500 titres.
  - Si la première page est vide **et** que le serveur annonce des albums (`getAlbumList2`, `type=alphabeticalByName`, `size=500`, paginé), le repli lit chaque album par `album_tracks`.
  - La moindre erreur rend `Err`, sans résultat partiel.
  - `open_stream` : `stream.view?id=<item>`, avec `format=raw` si `source.format` vaut `None`, sinon `format=mp3&maxBitRate=<320|192|128>`.
    - Si `from > 0`, ajouter l'en-tête `Range: bytes=<from>-`. Un `200` reçu à la place d'un `206` alors que `from > 0` est une `SourceError::Server("reprise refusée")`.
    - `ext` vient du `Content-Type` : `audio/flac` → `flac`, `audio/mpeg` → `mp3`, `audio/ogg` → `ogg`, `audio/mp4` → `m4a`, et `mp3` sinon.
  - `SubsonicClient::new` lit `source.format` pour la qualité.

- [ ] **Step 1 : écrire les tests qui échouent.** Ils utilisent le même moyen que les tests Subsonic existants : un faux serveur HTTP local, s'il y en a un, sinon des fonctions `parse_*` pures plus une URL vérifiée par `stream_url(&self, item, quality) -> String`.
  - `catalog_reads_pages_until_a_short_one` : 500 puis 3 titres donnent 503 titres, et `progress` reçoit 500 puis 503.
  - `catalog_falls_back_to_albums_when_search_is_empty`.
  - `catalog_stops_at_first_error_without_partial_result`.
  - `stream_url_carries_the_quality` : `None` donne `format=raw` ; `"mp3-192"` donne `format=mp3` et `maxBitRate=192`.
  - `stream_errors_never_show_the_token` : le `Display` et le `Debug` de l'erreur ne contiennent ni `t=` ni `s=`.
- [ ] **Step 2 : lancer les tests.** Attendu : FAIL.
- [ ] **Step 3 : implémenter.**
- [ ] **Step 4 : lancer toute la suite.** Attendu : PASS, et clippy propre.
- [ ] **Step 5 : committer** `feat(subsonic): catalogue complet et flux de lecture`.

### Task 3: La copie locale du catalogue

**Files:**
- Create: `crates/infrastructure/src/persistence/catalog_store.rs` (et ajouter-le au `mod.rs`)
- Test: dans le même fichier

**Interfaces:**
- Produces :
  - `pub struct Catalog { pub synced_at: u64 /* secondes UNIX */, pub tracks: Vec<RemoteTrack> }`, qui dérive `Serialize` et `Deserialize`.
  - `CatalogStore::new(dir: PathBuf) -> Self` ;
  - `load(&self, source: &SourceId) -> Option<Catalog>` : `None` si le fichier est absent ou illisible ;
  - `save(&self, source: &SourceId, c: &Catalog) -> io::Result<()>` : écrit dans `catalog-<source>.json.part`, puis renomme ;
  - `remove(&self, source: &SourceId)`.
- [ ] **Step 1 : écrire les tests** `roundtrip`, `corrupt_file_reads_as_none`, `remove_deletes_the_file` et `save_is_atomic`. Pour ce dernier : un `.part` laissé là n'est pas lu par `load`.
- [ ] **Step 2 : lancer les tests.** Attendu : FAIL.
- [ ] **Step 3 : implémenter.**
- [ ] **Step 4 : lancer les tests.** Attendu : PASS.
- [ ] **Step 5 : committer** `feat(catalogue): copie locale par source`.

### Task 4: Le cache de streaming et la lecture d'un fichier qui grossit

**Files:**
- Create: `crates/application/src/ports/media_resolver_port.rs` (et ajouter-le au `mod.rs`)
- Create: `crates/infrastructure/src/remote/stream_cache.rs`
- Modify: `crates/infrastructure/src/audio/rodio_player.rs`
- Test: dans `stream_cache.rs`, avec une fausse `MusicSourcePort` qui sert des octets par morceaux, peut couper le flux et suit le `from` reçu

**Interfaces:**
- Produces (port, dans `application`) :
  ```rust
  pub enum Resolved { Ready(PathBuf), Pending, Failed(String) }
  pub trait MediaResolver: Send + Sync {
      /// Starts (or finds) the cached file of a remote track.
      fn resolve(&self, track: &Track) -> Resolved;
      /// The next track of the queue, fetched once the current one is complete.
      fn prefetch(&self, next: Option<&Track>);
  }
  ```
- Produces (`StreamCache`, dans `infrastructure`) :
  - `StreamCache::new(dir: PathBuf, cap_bytes: u64) -> Arc<Self>` ;
  - `set_client(&self, source: SourceId, client: Arc<dyn MusicSourcePort>)` ;
  - `forget_source(&self, source: &SourceId)` : arrête ses téléchargements et vide ses fichiers ;
  - `open_reader(&self, path: &Path) -> Option<GrowingReader>` (`GrowingReader: Read + Seek + Send + Sync + 'static`, défini dans `stream_cache.rs`) : `None` si le chemin n'est pas en cours de téléchargement ;
  - `impl MediaResolver for StreamCache`.
- **Chemin de cache :** `<dir>/<hex de sha-free hash de "<source>/<item>">.<ext>`. Utiliser `std::hash::DefaultHasher`, sur 16 caractères hexadécimaux. `ext` vient du premier `StreamBody`. Tant qu'il n'est pas connu, on écrit dans `<hash>.part`, puis on renomme dès l'arrivée des en-têtes et avant tout `Ready`.
- **Comportement :**
  - `resolve` renvoie `Ready` dès que 512 Kio sont écrits, ou que le fichier est complet.
  - Un fichier déjà complet dans le cache donne `Ready` sans réseau, et son heure de dernière lecture est mise à jour.
  - Au plus 2 téléchargements à la fois. Le `prefetch` attend la fin du titre en cours.
  - **Coupure :** reprise par `open_stream(ref, reçu)`, jusqu'à 3 essais après 1, 3 puis 10 s. Après le troisième échec, `resolve` renvoie `Failed("<titre> : lecture impossible (réseau)")`, et le lecteur ouvert renvoie une erreur `io` qui fait finir le titre.
  - **Plafond :** après chaque fichier complet, si le dossier dépasse `cap_bytes`, les fichiers les plus anciennement lus sont supprimés, sauf celui en cours et le suivant.
- **Lecteur d'un fichier en cours :** il implémente `Read + Seek` et `symphonia`'s `MediaSource` (`is_seekable() == true`, `byte_len() == total`). Une lecture ou un saut au-delà des octets reçus attend sur un `Condvar`, sans attente active.
- **`RodioPlayer`** gagne `with_stream_cache(self, cache: Arc<StreamCache>) -> Self`. Dans `open_sink`, il appelle `cache.open_reader(path)`, et seulement sinon `File::open`.

- [ ] **Step 1 : écrire les tests qui échouent :**
  - `ready_after_512_kib_then_complete` ;
  - `complete_file_is_ready_without_network` ;
  - `reader_waits_for_bytes_then_reads_all` : le lecteur, lancé sur un autre fil, lit exactement les octets servis ;
  - `seek_past_received_waits` ;
  - `resumes_with_range_after_cut` : la fausse source voit `from == octets reçus`, et le fichier final est identique à l'original ;
  - `fails_after_three_retries` : utiliser des délais injectables, pour que le test ne dure pas 14 s ;
  - `prefetch_waits_for_the_current_track` ;
  - `cap_evicts_oldest_but_not_current_or_next` ;
  - `forget_source_removes_its_files`.
- [ ] **Step 2 : lancer les tests.** Attendu : FAIL.
- [ ] **Step 3 : implémenter.** Les délais de reprise sont un champ de `StreamCache`, `[1, 3, 10]` secondes par défaut, que les tests remplacent par des millisecondes.
- [ ] **Step 4 : lancer toute la suite.** Attendu : PASS, et clippy propre.
- [ ] **Step 5 : committer** `feat(streaming): cache progressif et lecture pendant le téléchargement`.

### Task 5: Le lecteur — titres distants, chargement et ajout à la file

**Files:**
- Modify: `crates/application/src/usecases/player_usecase.rs` (pas de rustfmt)
- Modify: `crates/domain/src/entities/queue.rs` (si `add` ne gère pas l'ordre mélangé)
- Test: `crates/application/tests/player.rs`

**Interfaces:**
- Consumes : `MediaResolver` et `Resolved` (Task 4), `Track.remote` et `PlayerState.loading` (Task 1).
- Produces :
  - `PlayerUseCase::set_resolver(&mut self, r: Arc<dyn MediaResolver>)`.
  - **Pour un titre distant, `play_track`** appelle `resolve` :
    - `Ready(p)` lance la lecture de `p` ;
    - `Pending` met `status = Playing`, `loading = true` et `position = 0`, sans appeler `audio.play` ;
    - `Failed(m)` enregistre `m` et passe au titre suivant, comme `handle_finished`.
  - **`tick`**, quand `loading` est vrai et le statut `Playing`, appelle de nouveau `resolve` : `Ready` lance la lecture et remet `loading` à faux ; `Failed` se traite comme plus haut. Si le statut est `Paused`, rien ne se passe.
  - **`announce_next`** appelle aussi `resolver.prefetch(next)` quand le titre suivant est distant.
  - `PlayerUseCase::take_error(&mut self) -> Option<String>`.
  - **`PlayerUseCase::enqueue(&mut self, ids: Vec<TrackId>)`** ajoute les titres en fin de file, dans l'ordre et sans couper la lecture. Si rien ne joue (`Stopped` et pas de titre en cours), il lance le premier titre ajouté. En mode aléatoire, les titres ajoutés vont après le titre en cours, dans l'ordre donné.
  - **Un titre local** suit exactement le chemin d'aujourd'hui.
- [ ] **Step 1 : écrire les tests qui échouent.** Ils utilisent un faux résolveur scripté et la fausse sortie audio existante des tests.
  - `remote_track_loads_then_plays_on_tick` ;
  - `failed_remote_track_skips_to_next_and_reports` ;
  - `pause_while_loading_waits` ;
  - `prefetch_is_told_the_next_remote_track` ;
  - `enqueue_appends_without_interrupting` ;
  - `enqueue_starts_when_stopped` ;
  - `enqueue_in_shuffle_goes_after_current` ;
  - `local_tracks_never_touch_the_resolver`.
- [ ] **Step 2 : lancer les tests.** Attendu : FAIL.
- [ ] **Step 3 : implémenter.**
- [ ] **Step 4 : lancer toute la suite.** Attendu : PASS.
- [ ] **Step 5 : committer** `feat(lecteur): titres distants, chargement et ajout à la file`.

### Task 6: L'app — catalogue dans la bibliothèque, synchronisation, filtre, hors connexion

**Files:**
- Modify: `crates/app/src/lib.rs` (services)
- Modify: `crates/app/src/state.rs` (pas de rustfmt)
- Modify: `crates/app/src/session.rs`, si la boucle de lecture d'arrière-plan doit faire remonter `take_error`
- Modify: `crates/app/src/folder_tree.rs`
- Modify: `crates/app/src/cast/mod.rs`, selon ce que `cast_to` exige
- Test: `crates/app/src/tests.rs`

**Interfaces:**
- Consumes : Tasks 1 à 5.
- **Services :** `Services` gagne :
  - `remote_tracks: RemoteTracks` ;
  - `stream_cache: Arc<StreamCache>`, dans `<dossier de cache de l'app>/stream`, avec 500 Mo, soit `500 * 1024 * 1024` ;
  - `catalogs: CatalogStore`, dans le dossier de configuration.
  - Le `PlayerUseCase` reçoit un `LayeredRepository` (dépôt local et `remote_tracks`) et `set_resolver(stream_cache)`. `RodioPlayer` est construit avec `with_stream_cache`.
  - `LibraryUseCase` garde le dépôt local seul.
- **État de l'app :**
  - `catalogs: HashMap<SourceId, Catalog>` ;
  - `syncing: HashSet<SourceId>` ;
  - `online: bool`, à vrai au départ ;
  - `library_filter: LibraryFilter { All, Local }`, retenu dans le réglage `library-filter` (`load_setting` / `save_setting`, valeurs `"all"` et `"local"`).
- **Messages :**
  - `Msg::CatalogLoaded(SourceId, Catalog)` : lecture depuis le disque, au démarrage, sur un fil ;
  - `Msg::CatalogSynced(SourceId, Result<Catalog, SourceError>)`.
- **`set_library(local)`** :
  1. calcule `catalog::merge(local, tous les catalogues Subsonic, |r| index.contains_ref(r).is_some())` ;
  2. ajoute ces titres à `self.tracks`, puis remplit `remote_tracks` avec eux en remplaçant tout ;
  3. le reste (albums, artistes, recherche) se fait comme aujourd'hui.
  - **Ajouts au modèle :** `Album` gagne `has_local: bool`, et `App` gagne `is_remote(i: usize) -> bool`.
  - **Le filtre `Local`** masque, dans les pages Albums et Artistes et dans la recherche, les titres distants et les albums dont `has_local` est faux.
- **Synchronisation** (`sync_catalog(source)`, sur un fil, une seule à la fois par source) :
  - quand : au démarrage après le chargement disque, à l'ajout ou à la modification d'une source Subsonic, par « Actualiser », et dans `poll` quand `synced_at` a plus de 6 h ;
  - si `online` est faux, une tentative toutes les 2 min ;
  - **réussite :** `catalogs.save`, remplacement en mémoire, `online = true` et `reload_library` ;
  - **échec :** le catalogue reste. `online = false` si l'erreur est `SourceError::Unreachable`. Le toast n'apparaît que si l'utilisateur a appuyé sur « Actualiser ».
  - Seules les sources `SourceKind::Subsonic` sont synchronisées.
- **Sources :** `stream_cache.set_client(id, client)` pour chaque source Subsonic, au démarrage et à chaque ajout ou modification.
  - **Changement de qualité :** `forget_source` vide le cache de la source.
  - **Suppression d'une source :** `forget_source`, `catalogs.remove`, retrait de ses titres de la file du lecteur (avec arrêt ou passage au suivant si l'un joue), puis `reload_library`.
- **`play_queue`, `play_track` et `enqueue`** passent les ids sans distinction. Après chaque `tick`, `take_error` devient un toast.
  - **Hors connexion :** toucher un titre distant affiche « Hors connexion » et ne lance rien.
- **Cast :** `cast_to` refuse, avec le toast « Cast des titres en streaming : bientôt », si la file du lecteur contient un titre distant.
- **Garde-fous sur `track.path`** : `folder_tree::build` ignore les titres distants ; `path_key`, la suppression, `artwork` (la pochette d'un titre distant passe par `remote_cover(source, cover)` du `RemoteTrack`), la recherche de titre par fichier du cast et `index_contains` ne les reçoivent jamais. Pour les trouver, chercher tous les `.path` de `crates/app/src` et les vérifier un à un.
- [ ] **Step 1 : écrire les tests qui échouent**, avec la `FakeSource` existante, qui gagne `catalog` et `open_stream` :
  - `catalog_tracks_show_in_albums` ;
  - `local_filter_hides_remote_only_albums` ;
  - `scan_keeps_remote_tracks` ;
  - `failed_sync_keeps_the_old_catalog` ;
  - `removing_a_source_drops_its_remote_tracks` ;
  - `downloaded_remote_track_shows_once` ;
  - `offline_tap_on_remote_track_toasts` ;
  - `cast_refuses_a_queue_with_remote_tracks` ;
  - `filter_is_remembered` ;
  - `merge_of_20k_remote_tracks_is_fast` (sous 200 ms ; `#[ignore]` si le profil debug ne le tient pas, avec le résultat de `--release --ignored` noté dans le rapport).
- [ ] **Step 2 : lancer les tests.** Attendu : FAIL.
- [ ] **Step 3 : implémenter.**
- [ ] **Step 4 : lancer toute la suite.** Attendu : PASS, et clippy propre.
- [ ] **Step 5 : committer** `feat(streaming): catalogue des serveurs dans la bibliothèque`.

### Task 7: L'interface — nuage, filtre, chargement, ajout à la file, sources

**Files:**
- Modify: `crates/app/src/icons.rs` (nouvelle icône `CLOUD`, même format que les autres)
- Modify: `crates/app/src/ui/library.rs` (Albums, Artistes, page d'album)
- Modify: les fichiers d'interface du lecteur et de la barre de lecture qui affichent la position
- Modify: `crates/app/src/ui/sources.rs`
- Modify: `crates/app/src/state.rs` (formulaire de source, pas de rustfmt)
- Test: `crates/app/src/tests.rs` (tests d'interface sans fenêtre, comme les existants)

**Interfaces:**
- Consumes : `Album.has_local`, `App::is_remote`, `App.library_filter`, `App.online`, `PlayerState.loading` et `PlayerUseCase::enqueue` (Tasks 5 et 6).
- **Clés à créer** (les tests les cherchent) :
  - `albums/filter/all`, `albums/filter/local`, `artists/filter/all` et `artists/filter/local` ;
  - `album/enqueue` ;
  - `track/<i>/cloud` ;
  - `sources/<id>/refresh` ;
  - `source-form/quality/<clé>`, où `<clé>` vaut `raw` pour Origine et la clé de qualité sinon.
- **Ce que voit l'utilisateur :**
  - **Le nuage** (12 px, `p.dim`) est placé après le titre d'un album sans titre local, et après chaque titre distant.
  - **Hors connexion :** les vignettes et les lignes distantes passent à une opacité de 0,5.
  - **Les pastilles** « Tout » et « Sur l'appareil » sont en tête des pages Albums et Artistes, dans le style des pastilles existantes.
  - **« Ajouter à la file »** est un bouton à côté de « Lire » sur la page d'un album. Sur un titre, c'est l'appui long (téléphone) ou le clic droit (ordinateur), qui ouvre le menu existant s'il y en a un, sinon une entrée unique. Toasts : « Ajouté à la file » pour 1 titre, « <n> titres ajoutés à la file » pour plusieurs.
  - **Pendant le chargement**, la barre de lecture affiche « Chargement… » à la place de la position.
  - **Page d'un album qui contient au moins un titre distant :** le bouton de téléchargement existant des pages de serveur y apparaît aussi. Il appelle `download_album(source, RemoteRef { source, item: album_id })`, avec `album_id` tiré du `RemoteTrack` du premier titre distant.
  - **Formulaire Subsonic :** sélecteur « Qualité en streaming » (Origine, MP3 320, MP3 192, MP3 128), dans le style du sélecteur de format Bandcamp.
  - **Ligne d'une source Subsonic :** « <n> titres · il y a <durée> », avec la durée en « min », « h » ou « j » arrondie vers le bas, et « à l'instant » sous une minute. Un bouton « Actualiser » est à côté ; pendant une synchronisation, il affiche « Actualisation… » et ne répond pas.
- [ ] **Step 1 : écrire les tests qui échouent :**
  - `cloud_marks_remote_albums_and_tracks` ;
  - `filter_pills_switch_the_albums_page` ;
  - `enqueue_button_adds_the_album` ;
  - `loading_shows_chargement` ;
  - `offline_dims_remote_tiles` ;
  - `source_row_shows_count_and_age` (pour 12 430 titres synchronisés il y a 2 h 10, on attend « 12 430 titres · il y a 2 h » ; l'espace des milliers est l'espace insécable fine U+202F, comme ailleurs dans l'app s'il y en a, sinon une espace simple) ;
  - `quality_selector_saves_the_format`.
- [ ] **Step 2 : lancer les tests.** Attendu : FAIL.
- [ ] **Step 3 : implémenter.**
- [ ] **Step 4 : lancer toute la suite.** Attendu : PASS, et clippy propre. Construire l'APK Android : `ANDROID_HOME=~/Android/Sdk PATH=/tmp/claude-1000/s/901919524709/scratchpad/bin:/tmp/claude-1000/s/901919524709/scratchpad/kotlin/kotlinc/bin:$PATH bash scripts/android-build.sh`. Attendu : APK construit.
- [ ] **Step 5 : committer** `feat(streaming): nuage, filtre, ajout à la file et réglages des sources`.
