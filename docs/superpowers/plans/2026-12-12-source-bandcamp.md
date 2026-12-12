# Source Bandcamp Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Ajouter Bandcamp comme type de source : parcourir sa collection d'achats et télécharger des albums entiers ou des titres achetés seuls, dans le format choisi.

**Architecture:**
- `SourceKind::Bandcamp` passe par le `MusicSourcePort` existant. Le port gagne des capacités « album entier » (`whole_albums`, `album_of`, `download_album`).
- Le `DownloadUseCase` gagne une tâche album. Elle produit un seul événement `FinishedAlbum` avec tous les fichiers.
- Le client `BandcampClient` (ureq) lit l'API non documentée de Bandcamp, garde la collection en cache 10 min et décompresse les ZIP.
- L'app choisit le client selon le type de source et dirige les téléchargements des sources `whole_albums()` vers des tâches album.
- Sur Android, une activité WebView récupère le cookie `identity`.

**Tech Stack:**
- Rust : ureq 2, serde_json, `zip` (nouvelle dépendance, `default-features = false, features = ["deflate"]`), tiny_http pour le faux serveur de test.
- Interface Rune.
- Kotlin sans AndroidX (`android.webkit.WebView`, `CookieManager`).

**Spec:** `docs/superpowers/specs/2026-12-12-source-bandcamp-design.md`

## Global Constraints

- **Secret :** le cookie `identity` n'apparaît jamais dans les logs, toasts, URLs affichées, messages d'erreur ni `Debug`. Les paramètres `sig=` et `token=` des URLs de téléchargement non plus.
- **Messages exacts :**
  - `Session Bandcamp expirée : reconnecte-toi` (cookie absent ou invalide, fan_id absent) ;
  - `Bandcamp a bloqué la connexion, réessaie plus tard` (page « Client Challenge » ou `_fs-ch-` dans le corps) ;
  - `format <format> indisponible sur Bandcamp` : le toast existant `Échec : <titre> (<erreur>)` ajoute le titre ;
  - `Lien Bandcamp expiré : recharge la collection` (`email-reauth-error` dans la page).
- **Formats :** clés Bandcamp et libellés, dans cet ordre, `flac` (défaut, quand `Source.format` vaut `None`) :

  | Clé | Libellé | Extension |
  |---|---|---|
  | `flac` | FLAC | flac |
  | `mp3-320` | MP3 320 | mp3 |
  | `mp3-v0` | MP3 V0 | mp3 |
  | `aac-hi` | AAC | m4a |
  | `vorbis` | Ogg Vorbis | ogg |
  | `alac` | ALAC | m4a |
  | `wav` | WAV | wav |
  | `aiff-lossless` | AIFF | aiff |

- **URLs :**
  - base `https://bandcamp.com` ;
  - pochettes `https://f4.bcbits.com/img/a<item_art_id>_<code>.jpg`, avec le code 2 (350 px) quand la taille demandée est ≤ 350, sinon 10 (1200 px) ;
  - collection : `POST /api/fancollection/1/collection_items` avec `{"fan_id", "count": 100, "older_than_token"}` ; le premier jeton vaut `"<unix_now>:0:a::"`.
- **Ignorés :** les éléments avec `item_type == "package"`, `is_preorder == true` ou `hidden == true`.
- **Forme des `RemoteRef.item` :**
  - artiste : `band:<band_name>` ;
  - album ou titre acheté seul : `<sale_item_type><sale_item_id>` (ex. `a123`, `t456`) ;
  - titre d'album : `<sale_item_type><sale_item_id>#<numéro>`.
- **Sources existantes :** les `sources.json` Subsonic existants doivent toujours se relire (`format` en `serde(default)`).
- **Tests :** `T=/tmp/claude-1000/s/901919524709/scratchpad/testhome; HOME=$T XDG_CONFIG_HOME=$T/.config XDG_DATA_HOME=$T/.local/share CARGO_HOME=/home/alexandre/.cargo RUSTUP_HOME=/home/alexandre/.rustup rtk proxy cargo test -q --workspace`. Clippy : `CARGO_HOME=/home/alexandre/.cargo rtk proxy cargo clippy -q --workspace --all-targets -- -D warnings`.
- **Formatage :** ne jamais lancer rustfmt sur `crates/app/src/state.rs`, `update.rs`, `ui/update.rs` ni `crates/application/src/usecases/player_usecase.rs`.
- **Commits :** identité git du dépôt, aucune mention d'IA. Ne jamais indexer `.claude/`, `CLAUDE.md`, `.remember/` ni `.superpowers/`. Ne pas lancer git avec le HOME de test.

