# Sources distantes et podcasts, hors ligne

Date : 2026-12-09 · Branche : `feat/streaming-sources` · Statut : validé

## Intention

listeningUnicorns doit rester **le seul lecteur** dont on a besoin : la musique
locale, celle d'un serveur perso et les podcasts, au même endroit. Ce qu'on
récupère d'une source doit pouvoir s'écouter **hors ligne**. Ce sont les mots de
l'utilisateur, et c'est le critère de réussite : sans réseau (métro, avion), tout
ce qui a été récupéré se lit comme un fichier local.

## Objectifs

1. **Serveurs perso** : se connecter à un serveur, parcourir son catalogue
   (artistes, albums, recherche) et télécharger un titre, un album ou un artiste.
   Les fichiers téléchargés rejoignent la bibliothèque : Titres, Albums,
   Artistes, pochettes, recherche.
2. **Podcasts** : s'abonner (par URL de flux RSS ou par recherche), voir les
   épisodes, en télécharger, et les écouter en reprenant là où on s'était arrêté.
3. Prévoir dès le modèle une **lecture en direct ultérieure** (approche C),
   sans la construire maintenant.

## Hors périmètre (pour cette fois)

- Lecture en direct sans téléchargement : c'est la phase suivante, et le modèle
  la prévoit.
