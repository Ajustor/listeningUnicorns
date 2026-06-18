# Import « dossier comme album » & animation fluide de la platine

**Date :** 2026-06-18
**Statut :** Validé (design)
**Base :** prolonge la branche `feat/modern-ui-turntable-import` (lecteur egui, clean architecture).
Deux améliorations indépendantes, livrées ensemble.

---

## A. Importer un dossier comme album

### Objectif
Importer un dossier entier en forçant un **album commun = nom du dossier**, quels que soient
les tags. L'**artiste reste celui de chaque fichier** (compilations / artistes variés OK).
Les fichiers sont **copiés** dans la bibliothèque gérée.

### Comportement
- Bouton sidebar **« 📀 Importer un dossier comme album… »** → `rfd::FileDialog::pick_folder()`.
- `album` de toutes les pistes du dossier = **nom du dossier** ; `artist`/`title`/`track_number`
  conservés depuis les tags.
- Copie dans la racine gérée en `Artiste/<NomDuDossier>/NN - Titre.ext`
  (réutilise `target_relative_path` + `unique_path`).
- **Pas de re-scan des copies** : on enregistre directement les pistes modifiées (album forcé)
  avec leur nouveau chemin/`id`. (Un re-scan relirait le tag d'album d'origine et perdrait le
  forçage.)
- **Pochette** : si le dossier source contient `cover.jpg`/`folder.png`/`front.*`, on la copie
  dans chaque dossier d'album de destination sous le nom `cover.<ext>`, et on positionne
  `has_artwork`. L'artwork embarqué dans les fichiers reste géré comme avant.

### Architecture
- **Port** `FileImportPort` (application) : nouvelle méthode
  `fn find_cover_in(&self, dir: &Path) -> Option<PathBuf>`.
  `FsImporter` (infrastructure) l'implémente en réutilisant `find_cover_file` déjà écrit.
  Les doublures de test (`FakeImporter`, `AlwaysExists`) gagnent la méthode.
- **Use-case** `LibraryUseCase` :
  - Helper privé `copy_track_into(&self, track: &Track, root: &Path) -> Result<PathBuf, DomainError>`
    (ensure_dir + `unique_path` + copy_file → chemin cible). `import_into_library` est
    refactorisé pour l'utiliser (DRY, comportement inchangé).
  - `import_folder_as_album(&self, folder: &Path, root: &Path) -> Result<usize, DomainError>` :
    1. `album` = nom du dossier (`file_name`), repli `"Album"`.
    2. `sources = scanner.scan_paths(&[folder])`.
    3. `cover_src = importer.find_cover_in(folder)` (une fois).
    4. pour chaque source : `track.album = album.clone()` ; `target = copy_track_into(&track, root)` ;
       puis `track.path = target` ; `track.id = TrackId::from_path(&target)` ;
       `track.source = Local(target)` ; `track.has_artwork |= cover_src.is_some()`. Collecte.
    5. si `cover_src = Some(src)` : pour chaque dossier de destination distinct, copier `src`
       en `cover.<ext>` s'il n'existe pas déjà.
    6. `save_many(final_tracks)` ; renvoie le nombre.
- **Présentation** : `Action::PickFolderAsAlbum` + bouton sidebar + handler `apply` (dialogue
  dossier → `import_folder_as_album(folder, library_root)` → statut + `refresh_tracks`).

### Hors périmètre
Réécriture du tag d'album dans les fichiers (on ne force que la base) ; renumérotation des pistes.

### Tests
- `import_folder_as_album` (doublures) : album forcé = nom du dossier ; artiste par fichier
  conservé ; copies enregistrées avec chemins `Artiste/<dossier>/…` ; `id` dérivés des cibles ;
  pochette copiée vers la destination quand `find_cover_in` renvoie `Some` ; `has_artwork` posé.

---

## B. Animation fluide de la platine

### Problème
L'angle de rotation est dérivé de `position` (position audio), rafraîchie seulement **4×/s**
(`tick()` toutes les 250 ms). Le disque saute donc par paliers, et sans pochette seul un petit
point tourne → « on ne voit pas le centre tourner ».