## Review Focus

1. **ZIP piégé :** une entrée `../x.flac`, `a/b.flac` ou un chemin absolu est refusée, et rien n'est écrit hors du dossier de l'album. Test dans la Task 4.
2. **Annulation pendant un album :** le dossier se retrouve exactement comme avant. Ni `.part`, ni ZIP, ni fichiers déjà renommés ne restent. Test dans les Tasks 2 et 4.
3. **Album en partie déjà téléchargé :** les titres déjà dans l'index ne sont pas extraits une deuxième fois, sans « (2) ». Test dans la Task 4 (`skip`).
4. **Cookie collé avec le préfixe `identity=`, des espaces ou tout l'en-tête Cookie :** il est accepté et nettoyé. Test dans la Task 3 (`parse_identity`).
5. **Source supprimée pendant qu'un album arrive :** tous ses fichiers sont effacés (`Landed::Dropped`). Test dans la Task 5.

---

### Task 1: Domaine et port « album entier »

**Files:**
- Modify: `crates/domain/src/entities/source.rs` (`SourceKind`, `Source`)
- Modify: `crates/domain/src/errors.rs` (`SourceError`)
- Modify: `crates/application/src/ports/music_source_port.rs`
- Modify: `crates/application/src/offline_path.rs`
- Modify: every `Source { … }` literal (`rtk proxy grep -rn "Source {" crates`)

**Interfaces:**
- Produces:
  - `SourceKind::Bandcamp` ;
  - `Source.format: Option<String>` avec `#[serde(default)]` ;
  - `SourceError::Plain(String)` avec `#[error("{0}")]` : un message complet, déjà en français ;
  - dans `MusicSourcePort`, des méthodes par défaut :
    - `fn whole_albums(&self) -> bool { false }` ;
    - `fn album_of(&self, track: &RemoteRef) -> Option<RemoteAlbum> { None }` ;
    - `fn download_album(&self, album: &RemoteRef, dir: &Path, skip: &HashSet<RemoteRef>, progress: &mut dyn FnMut(u64, Option<u64>) -> bool) -> Result<Vec<(RemoteRef, PathBuf)>, SourceError> { Err(SourceError::NotFound) }` ;
  - `offline_path::album_dir(root: &Path, album: &RemoteAlbum) -> PathBuf` = `root/Serveurs/<source court>/<sanitize(artist)>/<sanitize(title)>` : le même dossier que `track_path`, pour l'artiste et l'album.
- Contrat de `download_album`, documenté sur la méthode :
  - écrire uniquement dans `dir` ;
  - ignorer les titres de `skip` ;
  - renvoyer les chemins finaux ;
  - en cas d'erreur ou d'annulation (`progress` renvoie `false` → `SourceError::Cancelled`), laisser `dir` comme avant l'appel.

- [ ] **Step 1: Write failing tests**
  - `source.rs` : `old_subsonic_json_reads_without_format`. Un JSON de `Source` sans `format` donne `format == None`, et `SourceKind::Bandcamp` fait l'aller-retour JSON.
  - `offline_path.rs` : `album_dir_matches_track_path_folder`. Pour un `RemoteAlbum` et un `RemoteTrack` de mêmes artiste, album et source, `track_path(..).parent() == Some(album_dir(..))`.
  - Port : `default_port_is_not_whole_albums`. Un faux port minimal renvoie `false`, `None` et `Err(NotFound)`.
- [ ] **Step 2: Run, expect FAIL** (compilation).
- [ ] **Step 3: Implement** the items above and fix every `Source { … }` literal (`format: None`).
- [ ] **Step 4: Run the workspace tests and clippy, expect PASS.**
- [ ] **Step 5: Commit.** Commit `feat(sources): type Bandcamp, format et téléchargement d'album au port`, together with the spec file and this plan.

