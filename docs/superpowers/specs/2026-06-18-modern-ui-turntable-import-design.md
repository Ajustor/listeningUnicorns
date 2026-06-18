# Lecteur de musique — UI moderne, platine animée & import

**Date :** 2026-06-18
**Statut :** Validé (design), à découper en plan d'implémentation
**Périmètre :** Modernisation UI, sélecteur de dossier natif, système d'import (3 modes),
vue « Now Playing » avec platine vinyle animée et pochette tournante. Connecteur
YouTube Music **hors périmètre** (phase ultérieure), mais l'architecture le prépare.

---

## 1. Contexte & état actuel

Application Rust en **architecture hexagonale / clean** :

- `domain` — entités `Track`, `PlayerState`, `Queue` ; trait `TrackRepository` ; `DomainError`.
- `application` — ports `AudioPort`, `LibraryScannerPort` ; use-cases `PlayerUseCase`, `LibraryUseCase`.
- `infrastructure` — audio **rodio** (`RodioPlayer`), scan **lofty + walkdir** (`LocalFileScanner`),
  repos **SQLite** (`SqliteTrackRepository`, présent mais non branché) et **in-memory** (utilisé).
- `presentation` — UI **egui/eframe** (`MusicPlayerApp`, tout dans un seul `app.rs`).
- `src/main.rs` — câblage ; cible **Android** secondaire (`crates/android-app`).

Limites pertinentes pour ce travail :

1. **Pochette non extraite** — `Track` n'a aucun champ artwork ; rien n'est rendu.
2. **Pas de persistance** — `main.rs` câble le repo in-memory ; la bibliothèque est perdue à
   chaque fermeture. Un `SqliteTrackRepository` complet existe mais n'est pas utilisé.
3. **`shuffle` factice** — drapeau dans `PlayerState`, sans effet sur la `Queue`.
4. **Choix de dossier rudimentaire** — champ texte où l'on saisit un chemin à la main.
5. **`app.rs` monolithique** — état + 3 panneaux + rendu liste dans un seul fichier.

---

## 2. Objectifs

- O1. Interface nettement plus moderne (sidebar, vignettes de pochette, thème homogène).
- O2. Sélecteur de dossier **natif** (remplacer la saisie texte).
- O3. Système d'import en **3 modes** : ajout ponctuel fichiers/dossiers, copie dans une
  bibliothèque gérée, import de playlists `.m3u`/`.pls`.
- O4. Vue **« Now Playing »** plein écran avec **platine vinyle animée** et pochette d'album
  ronde tournant au centre, synchronisée à la lecture.
- O5. Persistance de la bibliothèque (SQLite) pour que scan + imports survivent aux sessions.
- O6. Préparer l'extensibilité « sources » (YouTube Music plus tard) sans réécrire le cœur.

Non-objectifs (cette itération) : streaming/recherche YouTube Music ; playlists nommées
persistantes ; édition de tags ; récupération de pochettes en ligne.

---

## 3. Décisions d'architecture

### 3.1 Découpage de `presentation` (approche modulaire retenue)

```
crates/presentation/src/
  lib.rs
  app.rs              // état global + routage entre vues + boucle update()
  theme.rs            // palette, espacements, styles egui centralisés
  artwork.rs          // cache de textures (clé -> TextureHandle), décodage image
  views/
    mod.rs
    library.rs        // vue bibliothèque (recherche, liste à vignettes)
    now_playing.rs    // vue plein écran : platine + infos + contrôles
  widgets/
    mod.rs
    turntable.rs      // dessin platine + disque + pochette tournante (Painter)
    player_bar.rs     // barre de lecture basse (mini-pochette + contrôles)
    sidebar.rs        // navigation + actions import + emplacement « Sources »
```

On conserve le style existant « collecter les intentions UI puis muter l'état après les
panneaux » (pas de pattern message/command global).

### 3.2 Navigation

Énumération de vue dans l'app :

```rust
enum View { Library, NowPlaying }
```

Bascule via la sidebar et via un clic sur la mini-pochette de la barre de lecture.

### 3.3 Persistance

`main.rs` câble `SqliteTrackRepository::open(<data_dir>/music-player/library.db)` au lieu de
l'in-memory. `<data_dir>` = `dirs::data_dir()` avec repli `dirs::home_dir()` puis `.`.
La table `tracks` gagne une colonne `has_artwork INTEGER` (migration idempotente :
`ALTER TABLE` gardé via `CREATE TABLE IF NOT EXISTS` mis à jour + tentative d'ajout de colonne
ignorée si déjà présente).

---

## 4. Domaine & extensibilité

### 4.1 `TrackSource` (forward-compat)

```rust
// domain/src/entities/track.rs
pub enum TrackSource {
    Local(PathBuf),
    // Remote { url: String, provider: String } // futur : YouTube Music, etc.
}
```

