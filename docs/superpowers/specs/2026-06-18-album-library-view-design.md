# Vue bibliothèque par albums (par défaut)

**Date :** 2026-06-18
**Statut :** Validé (design)
**Base :** prolonge `feat/modern-ui-turntable-import`.

## Objectif
La bibliothèque affiche **par défaut une grille d'albums** (pochettes) plutôt que la liste à
plat des fichiers. Clic sur un album → **vue détail** avec ses pistes. Une **bascule
Albums | Titres** conserve l'accès à la liste à plat.

## Données (domain / application)
- `domain::entities::album::Album { title: String, artist: String, tracks: Vec<Track> }`.
- `application::albums::group_albums(tracks: Vec<Track>) -> Vec<Album>` (**pur, testé**) :
  - regroupe par **nom d'album** (`Track.album`) ;
  - `artist` = l'artiste commun à toutes les pistes, sinon **« Artistes variés »** (« Artiste
    inconnu » si vide) ;
  - pistes triées par n° de piste (absent → en dernier) puis titre ;
  - albums triés par artiste puis titre.
- `LibraryUseCase::albums() -> Result<Vec<Album>>` = `group_albums(get_all_tracks())`.
- `PlayerUseCase::play_ids_at(ids, index)` : remplace la file par `ids` et lit à `index`
  (clampé) — pour lire un album à partir d'une piste donnée.
- Pochette d'album (présentation) = celle de la 1ʳᵉ piste ayant `has_artwork`, sinon la 1ʳᵉ.

## Présentation
- `action::LibraryMode { Albums, Tracks }` ; nouvelles `Action` :
  `SetLibraryMode(LibraryMode)`, `OpenAlbum(String)`, `CloseAlbum`,
  `PlayTracks { ids: Vec<TrackId>, index: usize }`.
- État `MusicPlayerApp` : `library_mode` (défaut `Albums`), `selected_album: Option<String>`,
  `albums: Vec<Album>` (recalculé dans `refresh_tracks`).
- `views/library.rs` devient l'**orchestrateur** : en-tête (bascule `Albums | Titres` + champ
  de recherche), puis routage :
  - **Titres** : liste à plat actuelle (inchangée ; double-clic = `PlayIndex`, la file reste la
    liste visible via `refresh_tracks`). Recherche → `refresh_tracks`.
  - **Albums + aucun sélectionné** : `views/albums::grid(...)` — grille de cartes (pochette +
    album + artiste), responsive (nb de colonnes selon la largeur), défilable ; clic →
    `OpenAlbum(title)`. La recherche **filtre les albums** (titre/artiste) côté présentation
    (pas de `refresh_tracks`).
  - **Albums + sélectionné** : `views/albums::detail(...)` — grande pochette, titre/artiste,
    bouton « ← Albums » (`CloseAlbum`), bouton « ▶ Lire l'album » et liste des pistes ;
    double-clic / lecture → `PlayTracks { ids: <pistes de l'album>, index }` (la file devient
    l'album).
- Pochettes via le `ArtworkCache` existant.

## Architecture / fichiers
- Create : `crates/domain/src/entities/album.rs`, `crates/application/src/albums.rs`,
  `crates/presentation/src/views/albums.rs`.
- Modify : `domain/src/entities/mod.rs` (mod album) ; `application/src/lib.rs` (mod albums) ;
  `application/src/usecases/library_usecase.rs` (`albums()`) ;
  `application/src/usecases/player_usecase.rs` (`play_ids_at`) ;
  `presentation/src/action.rs` (LibraryMode + actions) ;
  `presentation/src/views/library.rs` (orchestrateur + extraction de la liste à plat) ;
  `presentation/src/views/mod.rs` (mod albums) ;
  `presentation/src/app.rs` (état + handlers + recalcul albums).

## Tests
- `group_albums` : regroupement par album ; « Artistes variés » si artistes multiples ; tri des
  pistes (n° puis titre) ; tri des albums (artiste puis titre).
- Rendu (grille/détail/bascule) vérifié à l'œil.

## Hors périmètre
Tri/filtre avancés (genre, année), édition d'album, vue par artiste.

## Critères d'acceptation
1. Au lancement, la bibliothèque montre une **grille d'albums** (mode par défaut).
2. La recherche en mode Albums filtre les albums (titre/artiste).
3. Cliquer un album ouvre sa **vue détail** (pistes triées) ; « ← Albums » revient à la grille.
4. Lire depuis un album met la **file = pistes de l'album** (le « suivant » reste dans l'album).
5. La bascule **Titres** réaffiche la liste à plat (comportement inchangé).
6. `cargo build`, `cargo clippy --all-targets -- -D warnings`, `cargo test --workspace` passent.
