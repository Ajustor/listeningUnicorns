# Sources Jamendo et Internet Archive Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Ajouter Jamendo et Internet Archive comme sources qu'on explore, écoute en streaming, ajoute à la bibliothèque album par album, télécharge et caste (v0.11.0).

**Architecture:** Deux nouveaux clients `MusicSourcePort` dans `infrastructure::remote`, testés contre de faux serveurs tiny_http. Leur « catalogue » est l'ensemble des albums que l'utilisateur a ajoutés : une liste par source, persistée, relue par une fonction de l'application. L'app branche les deux types dans le formulaire des sources, dans la page d'une source (« Populaires ») et dans la page d'un album (« Lire », « Ajouter à la file », « Ajouter à la bibliothèque »). Le streaming, le cast et les téléchargements existants servent tels quels.

**Tech Stack:** Rust (workspace : domain, application, infrastructure, app/Rune UI), ureq 2, serde_json, tiny_http (tests).

**Spec:** `docs/superpowers/specs/2026-12-14-jamendo-internet-archive-design.md`

## Global Constraints

- L'identifiant client Jamendo est un secret : rangé par `SourcesStore` comme un mot de passe. Il n'apparaît jamais dans les logs, les toasts, les messages d'erreur (`SourceError`), le `Debug` ni une URL affichée. Les URLs qui le portent ne sortent jamais du client.
- Internet Archive : la requête de recherche est toujours bornée à `mediatype:audio AND collection:(netlabels OR etree)`.
- Formats de téléchargement (clé stockée dans `Source.format`, libellé) :
  - Jamendo : `mp32` « MP3 » (défaut), `ogg` « Ogg Vorbis », `flac` « FLAC » ;
  - Internet Archive : `original` « Original » (défaut), `mp3` « MP3 ».
