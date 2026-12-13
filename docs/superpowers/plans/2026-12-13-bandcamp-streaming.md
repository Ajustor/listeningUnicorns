# Streaming Bandcamp (v0.9.0) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Faire entrer les achats Bandcamp dans la bibliothèque et les lire en streaming (MP3 128), comme le catalogue Subsonic de la v0.8.0.

**Architecture:** `BandcampClient` implémente `MusicSourcePort::catalog` (collection + `tracklists`, pages d'album en secours) et `open_stream` (adresse `mp3-128` lue dans `data-tralbum` de la page d'album, gardée 10 min). `StreamCache` traite `SourceError::NotFound` comme « écoute indisponible » définitive. L'app lève la limite « Subsonic seulement » partout où le streaming en dépend.

**Tech Stack:** Rust (domain, application, infrastructure, app/Rune UI), ureq 2, serde_json, tiny_http (faux Bandcamp des tests).

**Spec:** `docs/superpowers/specs/2026-12-13-bandcamp-streaming-design.md` (spec mère : `docs/superpowers/specs/2026-12-13-streaming-design.md`)

## Global Constraints

- **Tests :** `T=/tmp/claude-1000/s/901919524709/scratchpad/testhome; HOME=$T XDG_CONFIG_HOME=$T/.config XDG_DATA_HOME=$T/.local/share XDG_CACHE_HOME=$T/.cache CARGO_HOME=/home/alexandre/.cargo RUSTUP_HOME=/home/alexandre/.rustup rtk proxy cargo test -q --workspace`. Les tests ne touchent jamais le vrai `~/.config` ni le vrai `~/.cache`.
- **Clippy :** `CARGO_HOME=/home/alexandre/.cargo rtk proxy cargo clippy -q --workspace --all-targets -- -D warnings` doit rester propre.
- **Formatage :** ne jamais lancer rustfmt sur `crates/app/src/state.rs`, `crates/app/src/update.rs`, `crates/app/src/ui/update.rs` ni `crates/application/src/usecases/player_usecase.rs`. `cargo fmt` et le rustfmt d'un `lib.rs` atteignent aussi ces fichiers. Les autres fichiers se formatent un par un (`rustfmt --edition 2024 <fichier>`).
- **Commits :** sous l'identité git configurée, sans aucune mention d'IA (pas de Co-Authored-By, pas de Claude-Session). Ne jamais indexer `.claude/`, `CLAUDE.md`, `.remember/` ni `.superpowers/`. Indexer fichier par fichier.
- **Secrets :**
  - Le cookie `identity` n'est envoyé qu'à l'origine exacte du site, y compris après une redirection.
  - Les adresses d'écoute sont signées. Elles n'apparaissent jamais dans un `Debug`, une erreur, un toast ni un log.
  - Aucune erreur ne contient d'URL.
- **Dépendances :** aucune nouvelle dépendance externe ; `application` ne dépend ni de `ureq` ni de `rodio`.
- **Textes exacts (français) :**
  - « <titre> : écoute indisponible » ;
  - « Streaming : MP3 128 (Bandcamp) » ;
  - restent valables : « <titre> : lecture impossible (réseau) », « Actualiser », « <n> titres · il y a <durée> ».
- **Valeurs :**
  - 1 s au moins entre deux pages d'album lues pendant une synchronisation (`PAGE_GAP`) ;
  - 10 min de cache des adresses d'écoute par album (`STREAM_TTL`) ;
  - une seule relecture de la page après un refus 403, 404 ou 410 de l'adresse d'écoute ;
  - clé du format d'écoute dans `trackinfo[].file` : `"mp3-128"` ; extension `mp3`.
- **Références de titres :** celles de `track_of` : `"<clé>#<n>"` pour un titre d'album, `"<clé>"` pour un titre acheté seul. `album_id` est la clé de l'achat.

## Review Focus