- YouTube, YouTube Music, Spotify, Deezer, Apple Music. Récupérer leur audio
  enfreint leurs conditions (YouTube interdit de séparer l'audio) ou impose de
  contourner un DRM (Spotify). Ce n'est pas un manque technique, c'est une limite
  qu'on ne franchit pas.
  **Révisé le 2026-12-24 par l'utilisateur, pour YouTube Music seulement** :
  écoute en ligne sans compte, sans téléchargement. Voir
  `2026-12-24-youtube-music-design.md`. Le reste de l'exclusion tient.
- Transcodage, synchronisation des suppressions vers le serveur, scrobbling,
  playlists du serveur. Les playlists seraient un bon ajout plus tard.
- Téléchargement automatique des nouveaux épisodes : on affiche seulement qu'il
  y en a de nouveaux.

## Anti-objectifs (échec même si « ça marche »)

- Une interface qui fige pendant un appel réseau ou un téléchargement : tout
  passe par des threads et revient par des canaux, comme le scan aujourd'hui.
- Un mot de passe qui apparaît dans un log, un toast ou une URL affichée.
- Un fichier à moitié téléchargé qui apparaît dans la bibliothèque.
- Une bibliothèque locale abîmée : rien n'est écrit dans le dossier de musique
  de l'utilisateur.

## Contexte : le code aujourd'hui

- Clean architecture : `domain` (entités `Track` avec `path`, `TrackId` dérivé
  du chemin), `application` (`LibraryUseCase`, ports
  `LibraryScannerPort` / `AudioPort`), `infrastructure` (rodio, lofty, walkdir,
  dépôts en mémoire et SQLite), `app` (Rune : état `state.rs`, vues `ui/`).
- `LibraryUseCase::scan_and_index(path)` vide le dépôt, puis indexe **un seul**
  dossier.
- Les réglages sont de petits fichiers dans `~/.config/listening-unicorns/`
  (`setting_file`).
- Navigation : 4 entrées (Titres, Albums, Artistes, Réglages), dans la barre
  latérale sur desktop et en onglets sur mobile.
- `ureq` est déjà utilisé, pour les mises à jour.
- Android : `INTERNET` et `READ_MEDIA_AUDIO` sont déjà demandées ;
  `platform.rs` expose des fonctions JNI.

## Approches envisagées

| | Approche | Compromis |
|---|---|---|
| A | Tout finit en fichier local : on parcourt, on télécharge, le scanner retrouve les fichiers | Simple, hors ligne natif, lecteur inchangé ; pas d'écoute avant téléchargement |
| B | Les titres distants sont des titres comme les autres, lus en direct, avec un bouton « hors ligne » | Écoute immédiate ; refonte lourde du lecteur (flux réseau, tampon, coupures, Android) |
| **C** | **A maintenant, avec la notion de source dans le modèle pour ajouter B plus tard** | **Retenue par l'utilisateur** : couvre le besoin hors ligne tout de suite, sans fermer la porte au direct |

## Conception

### 1. Dossier géré

- Tout ce qui est téléchargé va dans un **dossier géré par l'app**, jamais
  dans le dossier de musique de l'utilisateur :
  - desktop : `<data_dir>/listening-unicorns/Hors ligne/`
    (`~/.local/share/…` sous Linux, `%APPDATA%` sous Windows,
    `~/Library/Application Support/…` sous macOS). *(Mon choix : le dossier de
    musique par défaut est `~/Music`, donc mettre le dossier géré à
    l'intérieur violerait l'anti-objectif. Un bouton « Ouvrir le dossier »
    dans Réglages permet d'y accéder.)*
  - Android : le stockage externe propre à l'app
    (`getExternalFilesDir(DIRECTORY_MUSIC)`, via JNI dans `platform.rs`).
    Aucune permission n'est nécessaire, mais tout est effacé si l'app est
    désinstallée. *(Mon choix : écrire dans le dossier Musique partagé
    demanderait MediaStore ou MANAGE_EXTERNAL_STORAGE.)*
- Organisation :
  - `Serveurs/<id de la source>/<Artiste>/<Album>/<nn> - <Titre>.<ext>`
    *(Mon choix : l'identifiant plutôt que le nom, pour qu'un renommage ne
    déplace rien.)*
  - `Podcasts/<Podcast>/<AAAA-MM-JJ> - <Épisode>.<ext>`
  - Les noms sont nettoyés (caractères interdits, longueur).
- Téléchargement dans `<fichier>.part`, puis renommage une fois le fichier
  complet. Le scanner ignore les `.part`.
- **Scan sur plusieurs racines** : `LibraryUseCase` indexe le dossier de musique
  **et** le dossier géré. Comme `TrackId` vient du chemin, un fichier vu deux
  fois (dossier géré placé dans le dossier de musique) n'est pas dupliqué.

### 2. Modèle (`domain`)

- `SourceId` (UUID) et `Source { id, kind: SourceKind, name, base_url, user }`,
  avec `SourceKind::{Subsonic, Jellyfin}`. Le secret n'est pas dans l'entité.
- `RemoteRef { source: SourceId, item: String }` : identifiant d'un élément
  côté serveur, ou URL d'un épisode. C'est la notion de source qui permettra la
  lecture en direct plus tard.
- Catalogue distant : `RemoteArtist`, `RemoteAlbum`, `RemoteTrack` (titre,
  artiste, album, numéro, durée, taille, suffixe, `RemoteRef`, pochette).
- Podcasts : `Podcast { feed_url, title, author, image_url, episodes }` et
  `Episode { guid, title, published, duration, enclosure_url, size, mime }`.
- `Track` reste tel quel. Le lien entre un fichier téléchargé et son origine
  est tenu par l'index de téléchargements (§4).

### 3. Ports (`application`)

- `MusicSourcePort` (une implémentation par type de serveur) :
  `ping()`, `artists()`, `albums_of(artist)`, `album_tracks(album)`,
  `search(query)`, `cover(ref, size) -> bytes`, `download(track, writer)`, qui
  écrit le fichier original au fur et à mesure et remonte la progression.
- `PodcastPort` : `fetch(feed_url) -> Podcast`,
  `search(query) -> Vec<PodcastSummary>`, `download(episode, writer)`.
- `DownloadUseCase` : une file de téléchargements (un ou deux à la fois), avec
  la progression par élément, l'annulation, et `.part` puis renommage. À la
  fin, le fichier est ajouté au dépôt **sans rescanner toute la bibliothèque**
  (`scanner.read_track(path)` sur ce seul fichier).
- `PodcastUseCase` : abonnements, rafraîchissement, épisodes vus ou écoutés,
  position de reprise.

### 4. Infrastructure

- **Subsonic / OpenSubsonic** en premier : un seul client couvre Navidrome,
  Gonic, Airsonic, Ampache et d'autres. Authentification par jeton (`t` = md5 de
  mot de passe + sel, `s` = sel), réponses en JSON (`f=json`). Endpoints :
  `ping`, `getArtists`, `getArtist`, `getAlbum`, `search3`, `getCoverArt`, et
  `download` (le fichier original, pas `stream`, qui peut transcoder).
- **Jellyfin** en second : `POST /Users/AuthenticateByName` donne un jeton ;
  `/Items` filtré par artiste ou album ; `/Items/{id}/Download`.
- **Podcasts** : flux RSS 2.0 avec les balises iTunes, lus avec `quick-xml` ou
  la crate `rss`. Recherche : API iTunes Search (`media=podcast`), gratuite et
  sans clé. *(Mon choix ; Podcast Index demanderait une clé.)* Import OPML :
  souhaitable, en option.
- **Tags** : les fichiers d'un serveur arrivent avec leurs tags. Pour un épisode
  de podcast, on écrit avec lofty des tags manquants cohérents (titre = épisode,
  artiste = podcast, album = podcast, genre = `Podcast`, pochette = image du
  podcast).
- **Persistance** dans `~/.config/listening-unicorns/` (desktop) ou le dossier
  de données de l'app (Android) :
  - `sources.json` : les sources, sans secret ;
  - `secrets/<source-id>` : mot de passe ou jeton, fichier en droits 0600
    (*mon choix : pas de trousseau système, qui n'existe pas de la même façon
    sur Android*) ;
  - `podcasts.json` : abonnements, épisodes connus, écoutés, position ;
  - `downloads.json` : index chemin → `RemoteRef`, qui sert au badge « déjà
    téléchargé » et à la phase « direct ».
- Réseau : `ureq` (déjà présent), avec des délais d'attente ; les erreurs sont
  traduites en messages courts en français, comme dans `update.rs`.

### 5. Interface

*(Mes propositions, à corriger.)*

- **Navigation** : on ajoute **Podcasts**, ce qui fait 5 entrées. La barre
  d'onglets mobile tient 5 entrées.
- **Réglages › Sources** : ajouter un serveur (type, adresse, utilisateur, mot
  de passe, bouton « Tester »), le renommer, le supprimer.
- **Parcourir un serveur** : depuis Réglages › Sources, ou depuis un bouton
  « Serveurs » en tête de la vue Albums. Liste d'artistes, puis albums, puis
  titres. Chaque ligne a un bouton télécharger (titre, album entier, artiste
  entier) et un badge « téléchargé ».
- **Podcasts** :
  - la liste des abonnements avec le nombre de nouveaux épisodes ;
  - la page d'un podcast avec ses épisodes (date, durée, téléchargé ou non,
    progression d'écoute) ;
  - « + » pour s'abonner par recherche ou par URL ;
  - la lecture reprend à la dernière position ; un épisode est marqué écouté
    à 95 %.
  - *(mon choix)* lire un épisode remplace la file par ce seul épisode, et rien
    n'enchaîne à la fin. La position est relevée dans `poll` (état de l'app),
    puis enregistrée toutes les 10 s, à la pause et à la fermeture.