- `Track` reçoit `pub source: TrackSource` et `pub has_artwork: bool`.
- Le champ existant `path: PathBuf` est conservé (la lecture continue de l'utiliser) pour
  limiter l'onde de choc ; `source` est dérivé en `Local(path)` à la construction.
- Sérialisation `serde` conservée (valeurs par défaut pour compat ascendante).

### 4.2 Repository

`SqliteTrackRepository` lit/écrit `has_artwork`. `row_to_track` initialise
`source = TrackSource::Local(path)`.

---

## 5. Pochettes d'album

### 5.1 Port

```rust
// application/src/ports/artwork_port.rs
pub struct ArtworkData { pub bytes: Vec<u8>, pub format: ArtworkFormat } // Jpeg | Png | Other
pub trait ArtworkPort: Send + Sync {
    fn load(&self, track: &Track) -> Option<ArtworkData>;
}
```

Exposé via un use-case léger `ArtworkUseCase` (ou méthode `LibraryUseCase::artwork(&track)`).

### 5.2 Implémentation infrastructure (`LocalArtworkProvider`)

Ordre de résolution :
1. Image **embarquée** dans les tags via lofty (`tag.pictures()`, première image).
2. Sinon, fichier **dans le dossier de l'album** : `cover.{jpg,jpeg,png}`, `folder.{jpg,png}`,
   `front.{jpg,png}` (insensible à la casse).
3. Sinon `None` → placeholder.

`has_artwork` est positionné pendant le scan (présence d'une image embarquée **ou** d'un
fichier de couverture voisin).

### 5.3 Cache de textures (présentation, `artwork.rs`)

- `struct ArtworkCache { map: HashMap<ArtKey, Option<TextureHandle>> }`.
- `ArtKey` = chemin du dossier d'album (les pistes d'un même album partagent la pochette) ;
  repli sur le chemin de la piste si nécessaire.