### Correctif
- **Découpler l'angle de la position audio** : accumuler l'angle **par frame** via le delta-temps
  d'egui. État `MusicPlayerApp.turntable_angle: f32`. Dans `update()` :
  `if status == Playing { let dt = ctx.input(|i| i.stable_dt); self.turntable_angle =
  turntable::advance_angle(self.turntable_angle, dt, 33.3); }`. **Gel en pause** (pas
  d'accumulation hors `Playing`). Angle passé à la vue Player → `turntable::draw`.
- **Fonction pure testable** `advance_angle(angle: f32, dt: f32, rpm: f32) -> f32`
  = `(angle + dt * rpm/60.0 * TAU).rem_euclid(TAU)`. Remplace `rotation_angle` (qui n'est plus
  utilisée par la vue).
- **Repaint continu** pendant la lecture en vue Player (déjà en place via `request_repaint()`)
  — alimente l'accumulation par frame.
- **Rotation rendue visible** dans `turntable::draw` (avec ou sans pochette) :
  - reflet radial : `line_segment` semi-transparent (`Color32::from_white_alpha`) du bord du
    label jusqu'au bord du disque, à l'angle courant ;
  - « glint » : petit cercle (accent en lecture, atténué sinon) au bout du reflet ;
  - anneau net autour de la pochette (`circle_stroke`) pour ancrer le centre qui tourne.
  La pochette texturée (mesh) tourne déjà ; une fois fluide + repères, la rotation est nette.

### Architecture
- `presentation/src/widgets/turntable.rs` : `advance_angle` (+ tests), repères visuels dans `draw`.
- `presentation/src/views/now_playing.rs` : `NowPlaying` reçoit `angle: f32` (au lieu de dériver
  de `position`) ; `show` passe `np.angle` à `draw` et garde `request_repaint()` en lecture.
- `presentation/src/app.rs` : champ `turntable_angle`, accumulation par frame, passage à `NowPlaying`.

### Tests
- `advance_angle` : `dt == 0` → angle inchangé ; accumulation (`advance_angle(0, 0.5, 60)` ≈ π) ;
  wrap modulo 2π (`advance_angle(0, 1.0, 60)` ≈ 0).

---

---

## C. Scans / imports en tâche de fond (UI non bloquante)

### Problème
Scan et import s'exécutent **synchrones sur le thread UI** (`do_scan`/`import_*` dans `apply()`,
et scan auto dans `MusicPlayerApp::new()`). `scan_paths` parcourt récursivement (`WalkDir`) et lit
les métadonnées de chaque fichier. Pour un dossier **avec sous-dossiers** (grosse arborescence),
la fenêtre **gèle** jusqu'à la fin → « ne charge jamais ». Au démarrage, le scan auto peut
empêcher l'affichage de la fenêtre. Ce n'est pas une boucle infinie : c'est un gel par scan
synchrone.

### Correctif
- Exécuter chaque opération de bibliothèque dans un `std::thread` (scan dossier, ajout fichiers,
  import-copie, import dossier-album, import playlist, **scan de démarrage**).
- `LibraryUseCase` est derrière `Arc` et `Send + Sync` (scanner/repo/importer le sont) → on clone
  l'`Arc` dans le thread.
- Communication par `std::sync::mpsc::channel`. État app : `task_rx: Option<Receiver<TaskMsg>>`,
  `busy: bool`. `TaskMsg { status: String, play: Option<Vec<TrackId>> }` (`play` = ids à lancer,
  pour l'import playlist).
- **Le thread ne touche que la bibliothèque** (pas le player). Pour la playlist, il renvoie les
  ids ; le **thread UI** appelle `player.play_ids(ids)` à réception (contrôle audio sur un seul thread).
- Lancer un job : si `busy`, ignorer ; sinon `spawn_job`, stocker `rx`, `busy = true`,
  `scan_status = "Analyse en cours…"`.
- Dans `update()` : poll `rx.try_recv()` → `Ok(msg)` : statut, `refresh_tracks`, éventuel
  `play_ids` + vue Player, `task_rx = None`, `busy = false` ; `Err(Empty)` → `request_repaint()` ;
  `Err(Disconnected)` → libérer `busy`.
- Boutons d'import **neutralisés** (`ui.add_enabled(!busy, …)`) pendant une tâche.
- Le dialogue `rfd` reste sur le thread UI (natif, modal, bref) ; seule la partie lourde (scan)
  passe en fond.

### Architecture
- `presentation/src/app.rs` : champs `task_rx`/`busy` ; helper
  `spawn_job(&mut self, status_label, f)` où `f: FnOnce(Arc<LibraryUseCase>) -> TaskMsg + Send + 'static` ;
  les handlers d'action lancent des jobs au lieu d'appeler `do_scan`/`import_*` en synchrone.
  `refresh_tracks` reste synchrone (une requête SQLite, rapide). Le scan de démarrage devient un job.
- `presentation/src/widgets/sidebar.rs` : `show(..., busy: bool, ...)` neutralise les boutons et
  affiche l'état d'analyse.

### Tests
- Le cœur (threads/UI) se vérifie manuellement : scanner un dossier avec sous-dossiers garde l'UI
  réactive avec « Analyse en cours… », puis la liste se peuple. Pas de gel, pas de démarrage bloqué.

---

## Critères d'acceptation
1. « Importer un dossier comme album » force l'album = nom du dossier, garde l'artiste par
   fichier, copie en `Artiste/<dossier>/…`, et copie la pochette du dossier si présente.
2. Un re-lancement montre l'album importé persisté (SQLite) avec sa pochette.
3. En lecture, la platine tourne **de façon fluide** (pas de saut) et la rotation du centre est
   clairement visible, avec ou sans pochette ; **gel en pause**, reprise sans saut.
4. Sélectionner un dossier **avec sous-dossiers** garde l'UI réactive (« Analyse en cours… »)
   puis peuple la liste ; le démarrage affiche la fenêtre immédiatement (scan en fond).
5. `cargo build`, `cargo clippy --all-targets -- -D warnings`, `cargo test --workspace` passent.