- Les épisodes n'apparaissent **pas** dans Titres, Albums et Artistes : ils
  sont filtrés par leur emplacement sous `Podcasts/`.
- **Téléchargements** : une pastille avec le nombre en cours (barre latérale ou
  mini-lecteur), un panneau avec la progression et l'annulation, et un toast à
  la fin.
- Thème : la palette de la suite (accent cyan) ; les nouveaux éléments
  réutilisent `widgets.rs`.

### 6. Téléchargements en arrière-plan (Android)

Décision de l'utilisateur : **dès la v1**, les téléchargements continuent quand
l'app passe en arrière-plan ou que l'écran s'éteint. On peut lancer un album et
ranger le téléphone.

- Un service Android en premier plan (`DownloadService`, en Kotlin dans
  `android/java/`) démarre quand la file de téléchargements n'est plus vide et
  s'arrête quand elle est vide. Sa notification persistante indique
  « Téléchargement 3/12 · Titre », avec un bouton « Annuler tout ».
- Manifeste : permissions `FOREGROUND_SERVICE`,
  `FOREGROUND_SERVICE_DATA_SYNC` et `POST_NOTIFICATIONS` (demandée au premier
  téléchargement sur Android 13+), plus la déclaration du service avec
  `foregroundServiceType="dataSync"`.