- À la demande : appelle le port → décode via crate `image` en RGBA8 → `ctx.load_texture`.
  Résultat mis en cache (y compris l'absence, pour ne pas réessayer chaque frame).
- **Placeholder** dessiné au Painter (disque sombre + note ♪) quand `None`.
- Décodage synchrone à la première demande, acceptable pour une vignette/centre de CD ;
  si latence visible au scroll, fallback prévu = décodage sur thread + `request_repaint`
  (noté, non requis pour la v1).

---

## 6. UI moderne (O1)

### 6.1 `theme.rs`
Centralise la palette (accent vert `#1DB954` conservé, fonds, textes, surbrillances),
les arrondis, marges et tailles de police. Applique un `egui::Style` cohérent.

### 6.2 Sidebar (`widgets/sidebar.rs`)
- Liens de navigation : **Bibliothèque**, **En lecture**.
- Actions d'import : **Choisir un dossier…**, **Ajouter des fichiers…**,
  **Importer dans la bibliothèque…**, **Importer une playlist…**.
- Section **Sources** : `Local` (actif), `YouTube Music — bientôt` (grisé, non cliquable)
  pour préfigurer l'extensibilité.

### 6.3 Vue bibliothèque (`views/library.rs`)
- Barre de recherche en tête (comportement actuel conservé).
- Lignes avec **vignette de pochette** (≈40 px), titre + artiste/album, durée alignée à
  droite, espacement aéré, états hover/sélection/active soignés, ligne courante mise en
  avant avec l'accent.

### 6.4 Barre de lecture (`widgets/player_bar.rs`)
- Mini-pochette (clic → vue Now Playing) + titre/artiste.
- Contrôles play/pause, préc/suiv, shuffle, repeat ; barre de progression ; volume.
- Réutilise la logique de seek/contrôles existante.

---

## 7. Vue « Now Playing » & platine (O4)

### 7.1 Layout (`views/now_playing.rs`)
Plein écran : platine centrée et grande, en dessous titre/artiste/album, grande barre de
progression (temps écoulé / total), gros contrôles, volume. Bouton de retour à la
bibliothèque.

### 7.2 Platine (`widgets/turntable.rs`)
Rendu intégral au `egui::Painter` :
- Plateau + disque vinyle noir, **sillons concentriques**, léger reflet.
- **Pochette ronde au centre** (le « label »), tournant avec le disque.
- Bras de lecture stylisé (statique ou légèrement incliné selon l'état).

### 7.3 Animation
- Angle = fonction pure `rotation_angle(elapsed_playing: Duration, rpm: f32) -> f32`
  (**testable**). Vitesse type 33⅓ tr/min, ajustée pour un rendu agréable.
- État `Playing` → `ctx.request_repaint()` continu ; **pause = angle figé** (on mémorise
  l'angle au moment de la pause et l'instant de reprise pour repartir sans saut).
- Rotation de la pochette : mesh texturé (quad) dont les sommets pivotent autour du centre,
  masqué en cercle ; le vinyle et les sillons tournent du même angle.

---

## 8. Sélecteur de dossier & import (O2, O3)

Dépendance : **`rfd`** (dialogues natifs Windows/macOS/Linux).

### 8.1 Choisir le dossier (O2)
Bouton « Parcourir… » → `rfd::FileDialog::pick_folder()` → renseigne le dossier puis scanne.
Remplace la saisie texte (champ conservé en lecture seule comme indicateur).

### 8.2 Import — ajout ponctuel
- **Ajouter des fichiers…** → `pick_files()` (filtre extensions audio) → indexés et ajoutés.
- **Ajouter un dossier…** → `pick_folder()` → scanné et fusionné à la bibliothèque
  (sans remplacer le dossier racine).

### 8.3 Import — bibliothèque gérée
- Racine gérée configurable, défaut `<audio_dir>/MusicPlayer`.
- À l'import : copie de chaque fichier en `Artiste/Album/NN - Titre.ext`
  (numéro zéro-paddé si présent ; caractères interdits du système de fichiers assainis ;
  collision → suffixe ` (n)`). Puis indexation des copies.
- Cas d'erreur (copie impossible, droits) remontés en statut UI, sans interrompre le lot.

### 8.4 Import — playlists `.m3u`/`.pls`
- **Choix explicite :** import ⇒ résolution + indexation + chargement comme **file de
  lecture courante**. Pas d'entité playlist nommée persistante dans cette itération.
- Parsing :
  - `.m3u`/`.m3u8` : lignes non commentées = chemins (relatifs résolus au dossier du
    fichier) ; `#EXTINF` ignoré pour les métadonnées (les tags réels priment).
  - `.pls` : entrées `FileN=...`.
- Pistes inconnues → indexées (métadonnées lues via le scanner) ; chemins introuvables
  ignorés avec compte signalé en statut.
- Logique de parsing isolée et **testable** (entrée chaîne → liste de chemins).

### 8.5 Shuffle réel (correctif au passage)
Le `PlayerUseCase` applique réellement le mélange quand `shuffle` est actif (ordre aléatoire
de l'enchaînement, piste courante préservée), en agissant sur l'ordre de la `Queue`. Le
`domain` reste sans dépendance externe ; `rand` vit dans l'`application`. Fonction de mélange
isolée et **testable** (permutation déterministe sous seed en test).

---

## 9. Dépendances ajoutées

| Crate   | Emplacement      | Usage                                   |
|---------|------------------|-----------------------------------------|
| `rfd`   | presentation     | Dialogues natifs fichier/dossier        |
| `image` | presentation     | Décodage JPEG/PNG → RGBA pour textures  |
| `rand`  | application      | Mélange shuffle                         |

`lofty` (déjà présent) sert à l'extraction d'images embarquées. Pas de nouvelle dépendance
réseau (YouTube/online hors périmètre).

---

## 10. Stratégie de test

- **domain/application** :
  - `rotation_angle()` (mapping temps → angle, continuité pause/reprise).
  - Parsing playlist `.m3u` et `.pls` (chaîne → chemins, relatifs/absolus, commentaires).
  - Calcul du chemin cible « bibliothèque gérée » (assainissement, padding, collisions).
  - Mélange shuffle (préservation de la piste courante, couverture complète).
- **infrastructure** :
  - `LocalArtworkProvider` : tag embarqué présent / absent → fallback `cover.jpg` / `None`
    (fichiers de fixture dans un dossier temporaire).
  - Import/copie : arborescence générée correcte (dossier temporaire).
  - `SqliteTrackRepository` : round-trip avec `has_artwork`.
- **présentation** : la logique pure est extraite hors du rendu egui (peu/pas de test sur le
  dessin lui-même). Vérification manuelle de l'animation et du rendu.

---

## 11. Critères d'acceptation

1. Au lancement, la bibliothèque scannée précédemment est rechargée (persistance SQLite).
2. « Parcourir… » ouvre un dialogue natif et scanne le dossier choisi.
3. Les trois modes d'import fonctionnent : ajout ponctuel, copie gérée (`Artiste/Album/...`),
   import `.m3u`/`.pls` (file de lecture chargée).
4. La liste affiche des vignettes de pochette (ou un placeholder) ; navigation par sidebar.
5. La vue « Now Playing » montre une platine dont le disque + la pochette **tournent** pendant
   la lecture et **se figent** en pause, sans saut à la reprise.
6. `shuffle` modifie réellement l'ordre d'enchaînement.
7. `cargo build`, `cargo clippy` (sans warning) et `cargo test` passent ; CI verte.

---

## 12. Hors périmètre / phases suivantes

- **YouTube Music** : recherche, authentification, lecture de flux. Préparé par `TrackSource`
  (variante `Remote` à activer) et par les ports existants ; fera l'objet d'une spec dédiée.
- Récupération de pochettes en ligne (MusicBrainz / Cover Art Archive).
- Playlists nommées persistantes, édition de tags, égaliseur.

## 13. Limitations connues (v1, suite à la revue de code)

- **`previous()` en mode shuffle** suit l'ordre d'affichage, pas l'historique réellement
  joué. La spec (§8.5) ne visait que l'enchaînement *avant* aléatoire ; un véritable
  historique de lecture (pile) est volontairement reporté à une itération ultérieure.
- **Cache de pochettes non borné** (`ArtworkCache`) : décision assumée (§5.3) — une entrée
  par dossier d'album, plafonnée à 512×512. Pour de très grandes bibliothèques, une éviction
  LRU pourra être ajoutée plus tard.
