# Playlists — conception

## Intention

Composer ses propres listes de titres, nommées, gardées dans l'app, et les
lancer comme un album. Elles mélangent toutes les sources de la bibliothèque.

## Objectifs

- Un onglet **Playlists** (4ᵉ, avant Réglages) : liste des playlists (nom,
  nombre de titres, durée totale), bouton « Nouvelle playlist » (demande un nom).
- Page d'une playlist : **Lire**, **Aléatoire**, **Ajouter à la file**,
  **Renommer**, **Supprimer** (confirmation), puis ses titres. Appui long / clic
  droit sur un titre : **Ajouter à la file**, **Monter**, **Descendre**,
  **Retirer de la playlist**. Appui court : lit la playlist depuis ce titre.
- Ajouter des titres :
  - appui long / clic droit sur un titre de la bibliothèque : un menu
    « Ajouter à la file » / « Ajouter à une playlist… » (choix d'une playlist
    ou « Nouvelle playlist ») ;
  - page d'un album : bouton « Ajouter à une playlist » (tout l'album) ;
  - file de lecture : « Enregistrer comme playlist ».
- Un même titre peut être deux fois dans une playlist.
- Un titre introuvable (fichier supprimé, album retiré, source supprimée) reste
  dans la playlist, grisé, « Introuvable », ignoré à la lecture ; il redevient
  normal s'il réapparaît.

## Non-objectifs

- Synchronisation entre appareils ; playlists Subsonic.
- Glisser-déposer pour réordonner (Monter / Descendre à la place).
- Ajouter un titre seulement exploré (hors bibliothèque) : il faut d'abord
  ajouter son album à la bibliothèque.
- Import / export.

## Anti-objectifs

- Perdre une playlist ou un titre en silence (fichier écrit à moitié, titre
  disparu effacé).
- Ralentir l'interface : l'écriture se fait hors du fil de l'interface.

## Contraintes

- Identifiants de titres stables entre lancements (déjà le cas).
- Fichier `playlists.json` dans le dossier de configuration, écrit `.part` puis
  renommé. Sans dossier de configuration, les playlists vivent en mémoire.
- Interface en français, même style que les pages d'album existantes
  (`pill`, sheets de `album_artist.rs`, dialogue de confirmation de
  `sources::delete_dialog`).

## Approches

1. **Playlists dans l'app (choisie par l'utilisateur)** : mélangent toutes les
   sources, restent sur l'appareil.
2. Playlists Subsonic : partagées entre appareils et clients, mais limitées aux
   titres du serveur. Écartée par l'utilisateur.

Réordonner : Monter / Descendre (choisi) plutôt que glisser-déposer, plus fiable
au doigt sur une longue liste.

## Conception

- **Domaine** : `PlaylistId(Uuid)`, `PlaylistEntry { track: TrackId, title,
  artist }` (titre et artiste copiés pour afficher un titre introuvable),
  `Playlist { id, name, entries }`, et `Playlists` (la collection) avec
  `create`, `rename`, `delete`, `add`, `remove_at`, `move_up`, `move_down`.
  Un nom vide (après `trim`) est refusé ; les noms en double sont permis.
- **Infrastructure** : `PlaylistStore` (`load` → vide si absent ou illisible,
  `save`).
- **App** : la collection est chargée au lancement ; chaque changement est
  écrit par un fil d'écriture (le plus récent seulement, dans l'ordre).
  Vues `View::Playlists` (racine) et `View::Playlist(PlaylistId)`. Lire /
  Aléatoire / Ajouter à la file passent par les chemins existants
  (`play_list`, `shuffle_list`, `enqueue`) avec les indices de bibliothèque
  des titres trouvés.
- **Menus** : un seul « menu de titre » (sheet comme `album_artist`) qui
  montre les actions selon l'endroit (bibliothèque ou playlist), puis le choix
  de playlist ; une sheet de nom pour créer / renommer ; un dialogue de
  confirmation pour supprimer.

## Laissé au constructeur

- Mise en page exacte, icônes, clés d'éléments.
- Messages courts (toasts) : « Ajouté à <nom> », « <n> titres ajoutés à <nom> ».
