# Index de bibliothèque — plan d'implémentation

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Afficher la bibliothèque tout de suite depuis un index JSON. Les
analyses ne relisent que les fichiers nouveaux ou modifiés, et les fichiers
cachés (« . ») sont ignorés.

**Architecture:**
- **domain :** une entité `IndexedTrack`.
- **application :** un port `LibraryIndexPort`, une analyse indexée sur
  `LibraryScannerPort`, et deux méthodes de `LibraryUseCase`.
- **infrastructure :** `JsonLibraryIndex`, et le parcours incrémental de
  `LocalFileScanner`.
- **app :** le fil d'analyse envoie d'abord `Msg::Cached`.

**Tech Stack:** Rust, serde_json, walkdir, lofty, Rune.

**Spec:** `docs/superpowers/specs/2026-12-11-index-bibliotheque-design.md`

## Global Constraints

- Fichier d'index : `library-index.json`, dans le dossier de configuration de
  l'`App` (celui de `new_with_config`). Les tests n'écrivent jamais dans le
  vrai `~/.config`.
- Fichier ou dossier dont le nom commence par `.` : ignoré, sauf la racine
  analysée elle-même.
- L'entrée de l'index d'une racine illisible ou absente est conservée.
- Un fichier est repris de l'index seulement si `modified_ns` et `size` sont
  identiques, et seulement s'ils sont non nuls.
- Commits sous l'identité git de l'utilisateur, sans aucune attribution IA.

## Review Focus

1. Le dossier de musique est illisible au lancement (permission Android pas
   encore accordée) : ses entrées restent dans l'index. Testé en tâche 2.
2. L'index est corrompu ou vient d'une ancienne version : l'index est vide et
   l'analyse est complète, sans plantage. Testé en tâche 3.
3. Le dossier de musique a changé : les titres de l'ancien dossier ne
   s'affichent pas au lancement. Testé en tâche 2 (filtre par racines).
4. Fichier modifié en gardant la même taille : la date change, il est relu.
   Testé en tâche 3.
5. Dossier caché (`.Trash`, `.thumbnails`) avec des MP3 : ignoré. Testé en
   tâche 3.

---

### Task 1: Entité et ports

**Files:**
- Modify: `crates/domain/src/entities/track.rs` (ajouter `IndexedTrack`)
- Modify: `crates/application/src/ports/library_port.rs`

**Interfaces — Produces:**
- `#[derive(Debug, Clone, Serialize, Deserialize)] pub struct IndexedTrack { pub track: Track, pub modified_ns: u64, pub size: u64 }`
- `pub trait LibraryIndexPort: Send + Sync { fn load(&self) -> Vec<IndexedTrack>; fn save(&self, entries: &[IndexedTrack]); }`
- `LibraryScannerPort::scan_directory_indexed(&self, path: &Path, known: &HashMap<PathBuf, IndexedTrack>) -> Result<Vec<IndexedTrack>, DomainError>`.
  La version par défaut enveloppe `scan_directory`, avec `modified_ns = 0` et
  `size = 0`.

- [ ] Ajouter les types et compiler : `cargo check -p application` doit passer.

### Task 2: Cas d'usage

**Files:** `crates/application/src/usecases/library_usecase.rs`, test `crates/application/tests/library_index.rs`

**Interfaces — Produces:**
- `LibraryUseCase::cached_tracks(&self, index: &dyn LibraryIndexPort, primary: &Path, extra: &[PathBuf]) -> Vec<Track>`.
  Garde les entrées dont le chemin est sous `primary` ou sous un `extra`,
  dédoublonne par id, remplace le contenu du dépôt et renvoie les titres.
- `LibraryUseCase::scan_and_index_roots_indexed(&self, primary: &Path, extra: &[PathBuf], index: Option<&dyn LibraryIndexPort>) -> Result<usize, DomainError>`.
  Même comportement que `scan_and_index_roots`, qui devient un appel avec
  `None`. Avec un index :
  - `known` vient de `load()` ;
  - chaque racine lisible utilise `scan_directory_indexed` ;
  - les nouvelles entrées s'ajoutent aux anciennes entrées qui ne sont sous
    aucune racine analysée avec succès ;
  - le tout est passé à `save` ;
  - le dépôt ne reçoit que les titres analysés, comme aujourd'hui.

