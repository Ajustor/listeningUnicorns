# Édition non destructive (infos + pochette) & contrôles média clavier

**Date :** 2026-06-18 · **Statut :** Validé (design) · **Base :** `feat/modern-ui-turntable-import`

Deux features indépendantes.

---

## B. Clic droit → éditer infos / pochette (non destructif)

### Principe
Les fichiers ne sont **jamais réécrits**. Les modifications vivent dans une table d'**overrides**
appliquée **à la lecture**, donc elles **survivent à un re-scan** (la piste de base est réinsérée,
l'override la recouvre à la lecture).

### Domaine
`TrackOverride` (tous champs optionnels ; `Some` = valeur affichée, `None` = valeur de base) :
`title, artist, album, track_number, year, genre`.

### Repository (port `TrackRepository`)
- Nouvelle méthode `set_override(&mut self, id: &TrackId, ov: TrackOverride) -> Result<(), DomainError>`.
- Les lectures (`find_all`, `find_by_id`, `search`) appliquent l'override.
  - **SQLite** : table `overrides(track_id PK, title, artist, album, track_number, year, genre)` ;
    les SELECT font `LEFT JOIN overrides o ON o.track_id = t.id` et `COALESCE(o.col, t.col)` pour
    chaque champ surchargé ; `WHERE`/`ORDER BY` utilisent aussi les valeurs `COALESCE`.
    `set_override` = `INSERT OR REPLACE INTO overrides …` (NULL pour les `None`).
  - **In-memory** : `HashMap<TrackId, TrackOverride>` appliqué dans les `find_*`.
- Impacte les 3 implémentations : `SqliteTrackRepository`, `InMemoryTrackRepository`, et la
  doublure `MemRepo` des tests d'`application`.

### Pochette d'album (override, non destructif)
- Stockage : `<data>/covers/<clé>` où `clé = TrackId::from_path(<dossier de l'album>).to_string()`
  (uuid v5 stable du chemin du dossier — réutilise l'existant). Octets bruts (format détecté au
  décodage par `image`).
- `LocalArtworkProvider::new(covers_dir)` : `load()` vérifie **en priorité** `covers_dir/<clé>`
  (clé du dossier parent de la piste), puis tags embarqués, puis `cover.jpg` voisin.
- `ArtworkCache::texture` ne court-circuite plus sur `has_artwork` (sinon l'override d'une piste
  sans art embarqué serait ignoré) ; le cache (clé = dossier) évite le travail répété. Ajout
  `ArtworkCache::clear()` pour rafraîchir après changement de pochette.
- Use-case (`LibraryUseCase`, qui possède déjà `importer`, + nouveau champ `covers_dir`) :
  `set_album_cover(&self, album_dir: &Path, source_image: &Path)` =
  `importer.ensure_dir(covers_dir)` + `importer.copy_file(source_image, covers_dir/<clé(album_dir)>)`.

### Use-cases (`application`)
- `update_track_info(&self, id: &TrackId, ov: TrackOverride)` → `repo.set_override`.
- `update_album_info(&self, ids: &[TrackId], ov: TrackOverride)` → boucle `set_override`.
- `set_album_cover(...)` (ci-dessus).

### Présentation
- **Menu contextuel** (`response.context_menu(|ui| …)`) :
  - lignes de pistes (liste à plat + détail album) : « Lire », « Modifier les infos… »,
    « Changer la pochette de l'album… ».
  - cartes d'album (grille) : « Modifier l'album… » (titre album + artiste appliqués à toutes les
    pistes), « Changer la pochette… ».
- **Formulaire d'édition** : fenêtre egui modale (`egui::Window`) avec champs titre/artiste/album/
  n° piste/année/genre, pré-remplis ; boutons Enregistrer / Annuler. État d'édition dans l'app
  (`editing: Option<EditState>`).
- **Pochette** : `rfd::FileDialog` filtre images (jpg/jpeg/png) → `set_album_cover` → `artwork.clear()`
  → `refresh_tracks`.
- Nouvelles `Action` : `EditTrack(TrackId)`, `EditAlbum(String)`, `PickAlbumCover(album_dir)`,
  `SaveOverride { ids: Vec<TrackId>, ov: TrackOverride }`. Le formulaire écrit dans l'app puis émet
  `SaveOverride` ; l'app appelle `update_track_info`/`update_album_info` puis `refresh_tracks`.

### Câblage
`main.rs` (et l'entrée Android) passent `covers_dir` (`<data>/covers`) à `LibraryUseCase::new` et à
`LocalArtworkProvider::new`.

### Tests
- SQLite : `set_override` puis `find_by_id`/`find_all` renvoient les valeurs surchargées ; le
  re-`save` de la piste de base ne les écrase pas (override appliqué au read).
- In-memory : idem.
- `LibraryUseCase` (doublures) : `update_album_info` applique l'override à toutes les pistes ;
  `set_album_cover` copie au bon chemin (clé = dossier).
- Clé pochette : `TrackId::from_path(dir)` stable (déjà testé).

---

## A. Contrôles média clavier (SMTC, desktop uniquement)

### Principe
Intégration **System Media Transport Controls** via `souvlaki` → touches média ▶⏸⏭⏮ globales +
overlay Windows. **Desktop-only** : dépendance et code exclus du build Android (`presentation` est
partagé).

### Implémentation (`presentation`, module `media_controls`, `#[cfg(not(target_os = "android"))]`)
- Dépendance gat­ée : `[target.'cfg(not(target_os = "android"))'.dependencies] souvlaki = "0.7"`.
- À la 1ʳᵉ frame : récupérer le HWND depuis `frame` (`HasWindowHandle` → `RawWindowHandle::Win32`),
  créer `MediaControls` (`PlatformConfig { hwnd: Some(ptr), dbus_name, display_name }`), attacher un
  callback qui pousse les `MediaControlEvent` dans un `mpsc::Sender`. L'app garde `controls` + `rx`.
- `update()` poll `rx` → map : `Play|Pause|Toggle` → `toggle_play_pause` ; `Next` → `skip_to_next` ;
  `Previous` → `previous` ; `Stop` → `stop`.
- À chaque changement de piste/statut : `controls.set_metadata(MediaMetadata { title, artist, album, .. })`
  et `controls.set_playback(MediaPlayback::Playing/Paused/Stopped)`.
- Tout est encapsulé derrière une petite façade `MediaBridge` ; sur Android / si l'init échoue,
  c'est un no-op (l'app fonctionne sans).

### Risque connu
Compat `souvlaki` ↔ `raw-window-handle` d'eframe 0.27 : on extrait le **pointeur HWND brut** depuis
le handle d'eframe et on le passe tel quel à `PlatformConfig.hwnd` (indépendant de la version de
`raw-window-handle`). Version `souvlaki` à ajuster si besoin à la compilation.

### Tests
Logique mapping événement → action extraite en fonction pure testable
(`map_media_event(MediaControlEvent) -> Option<MediaAction>`). Le reste (SMTC/HWND) = vérif manuelle.

---

## Critères d'acceptation
1. Clic droit sur une piste → « Modifier les infos… » → le formulaire édite et **enregistre** ;
   les valeurs modifiées s'affichent et **persistent après un re-scan** (non destructif).
2. Clic droit sur un album → modifier titre/artiste applique à toutes ses pistes.
3. « Changer la pochette… » → image choisie → la pochette de l'album change (liste, détail, platine).
4. Les fichiers audio ne sont **pas** modifiés.
5. Touches média clavier ▶⏸⏭⏮ contrôlent la lecture, et l'overlay Windows montre la piste (desktop).
6. `cargo build`, `cargo clippy --all-targets -- -D warnings`, `cargo test --workspace` passent ;
   le build Android n'embarque pas `souvlaki`.