1. **Album acheté puis téléchargé :** il n'apparaît qu'une fois, en local, sans titre « nuage » en double. Test dans la Task 3.
2. **Titre bonus sans `file` dans `trackinfo` :** refus immédiat, toast « écoute indisponible », titre suivant joué, bibliothèque toujours en ligne. Tests dans les Tasks 1, 2 et 3.
3. **Session expirée ou blocage anti-robots pendant la synchronisation :** l'ancien catalogue est gardé, et la bibliothèque n'est pas marquée hors connexion (seul `SourceError::Unreachable` le fait). Test dans la Task 3.
4. **Adresse d'écoute expirée au milieu d'un titre (reprise avec Range, réponse 403) :** une relecture de la page, puis la lecture reprend. Test dans la Task 1.
5. **Reconnexion Bandcamp (nouveau cookie) :** le cache de streaming reçoit le nouveau client, sans garder l'ancien. Test dans la Task 3.

---

### Task 1: `BandcampClient::catalog` et `open_stream`

**Files:**
- Modify: `crates/infrastructure/src/remote/bandcamp/parse.rs` (lecture des adresses d'écoute)
- Modify: `crates/infrastructure/src/remote/bandcamp/mod.rs`
- Modify: `crates/infrastructure/src/remote/bandcamp/fake.rs` (`Req` gagne `range: Option<String>` ; `Reply` sait renvoyer un statut et des en-têtes)
- Test: `crates/infrastructure/src/remote/bandcamp/tests.rs`

**Interfaces:**
- Consumes: `MusicSourcePort::{catalog, open_stream}` et `StreamBody { reader, total, ext }` (`crates/application/src/ports/music_source_port.rs`). Contrat de `catalog` : la moindre erreur rend `Err`, sans résultat partiel, sauf l'exception d'album ci-dessous.
- Produces:
  - `open_stream` renvoie `Err(SourceError::NotFound)` quand Bandcamp n'a pas d'écoute pour ce titre : pas d'entrée, pas de `file["mp3-128"]`, ou refus 403, 404 ou 410 encore présent après la relecture de la page. Tout autre échec (réseau, 5xx, 206 attendu mais 200 reçu) renvoie une autre erreur. La Task 2 s'appuie sur cette distinction.
  - `BandcampClient::with_page_gap(self, Duration) -> Self` (tests : `Duration::ZERO`).

- [ ] **Step 1: Write the failing tests** (faux Bandcamp de `fake.rs`).
  - **Astuce :** pour une adresse d'écoute d'une autre origine, servir le flux sur `http://localhost:<port>/stream/...` alors que le site est `http://127.0.0.1:<port>`.
  - `catalog_uses_tracklists_then_album_pages` : un album avec `tracklists` (2 titres), un album sans `tracklists` dont la page porte 3 titres, et un titre acheté seul. Le résultat contient 6 `RemoteTrack`, avec les refs `a1#1`, `a1#2`, `a2#1..3` et `t9`, chacune avec son `album_id`. La page de `a1` n'est jamais demandée. `progress` est appelé avec des nombres croissants jusqu'à 6.
  - `catalog_skips_an_unreadable_album_page` : la page d'un album renvoie 404, et une autre n'a pas de `data-tralbum`. Le résultat est `Ok` avec les autres albums seulement.
  - `catalog_fails_on_challenge_or_lost_session` : la page de collection est un challenge. Le résultat est `Err(Plain(CHALLENGE))` et le cache de collection reste intact.
  - `open_stream_reads_mp3_128_without_cookie` : `open_stream(a2#2, 0)` lit la page de l'album, puis le flux de `trackinfo` dont `track_num` vaut 2. `ext == "mp3"`, `total == Some(taille)`, les octets sont identiques, et la requête du flux a `cookie == None`.
  - `open_stream_resumes_with_range` : `from = 1000`. La requête du flux porte `Range: bytes=1000-`, le serveur répond 206 avec `Content-Range: bytes 1000-4999/5000`, et `total == Some(5000)`. Si le serveur répond 200 à une demande avec `from > 0`, le résultat est une erreur qui n'est pas `NotFound`.
  - `open_stream_caches_the_page_for_ten_minutes` : deux `open_stream` du même album ne lisent la page qu'une fois.
  - `open_stream_rereads_the_page_once_after_403` : 1er flux en 403 et page relue avec une nouvelle adresse, et la lecture réussit. Si les deux adresses sont en 403, le résultat est `Err(NotFound)` et la page a été lue exactement 2 fois.
  - `open_stream_title_without_file_is_not_found` : l'entrée `trackinfo` de ce numéro a `"file": null`, et le résultat est `Err(NotFound)`.
  - `stream_urls_never_leak` : le jeton de l'adresse d'écoute (`?token=SECRET_STREAM`) n'apparaît ni dans le `Debug` du client ni dans le `Display` d'aucune erreur des tests ci-dessus.

- [ ] **Step 2: Run them to verify they fail**

  Run: the test command with `-p infrastructure bandcamp`.
  Expected: FAIL (`catalog` renvoie une liste vide, `open_stream` renvoie `NotFound`).

- [ ] **Step 3: Implement**
  - **`parse.rs`** : `pub(super) fn album_page_streams(html: &str) -> Option<HashMap<u32, StreamUrl>>`.
    - Le numéro se calcule comme dans `track_infos` (`track_num`, `tracknum`, sinon la position).
    - Seules les entrées dont `file["mp3-128"]` est une chaîne sont gardées.
    - `StreamUrl(String)` a un `Debug` qui ne montre pas l'adresse.
  - **`mod.rs`, champs du client :**
    - `page_gap: Duration` (1 s par défaut, `PAGE_GAP`) ;
    - `streams: Mutex<HashMap<String, (Instant, HashMap<u32, StreamUrl>)>>`, clé = clé d'achat, `STREAM_TTL` = 10 min.
  - **`catalog`** :
    - relit la collection sans passer par le cache, puis la remet en cache ;
    - prend les `tracklists`, sinon lit la page de l'album par `get_text`, avec `page_gap` entre deux pages ;
    - réutilise `track_of` et `single_info`.
    - Une page en 404, ou sans `data-tralbum`, fait sauter l'album. Toute autre erreur rend `Err`.
  - **`open_stream`** :
    - trouve l'`item_url` de l'achat par `with_collection` (titre seul : prendre l'unique entrée de la page) ;
    - fait la requête du flux par le chemin de redirections manuelles de `send`, en ajoutant `Range: bytes=<from>-` quand `from > 0` ; la règle du cookie de `may_send_cookie` reste la seule.
    - `total` = la fin de `Content-Range` (206), sinon `Content-Length + from`.
    - Sur 403, 404 ou 410 : retirer l'entrée de `streams`, relire la page une fois, réessayer.
  - **Erreurs :** sans URL, comme le reste du module.

- [ ] **Step 4: Run the tests** — the Task's tests PASS, then the whole `infrastructure` crate.

- [ ] **Step 5: Commit** — `feat(bandcamp): catalogue et écoute en streaming`.

### Task 2: `StreamCache` — « écoute indisponible » sans reprise

**Files:**
- Modify: `crates/infrastructure/src/remote/stream_cache.rs` (`run` vers 470, `failure` vers 44, `resolve`)
- Test: same file's `#[cfg(test)]` module

**Interfaces:**
- Consumes: le contrat `NotFound` de la Task 1.
- Produces: `Resolved::Failed("<titre> : écoute indisponible")` pour un téléchargement terminé par `NotFound`. Ce texte ne finit pas par « lecture impossible (réseau) », si bien que `App::on_playback_error` (`state.rs:1411`) ne passe pas la bibliothèque hors connexion.

- [ ] **Step 1: Write the failing tests**
  - `not_found_fails_at_once_as_unavailable` : la fausse source renvoie `Err(NotFound)`. Elle n'est appelée qu'une fois (aucune des reprises de 1, 3 et 10 s), et `resolve` du titre courant donne `Resolved::Failed("Titre a : écoute indisponible")`. Aucun fichier `.dl` ne reste.
  - `other_errors_still_retry` : `Err(Server(..))` suit toujours les 3 reprises puis donne « lecture impossible (réseau) », comme aujourd'hui.
  - `unavailable_prefetch_is_tried_again_when_current` : un préchargement terminé par `NotFound`, puis le même titre devenu courant, donne une nouvelle tentative (règle de la v0.8.0 sur les préchargements échoués) ; si elle renvoie aussi `NotFound`, le résultat est « écoute indisponible ».

- [ ] **Step 2: Run them to verify they fail** — `-p infrastructure stream_cache`. Expected: FAIL (`NotFound` repris comme une coupure).

- [ ] **Step 3: Implement**
  - Dans `run`, `Err(SourceError::NotFound)` de `open_stream` termine le téléchargement avec un nouvel état `Status::Unavailable`. Les autres erreurs restent des coupures, ignorées sans être formatées.
  - `resolve` traduit `Unavailable` en « <titre> : écoute indisponible ». Ce message suit les mêmes règles de nettoyage et de « courant ou préchargé » que `Failed`.

- [ ] **Step 4: Run the tests** — the Task's tests PASS, then the whole `infrastructure` crate.

- [ ] **Step 5: Commit** — `feat(streaming): titre sans écoute refusé sans reprise`.

### Task 3: L'app traite Bandcamp comme une source de streaming

**Files:**
- Modify: `crates/app/src/state.rs` (no rustfmt):
  - `connect_source` (~2247), `is_subsonic` (~2268), `refresh_catalog` (~2276) ;
  - `load_catalogs` (~2372), `sync_due_catalogs` (~2403), `merge_catalogs` (~3598) ;
  - le réveil du tick (~4072), et le chemin d'enregistrement d'une source Bandcamp (connexion, ~2030 et ~2071).
- Modify: `crates/app/src/ui/sources.rs` (`source_row` ~85, `form_view` ~246)
- Test: `crates/app/src/tests.rs`

**Interfaces:**
- Consumes: les Tasks 1 et 2 ; `App::client(id)`, qui garde un client Bandcamp partagé dans `bandcamp_clients` ; `client_override` dans les tests.
- Produces: `App::streams_from(&self, id: &SourceId) -> bool`, vrai pour Subsonic et Bandcamp. Elle remplace `is_subsonic` et les filtres `kind == SourceKind::Subsonic` des sites listés, et seulement ceux-là. Le formulaire Subsonic, sa qualité et le reste restent propres à Subsonic.

- [ ] **Step 1: Write the failing tests** (sort par défaut, aucune modification de `Sort`)
  - `bandcamp_catalog_appears_in_albums` : une source Bandcamp, dont le faux client a un catalogue de 2 albums (5 titres en tout). Après synchronisation, la page Albums montre les 2 albums avec le nuage, et la ligne de la source dans Sources affiche « 5 titres · il y a … ».
  - `downloaded_bandcamp_album_is_listed_once` : un album Bandcamp déjà téléchargé (titres locaux avec les mêmes refs) et le même album au catalogue. Une seule tuile, locale, et aucun titre distant en double sur sa page.
  - `bandcamp_sync_failure_keeps_catalog_and_online` : un catalogue présent, puis une synchronisation en `Err(Plain(AUTH))`. Le catalogue est gardé, `online` reste vrai, et « Actualiser » affiche « Actualisation impossible : Session Bandcamp expirée : reconnecte-toi ».
  - `unavailable_title_does_not_go_offline` : `on_playback_error("Bonus : écoute indisponible")` affiche le toast et laisse `online` vrai.
  - `bandcamp_form_shows_stream_quality_line` : le formulaire Bandcamp contient « Streaming : MP3 128 (Bandcamp) ».
  - `bandcamp_relogin_reconnects_the_stream_cache` : après l'enregistrement d'une source Bandcamp, et après une reconnexion avec un nouveau cookie, `services().stream_cache` a bien un client pour cette source, et une synchronisation est lancée.

- [ ] **Step 2: Run them to verify they fail** — `-p listening-unicorns`. Expected: FAIL.

- [ ] **Step 3: Implement**
  - `streams_from` à la place du test Subsonic aux sites listés.
  - Après l'enregistrement ou la reconnexion d'une source Bandcamp :
    - le client mis en cache dans `bandcamp_clients` est remplacé ;
    - `connect_source` est appelé ;
    - une synchronisation démarre.
  - La ligne « Streaming : MP3 128 (Bandcamp) » est ajoutée au formulaire Bandcamp, en `font::SMALL` `p.dim`, sous le choix du format.

- [ ] **Step 4: Run the full suite and clippy** — all PASS; build the APK: `ANDROID_HOME=~/Android/Sdk PATH=/tmp/claude-1000/s/901919524709/scratchpad/bin:/tmp/claude-1000/s/901919524709/scratchpad/kotlin/kotlinc/bin:$PATH bash scripts/android-build.sh` (exit 0).

- [ ] **Step 5: Commit** — `feat(streaming): achats Bandcamp dans la bibliothèque`.