- [ ] **Tests :** un faux scanner et un faux index en mémoire.
  - `cached_tracks_keep_only_entries_under_the_roots` : des entrées sous
    `/m/a` et `/old/b`, avec la racine `/m` ; une seule entrée revient.
  - `unreadable_primary_keeps_its_index_entries` : le dossier principal est
    absent, l'entrée `/m/x.mp3` est dans l'index ; après l'analyse, elle est
    toujours dans `save`.
  - `scan_passes_known_entries_and_saves_results` : le faux scanner reçoit
    `known` non vide, et `save` reçoit ses résultats.
- [ ] Implémenter, puis `cargo test -p application`.
- [ ] Commit `feat(bibliothèque): analyse incrémentale avec index`.

### Task 3: Infrastructure

**Files:**
- Create: `crates/infrastructure/src/persistence/library_index.rs`, à
  déclarer dans `persistence/mod.rs`
- Modify: `crates/infrastructure/src/local/file_scanner.rs`

**Interfaces — Produces:** `JsonLibraryIndex::new(path: PathBuf) -> Self`,
qui implémente `LibraryIndexPort`.
- Fichier absent ou JSON invalide : `Vec` vide.
- `save` : écrit `path` avec l'extension `.tmp`, puis le renomme, en créant
  les dossiers parents. Les erreurs sont ignorées.
- Format : `{ "version": 1, "entries": [...] }`. Une version différente donne
  un index vide.

**Scanner :**
- `WalkDir::filter_entry(|e| e.depth() == 0 || !e.file_name().to_string_lossy().starts_with('.'))`
  s'applique à `scan_directory` comme à `scan_directory_indexed`.
- La version indexée lit `metadata()` : `modified` en nanosecondes depuis
  l'époque, et `len`. Si l'entrée de `known` a les mêmes valeurs, non nulles,
  elle est reprise telle quelle, sinon `read_metadata`.

- [ ] **Tests :**
  - `hidden_files_and_folders_are_skipped` : `._a.wav` et `.cache/b.wav` sont
    ignorés, `c.wav` est trouvé.
  - `unchanged_file_is_taken_from_the_index` : l'entrée connue a la même
    empreinte et le titre `"Connu"` ; le résultat a le titre `"Connu"`.
  - `changed_file_is_read_again` : l'empreinte connue a `size + 1` ; le titre
    vient du fichier.
  - `index_round_trips_and_ignores_garbage` : `save` puis `load` donne les
    mêmes entrées ; un fichier contenant `"nope"` donne un index vide.
- [ ] `cargo test -p infrastructure`.
- [ ] Commit `feat(bibliothèque): index JSON et fichiers cachés ignorés`.

### Task 4: App

**Files:** `crates/app/src/state.rs`, `crates/app/src/tests.rs`

- [ ] **Données :** `App` reçoit le champ `library_index: Option<PathBuf>` =
  `config.join("library-index.json")`.
- [ ] **`start_scan` :**
  - construire `JsonLibraryIndex` dans le fil ;
  - si `!self.loaded` (première analyse de la session), envoyer d'abord
    `Msg::Cached { dir, tracks }` avec `library.cached_tracks(...)`, sans
    message si c'est vide ;
  - appeler ensuite `scan_and_index_roots_indexed`.
- [ ] **`Msg::Cached` :**
  - ne rien faire si `s.loaded` est déjà vrai (une analyse est arrivée avant) ;
  - sinon `s.lib_root = dir` et `s.set_library(tracks)`, sans toast, et sans
    toucher `loaded`.
- [ ] **Test :** `second_app_shows_indexed_library_before_scanning`.
  - Une première app analyse un dossier qui contient un wav (même dossier de
    configuration).
  - Une seconde app est créée avec ce même dossier de configuration ; on
    supprime le wav avant son analyse.
  - Le premier message reçu est `Cached` avec ce titre, puis `Scanned` n'en a
    plus aucun.
- [ ] `cargo test --workspace` (environnement isolé), puis `cargo clippy --workspace -- -D warnings` et le build Android.
- [ ] Commit `feat(app): bibliothèque affichée depuis l'index au lancement`.