### Task 2: Tâches album dans la file de téléchargements

**Files:**
- Modify: `crates/application/src/usecases/download_usecase.rs`
- Test: same file's tests module (or `crates/application/tests/` if the existing download tests live there; follow them)

**Interfaces:**
- Consumes: `MusicSourcePort::download_album` (Task 1).
- Produces:
  - `DownloadUseCase::enqueue_album(&self, source: Arc<dyn MusicSourcePort>, album: RemoteAlbum, skip: HashSet<RemoteRef>, dir: PathBuf) -> JobId` ;
  - `DownloadEvent::FinishedAlbum { id: JobId, files: Vec<(PathBuf, RemoteRef)> }`.
- Comportement :
  - `Queued.title` = `album.title` ;
  - `Progress` relaie les octets du ZIP ;
  - `cancel` / `cancel_all` font renvoyer `false` à `progress`, ce qui donne `Cancelled` ;
  - une erreur donne `Failed { title: album.title, error }`.
  - `Job` porte maintenant `enum What { Track(RemoteTrack), Album { album: RemoteAlbum, skip: HashSet<RemoteRef> } }`. Le chemin titre par titre ne change pas.

- [ ] **Step 1: Write failing tests**, using a fake port whose `download_album` writes two files and calls `progress` :
  - `album_job_reports_all_files` : un seul `FinishedAlbum` contenant 2 couples (chemin, ref), puis `Idle`.
  - `album_job_cancel_reports_cancelled` : `progress` attend un signal ; `cancel(id)` donne `Cancelled { id }` et `download_album` a vu `false`.
  - `album_job_error_is_failed_with_album_title` : `Err(Plain("x"))` donne `Failed { title: "<titre album>", error: "x" }`.
- [ ] **Step 2: Run, expect FAIL.**
- [ ] **Step 3: Implement.** Pour un album, `run` appelle `download_album(&album.r#ref, &dir, &skip, progress)`. Il n'y a pas de fichier `.part` à gérer de ce côté : c'est le contrat du port. Le gestionnaire de panique renvoie `Failed`.
- [ ] **Step 4: Run tests + clippy, expect PASS.**
- [ ] **Step 5: Commit** `feat(downloads): tâches « album entier »`.

### Task 3: Client Bandcamp, lecture de la collection

**Files:**
- Create: `crates/infrastructure/src/remote/bandcamp/mod.rs` (client, `MusicSourcePort`)
- Create: `crates/infrastructure/src/remote/bandcamp/parse.rs` (data-blob, entités HTML, `parse_identity`, éléments de collection)
- Create: `crates/infrastructure/src/remote/bandcamp/fake.rs` (`#[cfg(test)]`, faux serveur tiny_http sur `127.0.0.1:0`)
- Create: `crates/infrastructure/examples/bandcamp_probe.rs`
- Modify: `crates/infrastructure/src/remote/mod.rs`