- Le travail reste en Rust : les threads de téléchargement vivent dans le
  processus, et le service sert seulement à garder ce processus en vie. Rust
  appelle `startDownloads` / `updateDownloads(n, total, titre)` / `stopDownloads`
  par JNI (`platform.rs`, comme `nativeAudioFocus`). Le bouton « Annuler tout »
  revient vers Rust par une fonction native.
- La file reste en mémoire : si le système tue quand même le processus, les
  téléchargements en cours sont perdus, comme lorsqu'on ferme l'app.
- Desktop : rien à faire, les threads tournent tant que l'app est ouverte.

### 7. Erreurs et cas limites

- Serveur injoignable : un message clair et un bouton « Réessayer » ; le
  contenu déjà téléchargé reste lisible.
- Mot de passe refusé : la source est marquée « à reconnecter ».
- Disque plein ou erreur d'écriture : le téléchargement passe en échec, le
  `.part` est supprimé, et un toast l'annonce.
- Une coupure en cours de téléchargement ne laisse aucun fichier visible. On
  relance de zéro, sans reprise partielle en v1.
- Flux RSS invalide ou partiel : on garde les épisodes lisibles et on ignore
  les autres.
- **Suppression dans l'app** *(mon choix : indispensable sur Android, où le
  dossier géré est caché)* : on peut supprimer un titre, un album ou un
  épisode téléchargé, ou tous les épisodes écoutés d'un podcast. Le fichier,
  l'entrée du dépôt et l'index sont mis à jour ensemble.
- Supprimer une source ou se désabonner d'un podcast : l'app demande
  « Supprimer aussi les N fichiers téléchargés ? ». Si on répond non, les
  fichiers restent dans la bibliothèque comme des fichiers locaux.
- File de téléchargements **en mémoire** *(mon choix)* : si on ferme l'app,
  les téléchargements en cours sont perdus et on les relance à la main.
- Serveur en `http://` *(mon choix)* : c'est autorisé, avec un avertissement
  « connexion non chiffrée » à l'ajout de la source. Sur Android, un
  `networkSecurityConfig` autorise le trafic en clair. Les certificats
  auto-signés ne sont pas gérés en v1.
- Un fichier supprimé à la main disparaît au rescan, et son badge
  « téléchargé » aussi (l'index est recalculé à partir des fichiers présents).

### 8. Tests

- Client Subsonic et client Jellyfin testés sur des réponses JSON enregistrées
  (fixtures), sans réseau ; le calcul du jeton Subsonic est testé à part.
- Analyse RSS sur des flux réels enregistrés (iTunes, Podcasting 2.0) et un
  flux cassé.
- `DownloadUseCase` : un faux port qui écrit des octets, puis on vérifie
  `.part`, le renommage, l'annulation et l'échec.
- Tests d'interface sans fenêtre, comme `tests.rs` : ajouter une source,
  naviguer, lancer un téléchargement, reprendre un épisode.
- Scènes de capture `--snap` : `sources`, `browse`, `podcasts`, `episode`.

## Découpage proposé

1. **Socle** : dossier géré, scan sur plusieurs racines, index de
   téléchargements, file de téléchargements (sans source réelle), service
   Android en premier plan.
2. **Subsonic** : client, Réglages › Sources, parcours, téléchargement.
3. **Podcasts** : abonnement, épisodes, téléchargement, reprise, onglet.
4. **Jellyfin** : second client, même interface.
5. *(Plus tard)* Lecture en direct, à partir de `RemoteRef`.

Chaque étape est livrable seule et laisse l'app dans un état utilisable.

## Laissé au développeur

- Le choix entre `quick-xml` et `rss` pour les flux.
- Le nombre de téléchargements simultanés (1 ou 2).
- La forme exacte de la pastille et du panneau de téléchargements, dans le
  style existant.
- Le format JSON des fichiers de persistance.