- Textes de l'interface, exacts :
  - « Populaires » ;
  - « Lire », « Ajouter à la file » ;
  - « Ajouter à la bibliothèque », « Retirer de la bibliothèque » ;
  - « Ajouté à la bibliothèque », « Retiré de la bibliothèque » ;
  - « Identifiant client Jamendo refusé » ;
  - « Identifiant client » (le champ) ;
  - « Gratuit à créer sur devportal.jamendo.com » (la ligne d'aide).
- Noms par défaut dans le formulaire : « Jamendo », « Internet Archive ».
- `whole_albums()` vaut faux pour les deux clients.
- Clients HTTP : `ureq` avec `timeout_connect(10 s)` et `timeout_read(30 s)`, et un User-Agent générique, comme les clients existants.
- Ne jamais lancer rustfmt sur `crates/app/src/state.rs`, `crates/app/src/update.rs`, `crates/app/src/ui/update.rs`, `crates/application/src/usecases/player_usecase.rs`, `crates/app/src/lib.rs` (ni `cargo fmt`). Les autres fichiers peuvent passer par `rustfmt <fichier>`.
- **Tests :**
  - ils ne touchent jamais le vrai `~/.config` ni `~/.cache` ;
  - commande : `T=/tmp/claude-1000/s/901919524709/scratchpad/testhome; HOME=$T XDG_CONFIG_HOME=$T/.config XDG_DATA_HOME=$T/.local/share XDG_CACHE_HOME=$T/.cache CARGO_HOME=/home/alexandre/.cargo RUSTUP_HOME=/home/alexandre/.rustup rtk proxy cargo test -q --workspace` ;
  - clippy : `CARGO_HOME=/home/alexandre/.cargo rtk proxy cargo clippy -q --workspace --all-targets -- -D warnings`.
- **Commits :**
  - sous l'identité git du dépôt, sans aucune mention d'IA (pas de Co-Authored-By, pas de Claude-Session) ;
  - ne jamais indexer `.claude/`, `CLAUDE.md`, `.remember/` ni `.superpowers/` ;
  - pas de push.

## Review Focus

- Internet Archive renvoie des caractères de contrôle bruts dans les chaînes JSON (relevé sur une vraie réponse) : l'analyse doit réussir quand même (test en Tâche 3).
- `creator` d'Internet Archive est tantôt une chaîne, tantôt une liste, tantôt absent : chaque cas donne un artiste lisible (« Artiste inconnu » si absent) (test en Tâche 3).
- Un titre Jamendo dont `audiodownload_allowed` vaut faux se lit en streaming, mais son téléchargement rend `SourceError::NotFound`, sans fichier vide (test en Tâche 2).
- Une erreur Jamendo (`headers.status == "failed"`) ne fait jamais apparaître l'identifiant client dans le message (test en Tâche 2).
- Synchroniser une source dont un album ajouté a disparu (404) garde les anciens titres de cet album ; une coupure réseau fait échouer la synchro sans rien écraser (test en Tâche 4).

---

### Task 1: Types de source et port

**Files:**
- Modify: `crates/domain/src/entities/source.rs` (enum `SourceKind`)
- Modify: `crates/application/src/ports/music_source_port.rs`
- Modify: `crates/app/src/state.rs` (`client()`, `whole_albums()`, `streams()`, `SourceForm::with_kind`, les `match` sur `SourceKind`)
- Modify: `crates/app/src/ui/sources.rs` (la ligne de description d'une source)

**Interfaces:**
- Produces:
  - `SourceKind::Jamendo` et `SourceKind::InternetArchive` (serde par défaut : `"Jamendo"`, `"InternetArchive"`) ;
  - `MusicSourcePort::featured(&self) -> Result<Vec<RemoteAlbum>, SourceError>`, qui vaut `Ok(Vec::new())` par défaut ;
  - `fn streams(kind)`, vrai pour les quatre types ;
  - `pub fn discovery(kind: &SourceKind) -> bool` dans `state.rs`, vrai pour Jamendo et Internet Archive.

- [ ] **Step 1:** Write the failing tests.
  - `source.rs` : `new_kinds_round_trip`. `SourceKind::Jamendo` et `SourceKind::InternetArchive` se sérialisent en `"\"Jamendo\""` et `"\"InternetArchive\""`, puis se relisent.
  - `music_source_port.rs`, dans le test `Minimal` existant : `assert_eq!(port.featured(), Ok(vec![]))`.
- [ ] **Step 2:** Run them and check they fail to compile.
- [ ] **Step 3:** Add the variants, `featured`, `discovery` and `streams`.
  - Dans `client()`, ces deux types renvoient `None` en attendant les Tâches 2 et 3. Laisse un `// Tâche 5` sur la ligne.
  - Dans `sources.rs`, la ligne de description vaut « Jamendo » ou « Internet Archive ».
  - `SourceForm::with_kind` donne les noms par défaut « Jamendo » et « Internet Archive ».
- [ ] **Step 4:** Run the full suite and clippy. Expected: green.
- [ ] **Step 5:** Commit `feat(sources): types Jamendo et Internet Archive`.

### Task 2: Client Jamendo

**Files:**
- Create: `crates/infrastructure/src/remote/jamendo.rs` (client et tests `#[cfg(test)]`)
- Modify: `crates/infrastructure/src/remote/mod.rs` (`pub mod jamendo;`)
- Reuse for the tests: the fake server of `remote/bandcamp/fake.rs` (`Req`, `Reply`, its routes). Make it `pub(crate)` from a place both modules can reach, without changing its behaviour.

**Interfaces:**
- Produces:
  - `pub struct JamendoClient` ;
  - `JamendoClient::new(source: &Source, client_id: String) -> Self` ;
  - `JamendoClient::with_bases(source: &Source, client_id: String, api: &str, storage: &str) -> Self`, pour les tests ;
  - `pub const FORMATS: [(&str, &str, &str); 3] = [("mp32", "MP3", "mp3"), ("ogg", "Ogg Vorbis", "ogg"), ("flac", "FLAC", "flac")]`, au format (clé, libellé, extension), comme `bandcamp::FORMATS` ;
  - `impl Debug` qui n'affiche jamais `client_id`.
- **Références :**
  - `RemoteRef.item` d'un artiste, d'un album et d'un titre = l'`id` Jamendo, en chaîne.
  - `RemoteTrack.album_id = Some(<album id>)`.
  - `RemoteTrack.cover` et `RemoteAlbum.cover` = `Some(<album id>)`.
  - `cover(id, size)` va chercher `<storage-ou-usercontent>?type=album&id=<id>&width=<size>`. Le constructeur choisit l'hôte, qui doit pouvoir pointer sur le faux serveur.
- **Port :**
  - `ping` : `albums?limit=1`.
  - `artists` : `Ok(vec![])`, car le catalogue est trop grand.
  - `featured` : `albums?order=popularity_week&limit=50`.
  - `search(q)` : les trois requêtes de la spec (`artists?namesearch`, `albums?namesearch`, `tracks?search`).
  - `artist_albums` : `albums?artist_id=<id>&limit=200`.
  - `album_tracks` : `tracks?album_id=<id>&limit=200&order=position&audioformat=mp32&audiodlformat=<format>`.
  - `open_stream(track, from)` et `download(track, …)` : retrouver le titre par `tracks?id=<id>&audioformat=mp32&audiodlformat=<format>`, puis lire `audio` (le flux, avec `Range: bytes=<from>-` si `from > 0`) ou `audiodownload`.
  - `StreamBody.ext` vaut `"mp3"`. L'extension d'un téléchargement vient de `FORMATS`.
  - `catalog` : celui par défaut (liste vide). La Tâche 4 s'en charge.
- **Erreurs :**
  - `headers.status == "failed"` donne `SourceError::Unauthorized("Identifiant client Jamendo refusé")` si `code` vaut 5, sinon `SourceError::Unreachable(<error_message>)`.
  - L'erreur ne contient jamais l'URL. Si `SourceError` n'a pas de variante adaptée, utilise la plus proche qui existe et note ton choix dans le rapport.

- [ ] **Step 1:** Write the failing tests, each against a fake server serving fixed JSON shaped like the spec's fields.
  - `featured_lists_popular_albums` : la requête porte `order=popularity_week` ; deux albums sont rendus, avec `artist`, `title`, `year` (tiré de `releasedate` « 2019-05-01 » → 2019) et `cover`.
  - `album_tracks_maps_fields` : `title`, `artist`, `album`, `track_number` (depuis `position`), `duration` (secondes) et `album_id`. `suffix` vaut `"mp3"`.
  - `search_queries_three_endpoints` : les trois chemins sont appelés, et les trois listes remplies.
  - `failed_status_hides_client_id` : le client a l'id `"SECRET123"` ; le faux serveur répond `{"headers":{"status":"failed","code":5,"error_message":"Your credential is not authorized."},"results":[]}`. `ping()` rend une erreur dont `to_string()` contient « Identifiant client Jamendo refusé » mais pas `SECRET123`.
  - `debug_hides_client_id` : `format!("{:?}", client)` ne contient pas `SECRET123`.
  - `open_stream_sends_range` : avec `from = 100`, la requête sur l'URL `audio` porte `Range: bytes=100-` et le corps est lu.
  - `download_refused_when_not_allowed` : avec `audiodownload_allowed: false`, `download` rend `Err(SourceError::NotFound)` et n'écrit rien dans `out`.
  - `download_uses_chosen_format` : une source au format `Some("flac")` demande `audiodlformat=flac`.
- [ ] **Step 2:** Run them and check they fail.
- [ ] **Step 3:** Implement `JamendoClient`.
- [ ] **Step 4:** Run the tests, the suite and clippy. Expected: green.
- [ ] **Step 5:** Commit `feat(sources): client Jamendo`.

### Task 3: Client Internet Archive

**Files:**
- Create: `crates/infrastructure/src/remote/internet_archive.rs` (client et tests)
- Modify: `crates/infrastructure/src/remote/mod.rs`

**Interfaces:**
- Produces:
  - `pub struct ArchiveClient` ;
  - `ArchiveClient::new(source: &Source) -> Self` ;
  - `ArchiveClient::with_base(source: &Source, base: &str) -> Self` : une seule base pour `advancedsearch.php`, `metadata/`, `download/` et `services/img/` ;
  - `pub const FORMATS: [(&str, &str); 2] = [("original", "Original"), ("mp3", "MP3")]`.
- **Références :**
  - Un album a pour `item` l'`identifier`.
  - Un artiste a pour `item` le nom du créateur.
  - Un titre a pour `item` `<identifier>/<nom du fichier original>`.
  - `album_id` et `cover` valent l'`identifier`.
- **Port :**
  - `ping` : une recherche avec `rows=1`.
  - `artists` : `Ok(vec![])`.
  - `featured` : la recherche bornée, triée `downloads desc`, avec `rows=50`.
  - `search(q)` :
    - albums : la recherche bornée `AND (<q échappé>)` ;
    - artistes : les créateurs distincts de ces albums, dans l'ordre d'apparition, avec `album_count` = le nombre d'albums trouvés de chacun ;
    - titres : vide.
  - `artist_albums(r)` : la recherche bornée `AND creator:"<nom échappé>"`.
  - `album_tracks` : `metadata/<identifier>`, avec les règles de la spec (originaux audio ; titre, numéro, durée ; tri ; artiste).
  - `open_stream` : `download/<identifier>/<nom encodé>`, en préférant le dérivé `VBR MP3` de cet original s'il existe, avec `Range` si `from > 0`. `ext` vient de l'extension du fichier servi.
  - `download` : le fichier original si le format vaut `original` (ou `None`), sinon le dérivé MP3 s'il existe, sinon l'original. L'extension est celle du fichier servi.
  - `cover(id, _)` : `services/img/<id>`.
- **Échappement Lucene :** fais-en une fonction `escape_query(q: &str) -> String` qui préfixe d'un `\` chacun de `+ - & | ! ( ) { } [ ] ^ " ~ * ? : \ /`.
- **JSON :** analyse avec `serde_json::Deserializer::from_str(..)`. Si les caractères de contrôle le font échouer, remplace d'abord chaque caractère de contrôle brut par une espace.

- [ ] **Step 1:** Write the failing tests against a fake server.
  - `featured_is_bounded_and_sorted` : la requête décodée contient `mediatype:audio AND collection:(netlabels OR etree)` et `downloads desc`.
  - `search_escapes_and_lists_creators` : la recherche `AC/DC: live` envoie `AC\/DC\: live`. Trois documents dont les `creator` valent `"A"`, `["B","C"]` et absent donnent les artistes `A` (1), `B` (1) et « Artiste inconnu » (1). Choix pour une liste : le premier nom.
  - `control_chars_in_json_are_tolerated` : un corps qui contient un `\u{0007}` brut dans un titre est lu sans erreur.
  - `album_tracks_keep_originals_only` : à partir de fichiers comme ceux de la spec (originaux `Flac` et `VBR MP3`, dérivés `Ogg Vorbis`, `PNG`, métadonnées), seuls les originaux audio restent. Ils sont triés par numéro (« 2/10 » → 2), avec une durée tirée de « 7266.58 » et de « 4:05 » (245 s).
  - `stream_prefers_mp3_derivative` : un original `track01.flac` avec un dérivé `track01.mp3` (`original: "track01.flac"`, format `VBR MP3`) donne une requête sur `/download/<id>/track01.mp3` et `ext == "mp3"`.
  - `download_original_by_default` : sans format, c'est `track01.flac` qui est demandé, avec l'extension `flac`.
  - `file_names_are_url_encoded` : un fichier `01 Ça va.mp3` est demandé à `/download/<id>/01%20%C3%87a%20va.mp3`.
- [ ] **Step 2:** Run them and check they fail.
- [ ] **Step 3:** Implement `ArchiveClient`.
- [ ] **Step 4:** Run the tests, the suite and clippy. Expected: green.
- [ ] **Step 5:** Commit `feat(sources): client Internet Archive`.

### Task 4: Albums ajoutés et leur catalogue

**Files:**
- Create: `crates/infrastructure/src/persistence/saved_albums_store.rs` (et sa déclaration dans `persistence/mod.rs`)
- Modify: `crates/application/src/catalog.rs`

**Interfaces:**
- Produces:
  - **Le magasin :**
    - `pub struct SavedAlbumsStore` ;
    - `SavedAlbumsStore::new(dir: PathBuf)` ;
    - `load(&self, source: &SourceId) -> Vec<RemoteAlbum>` (vide si absent ou illisible) ;
    - `save(&self, source: &SourceId, albums: &[RemoteAlbum]) -> std::io::Result<()>`, en écrivant dans `.part` puis en renommant, comme `CatalogStore::save` ;
    - `remove(&self, source: &SourceId)`.
    - Fichier : `saved-<uuid avec tirets>.json` dans `dir`.
  - **La synchro :** `pub fn saved_catalog(client: &dyn MusicSourcePort, saved: &[RemoteAlbum], previous: &[RemoteTrack], progress: &mut dyn FnMut(usize)) -> Result<Vec<RemoteTrack>, SourceError>`.
    - Pour chaque album, dans l'ordre : `client.album_tracks(&album.r#ref)`.
    - Sur `Err(SourceError::NotFound)`, l'album garde ses titres de `previous` (ceux dont `album_id == Some(album.r#ref.item)`).
    - Toute autre erreur rend `Err` tout de suite.
    - `progress` reçoit le nombre de titres réunis.
    - Un titre sans `album_id` reçoit celui de l'album demandé.

- [ ] **Step 1:** Write the failing tests.
  - `saved_albums_round_trip` : sauver deux albums puis les relire ; relire une source inconnue donne une liste vide ; après `remove`, le fichier n'existe plus. Utilise un `tempfile`/`tempdir`, jamais la vraie config.
  - `saved_catalog_concatenates_albums`, avec un faux port de test : deux albums donnent leurs titres dans l'ordre.
  - `saved_catalog_keeps_missing_album` : l'album 2 répond `NotFound` ; ses titres de `previous` sont gardés.
  - `saved_catalog_fails_on_network_error` : l'album 1 répond `Unreachable` ; le résultat est `Err(Unreachable(..))`.
- [ ] **Step 2:** Run them and check they fail.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the suite and clippy. Expected: green.
- [ ] **Step 5:** Commit `feat(sources): albums ajoutés à la bibliothèque et leur catalogue`.

### Task 5: Formulaire, clients et page d'une source

**Files:**
- Modify: `crates/app/src/state.rs`
  - `SourceForm` : les formats Jamendo et Internet Archive, le mot de passe exigé pour Jamendo comme pour Bandcamp, pas d'URL à saisir ;
  - l'enregistrement et le test de connexion du formulaire ;
  - `client()` ; `load_remote` ; `sync_catalog` ; la suppression d'une source.
- Modify: `crates/app/src/ui/sources.rs` (le bouton d'ajout par type, les champs du formulaire)
- Modify: `crates/app/src/ui/remote.rs` (`server_page`)
- Test: `crates/app/src/tests.rs`

**Interfaces:**
- Consumes:
  - `JamendoClient::new(&Source, String)`, `jamendo::FORMATS` ;
  - `ArchiveClient::new(&Source)`, `internet_archive::FORMATS` ;
  - `SavedAlbumsStore`, `saved_catalog` ;
  - `MusicSourcePort::featured` ; `discovery(kind)`.
- Produces:
  - `App::saved_albums: HashMap<SourceId, Vec<RemoteAlbum>>`, chargé avec les catalogues au lancement ;
  - `RemoteData::Featured(Vec<RemoteAlbum>)`, rangé dans `remote.albums`.
- **Comportement :**
  - **Formulaire :**
    - Réglages › Sources offre « Jamendo » et « Internet Archive » à côté des boutons existants.
    - Jamendo : un nom, l'identifiant client (champ « Identifiant client », masqué, la ligne d'aide « Gratuit à créer sur devportal.jamendo.com »), le format.
    - Internet Archive : un nom et le format. Il n'y a pas de secret : vérifie que `SourcesStore` accepte une source sans secret, et sinon range une chaîne vide.
    - `base_url` stocké : `https://api.jamendo.com` ou `https://archive.org`.
    - L'enregistrement teste la source avec `ping`, comme Subsonic.
  - **Clients :** un client neuf est construit à chaque appel, comme Subsonic.
  - **Page d'une source :** sans recherche, une source `discovery` charge `featured()` et l'affiche sous le titre de section « Populaires ». Les autres sources chargent `artists()`, comme aujourd'hui. Le sous-titre « Serveur » devient « Catalogue » pour une source `discovery`.
  - **Synchro :** pour une source `discovery`, `sync_catalog` appelle `saved_catalog(client, saved, previous, ..)`, `previous` étant les titres de la copie locale actuelle. Une source sans album ajouté ne fait pas de requête et produit un catalogue vide.
  - **Suppression d'une source :** `SavedAlbumsStore::remove` en plus de ce qui est supprimé aujourd'hui.

- [ ] **Step 1:** Write the failing tests in `tests.rs`, following the existing patterns (`client_override` with a fake port).
  - `jamendo_form_requires_client_id` : enregistrer le formulaire Jamendo sans identifiant client ne crée pas la source.
  - `archive_form_needs_no_secret` : le formulaire Internet Archive, juste nommé, crée une source de type `InternetArchive` avec `base_url == "https://archive.org"`.
  - `discovery_source_page_loads_featured` : la vue `View::Remote(id)` d'une source Jamendo, avec un faux port dont `featured` rend 2 albums, remplit `remote.albums` avec ces 2 albums et ne demande pas `artists()`.
  - `discovery_sync_reads_saved_albums` : avec un album ajouté et un faux port, la synchro produit les titres de cet album dans la bibliothèque, marqués distants.
  - `deleting_discovery_source_forgets_saved_albums` : après la suppression, `saved_albums` n'a plus la source.
- [ ] **Step 2:** Run them and check they fail.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the suite and clippy. Expected: green. Then build the APK and expect success: `ANDROID_HOME=~/Android/Sdk PATH=/tmp/claude-1000/s/901919524709/scratchpad/bin:/tmp/claude-1000/s/901919524709/scratchpad/kotlin/kotlinc/bin:$PATH bash scripts/android-build.sh`.
- [ ] **Step 5:** Commit `feat(sources): formulaire et pages de Jamendo et Internet Archive`.

### Task 6: Page d'un album : Lire, Ajouter à la file, Ajouter à la bibliothèque

**Files:**
- Modify: `crates/app/src/state.rs`
- Modify: `crates/app/src/ui/remote.rs` (`album_page`, `track_row`)
- Test: `crates/app/src/tests.rs`

**Interfaces:**
- Consumes:
  - `application::catalog::to_track` ;
  - `services().remote_tracks` et `publish_remote_tracks` (les titres tenus par le lecteur restent trouvables) ;
  - `App::saved_albums`, `SavedAlbumsStore`.
- Produces:
  - `App::play_remote(&mut self, tracks: &[RemoteTrack], index: usize)` ;
  - `App::enqueue_remote(&mut self, tracks: &[RemoteTrack])` ;
  - `App::toggle_saved_album(&mut self, source: SourceId, album: RemoteAlbum, tracks: &[RemoteTrack])` ;
  - `App::is_saved_album(&self, source: &SourceId, album: &RemoteRef) -> bool`.
- **Comportement :**
  - **Lire et Ajouter à la file :**
    - `play_remote` et `enqueue_remote` convertissent les titres par `to_track`.
    - Les titres qui ne sont pas encore dans `remote_tracks` y sont insérés, avec leurs pochettes dans `remote_covers` (même forme que `publish_remote_tracks`).
    - Ensuite, ils appellent `play_queue(ids, index)` ou `enqueue(ids)`, avec le toast d'`enqueue` existant.
    - Hors connexion, c'est le toast « Hors connexion » et rien d'autre, comme `play_list`.
    - Le titre de la page reste celui de la page (pas de navigation).
  - **Les boutons « Lire » et « Ajouter à la file »** apparaissent sur la page d'un album de toute source `streams_from`, avant « Tout télécharger ». Un appui sur une ligne de titre de cette page lit l'album à partir de ce titre.
  - **Ajouter à la bibliothèque :**
    - `toggle_saved_album` n'agit que pour une source `discovery`.
    - **Ajout :** l'album s'ajoute à `saved_albums` et est sauvé. Ses `tracks` (déjà chargés par la page) rejoignent `catalogs[source].tracks`, sans doublon de ref ; la copie locale est sauvée hors du fil de l'interface, comme dans `sync_catalog`. La bibliothèque se reconstruit (`rebuild_library`). Toast : « Ajouté à la bibliothèque ».
    - **Retrait :** l'album quitte la liste et ses titres (même `album_id`) quittent le catalogue. Le reste est symétrique ; toast : « Retiré de la bibliothèque ».
    - Le `RemoteAlbum` de l'album est retrouvé dans `remote.albums` de la page précédente si possible. Sinon, il est construit à partir du premier titre : `title = album`, `artist`, `cover`, `track_count = tracks.len()`, `year = None`.
  - **Le bouton** « Ajouter à la bibliothèque » ou « Retirer de la bibliothèque » s'affiche selon `is_saved_album`, pour une source `discovery` seulement.

- [ ] **Step 1:** Write the failing tests.
  - `play_remote_queues_unsaved_album` : sur une source Jamendo avec un faux port, `play_remote(&tracks, 1)` met dans la file du lecteur les deux `TrackId` de `to_track`, la position est 1, et les deux titres sont trouvables par `find_by_id` du lecteur.
  - `play_remote_offline_toasts` : avec `online = false`, la file ne change pas et le toast est « Hors connexion ».
  - `enqueue_remote_toasts_count` : deux titres donnent le toast « 2 titres ajoutés à la file ».
  - `save_album_adds_it_to_library` : après `toggle_saved_album`, `is_saved_album` est vrai, les titres sont dans la bibliothèque (un album avec la marque distante) et le toast est « Ajouté à la bibliothèque ». Un second appel le retire : il n'est plus dans la bibliothèque et le toast est « Retiré de la bibliothèque ».
  - `saved_album_survives_restart` : la liste est relue par un `SavedAlbumsStore` sur le même dossier temporaire.
  - `save_album_ignored_for_subsonic` : sur une source Subsonic, `toggle_saved_album` ne change rien.
- [ ] **Step 2:** Run them and check they fail.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the suite, clippy and the APK build. Expected: green.
- [ ] **Step 5:** Commit `feat(sources): lire, mettre en file et ajouter à la bibliothèque un album exploré`.