**Interfaces:**
- Consumes: Task 1 types.
- Produces:
  - `pub struct BandcampClient` ;
  - `BandcampClient::new(source: &Source, identity: String) -> Self` (bases réelles) ;
  - `BandcampClient::with_bases(source: &Source, identity: String, site: &str, art: &str) -> Self` pour les tests ;
  - `pub fn parse_identity(input: &str) -> Option<String>` ;
  - `pub const FORMATS: [(&str, &str, &str); 8]` (clé, libellé, extension, dans l'ordre des Global Constraints) ;
  - `pub fn format_label(key: &str) -> &'static str`.
- Comportement :
  - **Requêtes :** chacune envoie `Cookie: identity=<valeur>` et un User-Agent de navigateur courant (Firefox récent sous Linux). Délais : 10 s pour la connexion, 30 s pour la lecture.
  - **Réponses en erreur :** le corps est examiné : la page de défi donne `Plain(CHALLENGE)`, l'absence de fan_id donne `Plain(AUTH)`, une erreur de transport donne `Unreachable("bandcamp.com (…)")` sans URL.
  - **`ping` :** il charge le fan_id (`HomepageApp` → `pageContext.identity.fanId`, un entier > 0).
  - **Collection :**
    - Elle est chargée en entier (pagination jusqu'à une page vide ou un jeton inchangé), puis gardée dans un `Mutex<Option<(Instant, Collection)>>` pendant 10 min.
    - Les éléments ignorés (voir Global Constraints) sont filtrés.
    - Les titres d'un album viennent de `tracklists["<sale_item_type><sale_item_id>"]` quand la réponse en contient. Sinon, `album_tracks` charge la page de l'album (`item_url`) et lit `data-tralbum` → `trackinfo` (titre, `track_num`, `duration`). Le résultat est gardé dans le cache.
  - **Méthodes du port :**
    - `artists` regroupe par `band_name`, triés sans tenir compte de la casse. `album_count` = nombre d'achats.
    - `artist_albums` renvoie les albums de l'artiste, plus ses titres achetés seuls, chacun comme un `RemoteAlbum` d'un titre.
    - `search` est un filtre local, sans tenir compte de la casse, sur les noms d'artiste, les titres d'album et les titres de morceaux.
    - `cover(art_id, size)` renvoie l'URL de pochette des Global Constraints.
    - `whole_albums()` renvoie `true`.
    - `album_of` découpe `#n` et retrouve l'album dans le cache.
  - **`RemoteTrack.suffix` :** l'extension du format de la source.
  - **`Debug` :** écrit à la main, il n'affiche que l'id de la source et l'hôte.
  - **`bandcamp_probe` :** il lit `BANDCAMP_IDENTITY` dans l'environnement et affiche seulement `fan ok`, le nombre d'éléments, d'albums et de titres, ou le message d'erreur. Jamais le cookie.

- [ ] **Step 1: Write failing tests** (against `fake.rs`):
  - `parse_identity_accepts_value_prefix_and_header`. `"abc%09def"`, `" identity=abc%09def "` et `"session=1; identity=abc%09def; js_logged_in=1"` donnent tous `Some("abc%09def")`. `""` et `"session=1"` donnent `None`.
  - `html_entities_are_decoded_in_blob` : `&quot;`, `&amp;`, `&lt;`, `&gt;`, `&#39;`.
  - `ping_reads_fan_id` ; `ping_without_fan_id_is_session_expired` (le message exact) ; `challenge_page_is_reported` (le message exact).
  - `collection_pages_until_empty_and_skips_packages_preorders_hidden` : 2 pages, 1 colis, 1 précommande et 1 élément caché ; on attend le bon nombre d'albums, et le faux serveur a reçu le jeton de la page 1 pour demander la page 2.
  - `artists_group_by_band_and_count`.
  - `album_tracks_from_tracklists_or_album_page` : un album a `tracklists`, l'autre est servi par une page `data-tralbum`.
  - `search_filters_locally`. Après le premier chargement, le compteur de requêtes du faux serveur ne bouge plus.
  - `debug_never_shows_identity` : `format!("{client:?}")` ne contient pas le cookie. Toute erreur d'un appel raté ne le contient pas non plus.
- [ ] **Step 2: Run, expect FAIL.**
- [ ] **Step 3: Implement.** `download` (un titre seul) et `download_album` restent `Err(NotFound)` jusqu'à la Task 4.
- [ ] **Step 4: Run tests + clippy + `cargo build --example bandcamp_probe -p infrastructure`, expect PASS.**
- [ ] **Step 5: Commit** `feat(bandcamp): lecture de la collection`.

### Task 4: Client Bandcamp, téléchargement

**Files:**
- Modify: `crates/infrastructure/src/remote/bandcamp/mod.rs`
- Create: `crates/infrastructure/src/remote/bandcamp/unzip.rs`
- Modify: `crates/infrastructure/src/remote/bandcamp/fake.rs`
- Modify: `crates/infrastructure/Cargo.toml` (`zip = { version = "2", default-features = false, features = ["deflate"] }`). Prendre la dernière version qui compile ; vérifier que la compilation Android passe encore à la Task 6.

**Interfaces:**
- Consumes: Task 1 contract, Task 3 cache (`redownload_urls`).
- Produces: `download_album` (albums et titres achetés seuls) et `download` (titres achetés seuls `t…`). Un titre d'album (`…#n`) donne `Err(NotFound)`.
- Récupération du fichier :
  1. Prendre la page de re-téléchargement de `redownload_urls["<sale_item_type><sale_item_id>"]` et lire `pagedata`.
  2. Dans `digital_items`, prendre l'entrée dont `item_id` correspond, puis `downloads[<format>].url`. S'il n'y en a pas : `Plain("format <libellé> indisponible sur Bandcamp")`.
  3. Appeler statdownload (`/download/` remplacé par `/statdownload/`, même requête). Si le corps ne contient pas `result: 'ok'`, utiliser la valeur `"download_url"` du corps.
  4. Récupérer le fichier.
  - `text/html` + `email-reauth-error` donne `Plain(EXPIRED)` et vide le cache de la collection. Les autres `text/html` donnent `Server("réponse inattendue")`. Un corps vide donne `Server("fichier vide")`.
- Album, avec un fichier temporaire `dir/.bandcamp-<item>.zip.part` :
  - Les entrées audio sont extraites vers `dir/<NN - Titre>.<ext>.part`, puis renommées sans `.part`, en ajoutant ` (2)`, ` (3)`… si le nom est déjà pris.
  - Le rapprochement entrée → titre se fait par le numéro dans le nom de l'entrée Bandcamp `Artiste - Album - NN Titre.ext`. Repli : l'ordre alphabétique des entrées audio, quand leur nombre égale le nombre de titres. Sinon, numéros séquentiels.
  - `cover.jpg` / `cover.png` sont extraits sous leur nom, sauf s'ils existent déjà.
  - Les titres de `skip` ne sont pas extraits.
  - Les entrées refusées sont celles dont le nom contient `/`, `\`, `..` ou un préfixe absolu : `Server("archive invalide")`.
- Titre seul : écrit en direct dans `dir/<Titre>.<ext>.part`, puis renommé. L'extension vient de `Content-Disposition` si elle est présente, sinon de la table des formats.
- Toute erreur ou annulation supprime le ZIP, les `.part` et les fichiers déjà renommés pendant cet appel, puis supprime `dir` s'il a été créé par cet appel et qu'il est vide.
- Les URLs (qui contiennent `sig` / `token`) n'apparaissent dans aucune erreur.

- [ ] **Step 1: Write failing tests.** Le faux serveur sert la page de téléchargement, statdownload (une fois `ok`, une fois avec `download_url`) et un ZIP construit en mémoire avec `zip::ZipWriter`.
  - `album_zip_is_extracted_and_mapped_by_track_number` : 2 entrées, plus `cover.jpg`. On attend 2 couples (ref `a1#1` et `a1#2`, chemin final), l'absence de `.part` restant et la présence de `cover.jpg`.
  - `statdownload_redirect_url_is_followed`.
  - `single_track_purchase_downloads_one_file`.
  - `skip_leaves_downloaded_titles_alone`.
  - `zip_slip_entry_is_rejected_and_dir_untouched` : `../evil.flac`. On attend une erreur, et `dir` a le même contenu qu'avant (`evil.flac` n'existe nulle part).
  - `cancel_mid_zip_restores_dir` : `progress` renvoie `false` après le premier appel. On attend `Cancelled` et un `dir` intact.
  - `missing_format_message` : le message exact avec le libellé.
  - `expired_link_message_and_cache_dropped`.
  - `name_collision_gets_suffix` : un fichier de même nom existe déjà. On attend ` (2)`.
- [ ] **Step 2: Run, expect FAIL.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run tests + clippy, expect PASS.**
- [ ] **Step 5: Commit** `feat(bandcamp): téléchargement des albums et titres achetés`.

### Task 5: L'app, formulaire Bandcamp et téléchargements par album

**Files:**
- Modify: `crates/app/src/state.rs` (`client`, `SourceForm`, `save_source`, `test_source`, `download_*`, `book_event`, `land`, `Msg`)
- Modify: `crates/app/src/update.rs` (nouveaux `Msg`)
- Modify: `crates/app/src/ui/sources.rs` (pastille « Ajouter Bandcamp », formulaire Bandcamp, ligne de source)
- Modify: `crates/app/src/ui/remote.rs` (bouton de titre pour les sources `whole_albums`)
- Test: `crates/app/src/tests.rs`

**Interfaces:**
- Consumes:
  - `BandcampClient::new`, `parse_identity`, `FORMATS`, `format_label` (Task 3) ;
  - `enqueue_album`, `FinishedAlbum` (Task 2) ;
  - `album_dir` (Task 1).
- Produces:
  - `SourceForm.kind: SourceKind` et `SourceForm.format: String`. Pour Bandcamp, le champ `password` porte le cookie collé.
  - `App::open_source_form_kind(kind: SourceKind)`, utilisé par la nouvelle pastille.
  - `App::set_bandcamp_cookie(value: String)`, utilisé par la Task 6.
  - `App::set_form_format(key: &str)`.
  - `Msg::AlbumsFetched(SourceId, Result<Vec<(RemoteAlbum, Vec<RemoteTrack>)>, String>)`.
- Comportement :
  - **Clients :** `client()` construit un `SubsonicClient` ou un `BandcampClient` selon `kind`. Les clients Bandcamp sont gardés dans `bandcamp_clients: Mutex<HashMap<SourceId, Arc<BandcampClient>>>`, pour que le cache de collection survive. L'entrée est retirée quand la source est enregistrée ou supprimée.
  - **Formulaire Bandcamp :**
    - Champs : nom (défaut « Bandcamp ») ; « Cookie identity » (masqué), avec cette aide d'une ligne : « Navigateur connecté à bandcamp.com › outils de développement › Stockage › Cookies › identity » ; une rangée de pastilles de format (`FORMATS`) ; « Tester » ; « Enregistrer ».
    - Pas d'URL ni d'utilisateur : `base_url = "https://bandcamp.com"`, `user = ""`.
    - Le cookie passe par `parse_identity`. S'il est vide ou invalide : « Cookie identity requis ». Comme pour Subsonic, un cookie vide en modification veut dire « celui qui est enregistré ».
    - `format: Some(clé)` est enregistré.
  - **Liste des sources :** une ligne Bandcamp affiche `Bandcamp · <libellé du format>` au lieu de l'URL. Le texte d'intro devient « Serveurs personnels (Subsonic, Navidrome…) et collection Bandcamp : parcourir et télécharger. ».
  - **Téléchargements, quand `client.whole_albums()` :**
    - `download_album`, `download_artist` et `download_tracks` passent par un thread qui résout une liste `(RemoteAlbum, Vec<RemoteTrack>)` et l'envoie dans `Msg::AlbumsFetched`. Les albums viennent respectivement de `album_of(premier titre de l'album)` (si `None`, `artist_albums` puis filtre par ref), de `artist_albums`, et de `album_of` sur chaque titre, dédoublonnés.
    - À la réception, chaque album est mis en file avec `enqueue_album(client, album, skip, album_dir(root, &album))`, où `skip` = les titres déjà dans l'index. Un album dont tous les titres sont déjà présents est sauté (« Déjà téléchargé » s'il n'y a rien à faire).
    - La réservation dans `inflight` utilise `(dir, album.r#ref)`. La mise en attente pendant un scan et `held` s'appliquent comme pour les titres : `Held` devient une enum, ou gagne une variante.
    - Les sources Subsonic ne changent pas.
  - **`book_event(FinishedAlbum)` :** il règle la tâche une fois, puis appelle `land` pour chaque fichier. Il renvoie `Msg::Landed { id, landed }`, où `landed` vaut :
    - `Dropped` si la source a été supprimée (tous les fichiers sont alors effacés) ;
    - sinon `Failed(première erreur)` si au moins un fichier a échoué ;
    - sinon `Indexed`.
  - **Bouton de titre (`ui/remote.rs`, ligne de titre), pour une source `whole_albums` :** au lieu de télécharger un seul titre, il appelle `download_tracks` (dirigé vers l'album) et affiche le toast « Bandcamp : l'album entier est téléchargé ». Ruling : c'est l'équivalent, dans le moule à icônes existant, du libellé « Télécharger l'album » de la spec.

- [ ] **Step 1: Write failing tests** in `tests.rs`, with a fake `whole_albums` port (`set_client_override`) :
  - `bandcamp_form_saves_kind_format_and_parsed_cookie` : on colle `"identity=abc"`. On attend `kind == Bandcamp`, `format == Some("mp3-320")` après `set_form_format("mp3-320")`, et le secret stocké vaut `"abc"`.
  - `bandcamp_form_requires_cookie` : le message exact.
  - `old_subsonic_form_unchanged` : le formulaire Subsonic existant enregistre toujours `kind == Subsonic`, `format == None`.
  - `whole_album_source_queues_one_album_job` : `download_album` met en file une tâche dont le titre est celui de l'album.
  - `partly_downloaded_album_passes_skip` : un titre est déjà dans l'index, et `skip` le contient.
  - `finished_album_indexes_every_file`.
  - `finished_album_of_removed_source_is_dropped` : les fichiers sont effacés et `Landed::Dropped`.
  - `bandcamp_row_shows_format_label`, si les tests d'interface existants testent les lignes de source ; sinon, à sauter.
- [ ] **Step 2: Run, expect FAIL.**
- [ ] **Step 3: Implement.** Ne pas lancer rustfmt sur `state.rs` ni `update.rs`.
- [ ] **Step 4: Run tests + clippy, expect PASS.**
- [ ] **Step 5: Commit** `feat(sources): ajout d'une collection Bandcamp et téléchargement par album`.

### Task 6: Android, connexion Bandcamp dans une WebView

**Files:**
- Create: `android/java/com/ajustor/listeningunicorns/BandcampLoginActivity.kt`
- Modify: `android/AndroidManifest.xml` (déclarer l'activité, non exportée)
- Modify: `android/java/com/ajustor/listeningunicorns/MusicActivity.kt` (`fun bandcampLogin()`)
- Modify: `crates/app/src/platform.rs` :
  - `pub fn bandcamp_login() -> bool`, qui appelle `call("bandcampLogin")` sur Android et renvoie `false` ailleurs ;
  - JNI `Java_com_ajustor_listeningunicorns_BandcampLoginActivity_nativeBandcampCookie(env, _class, value: JString)`, qui empile la valeur dans une file statique ;
  - `pub fn take_bandcamp_cookie() -> Option<String>`.
- Modify: `crates/app/src/state.rs` / `update.rs`. Au moment du poll où `take_media_commands` est lu, `take_bandcamp_cookie()` alimente `set_bandcamp_cookie`. Il remplit le champ du formulaire ouvert et lance `test_source`.
- Modify: `crates/app/src/ui/sources.rs`. Le bouton « Se connecter à Bandcamp » n'est affiché que sur Android, dans le formulaire Bandcamp. S'il est indisponible : toast « Connexion intégrée indisponible : colle le cookie ».

**Interfaces:**
- Consumes: `App::set_bandcamp_cookie` (Task 5).
- Comportement de l'activité :
  - `WebView` avec JavaScript et `CookieManager` (cookies acceptés), qui charge `https://bandcamp.com/login`.
  - À chaque `onPageFinished`, lire `CookieManager.getCookie("https://bandcamp.com")` et en extraire `identity=`. S'il est présent, appeler `nativeBandcampCookie(valeur)` puis `finish()`.
  - Le bouton retour ferme sans rien envoyer.
  - Aucun log du cookie.
  - En fermant, `CookieManager.removeAllCookies(null)` : la session WebView ne reste pas, l'app garde seulement le secret enregistré.

- [ ] **Step 1: Write failing test** in `platform.rs` tests : `bandcamp_cookie_queue_is_taken_once`. Une valeur poussée par la fonction d'empilement interne est rendue une fois par `take_bandcamp_cookie`, puis `None`. Dans `tests.rs` : `set_bandcamp_cookie_fills_open_form`.
- [ ] **Step 2: Run, expect FAIL.**
- [ ] **Step 3: Implement** the Kotlin activity, the manifest entry, the JNI export and the button.
- [ ] **Step 4: Verify.** Run the workspace tests and clippy, then the Android build: `ANDROID_HOME=~/Android/Sdk PATH=/tmp/claude-1000/s/901919524709/scratchpad/bin:/tmp/claude-1000/s/901919524709/scratchpad/kotlin/kotlinc/bin:$PATH bash scripts/android-build.sh`. Expected: tests PASS, APK built.
- [ ] **Step 5: Commit** `feat(android): connexion Bandcamp intégrée`.
