# Sources Jamendo et Internet Archive — conception

Deuxième des trois chantiers « nouvelles sources » (après Bandcamp, avant Jellyfin / Plex). Version visée : **v0.11.0**.

## Intention

Ajouter deux catalogues de musique libre et gratuite à listeningUnicorns :
- **Jamendo** : environ 600 000 titres sous licence Creative Commons, rangés par artiste et par album ;
- **Internet Archive** : les netlabels et les concerts de la Live Music Archive.

On s'en sert pour découvrir et écouter sans rien acheter. On garde ce qui plaît, en streaming ou téléchargé.

L'utilisateur a demandé que l'auteur fasse les choix (« oui » à « je me lance avec mes choix ») et testera tout d'un coup, avec le cast de la v0.10.0. Toutes les décisions ci-dessous sont donc **des choix de l'auteur**.

## Ce qui change par rapport à Subsonic et Bandcamp

Subsonic et Bandcamp sont *la* collection de l'utilisateur. Leur catalogue entier entre dans la bibliothèque. Jamendo et Internet Archive sont d'immenses catalogues publics, qu'on ne peut ni lister en entier ni verser dans la bibliothèque.

D'où le modèle retenu, « **la bibliothèque, c'est ce que je garde** » :
- on **explore** la source depuis Réglages › Sources, comme un serveur aujourd'hui, avec une recherche et une liste de populaires ;
- on **écoute** tout de suite un album ou un titre trouvé, en streaming, sans rien garder ;
- on **ajoute à la bibliothèque** un album qui plaît. Il apparaît alors dans Albums et dans Artistes avec la marque nuage, comme un album Subsonic, et il se lit en streaming et se caste ;
- on **télécharge** un album ou un titre par la file de téléchargement existante, comme pour Subsonic.

## Approches considérées

- **A. Le catalogue de la source = les albums ajoutés (retenue).** Le moule existant (catalogue local, bibliothèque, streaming, cast, téléchargement) sert tel quel. Le `catalog()` de ces sources renvoie les titres des albums que l'utilisateur a ajoutés.
- **B. Exploration seule, sans rien dans la bibliothèque.** C'est plus simple, mais on ne retrouve jamais ce qu'on a aimé, sauf à le télécharger. Écartée.
- **C. Un onglet « Découvrir » à part dans la navigation.** Ça fait un nouvel écran de premier niveau, alors que les pages de parcours d'une source existent déjà. Écartée pour cette version ; on pourra y revenir.

## Objectifs

- Deux nouveaux types de source dans Réglages › Sources : **Jamendo** et **Internet Archive**.
  - **Jamendo** demande un nom (« Jamendo » par défaut) et un **identifiant client** Jamendo. Il est gratuit à créer sur devportal.jamendo.com. Le formulaire porte une ligne d'aide qui le dit.
  - **Internet Archive** ne demande qu'un nom (« Internet Archive » par défaut). Il ne faut ni compte ni clé.
- **Page d'une source** (celle d'un serveur aujourd'hui) :
  - la recherche en haut, comme aujourd'hui ;
  - sans recherche, une section **« Populaires »** d'albums au lieu de la liste de tous les artistes ;
  - les résultats de recherche montrent les artistes, les albums et les titres que la source sait chercher.
- **Page d'un artiste** : ses albums, comme aujourd'hui.
- **Page d'un album** d'une source qui diffuse en streaming (Subsonic, Bandcamp, Jamendo, Internet Archive) :
  - les boutons **« Lire »** et **« Ajouter à la file »**, à côté de « Tout télécharger » ;
  - un appui sur un titre le lit, l'album entier formant la file.
  - Choix de l'auteur : ces boutons valent pour les quatre types de source, pour éviter un cas à part. Pour Subsonic et Bandcamp, ce sont simplement des raccourcis de plus.
- **Ajouter à la bibliothèque** (Jamendo et Internet Archive seulement) :
  - c'est un bouton sur la page d'un album, « Ajouter à la bibliothèque », qui devient « Retirer de la bibliothèque » une fois l'album ajouté ;
  - l'album apparaît dans Albums et Artistes avec la marque nuage dès que ses titres sont connus. L'app ne fait pas de synchronisation complète pour ça : elle ajoute les titres de l'album à la copie locale du catalogue ;
  - le toast dit « Ajouté à la bibliothèque » ou « Retiré de la bibliothèque » ;
  - la liste des albums ajoutés est gardée par source, d'un lancement à l'autre, et supprimée avec la source.
- **Actualiser**, la synchronisation au démarrage et la synchronisation toutes les 6 heures relisent les titres des albums ajoutés, et rien d'autre.
- **Streaming, cast et téléchargement** marchent pour ces deux sources comme pour Subsonic : cache progressif, préchargement, cast relayé par le téléphone, file de téléchargement et dossier par album.
- **Format de téléchargement** par source, dans le formulaire :
  - Jamendo : **MP3** (défaut), **Ogg Vorbis** ou **FLAC** ;
  - Internet Archive : **Original** (défaut, le fichier déposé, souvent du FLAC pour les concerts) ou **MP3**.
- **Streaming** : Jamendo en MP3 (le format `mp32` de Jamendo) ; Internet Archive en MP3 quand l'élément en a un, sinon le fichier original.

## Non-objectifs

- Un onglet « Découvrir » à part (approche C).
- Les listes de lecture, les radios, les favoris et les comptes utilisateurs Jamendo.
- Le reste d'Internet Archive : livres audio, podcasts, 78 tours et « community audio ». Seules les collections **netlabels** et **etree** (Live Music Archive) sont cherchées.
- Afficher la licence de chaque album. Ce sera peut-être plus tard ; les deux sources n'ont que du contenu libre de diffusion.
- Ajouter un artiste entier ou un titre seul à la bibliothèque : on ajoute un album.

## Anti-objectifs

- Faire apparaître l'identifiant client Jamendo dans les logs, les toasts, les messages d'erreur, le `Debug` ou une URL affichée. Il est rangé comme les mots de passe des sources, dans le magasin de secrets, et les URLs qui le portent sont traitées comme des secrets.
- Verser un catalogue public entier dans la bibliothèque, ou ralentir son affichage.
- Casser les sources existantes, leurs catalogues ou leurs téléchargements.
- Envoyer aux appareils de cast autre chose que les URLs du téléphone (c'est déjà le cas).

## Comment marchent les deux services

### Jamendo (API v3.0, documentée)

- Base : `https://api.jamendo.com/v3.0/`. Chaque requête porte `client_id=<id>&format=json`.
- La réponse a la forme `{"headers": {"status": "success"|"failed", "code", "error_message", "results_count"}, "results": [...]}`. Un `status` à `failed` est une erreur. Un identifiant client refusé (code 5 et suivants, à vérifier) se signale par « Identifiant client Jamendo refusé ».
- **Populaires** : `albums?order=popularity_week&limit=50`.
- **Recherche** :
  - `artists?namesearch=<q>&limit=20` ;
  - `albums?namesearch=<q>&limit=30` ;
  - `tracks?search=<q>&limit=30`.
- **Albums d'un artiste** : `albums?artist_id=<id>&limit=200`.
- **Titres d'un album** : `tracks?album_id=<id>&limit=200&order=position`. Champs utiles :
  - `id`, `name`, `duration` (s), `artist_name`, `album_name`, `album_id`, `position` ;
  - `audio` (flux), `audiodownload` et `audiodownload_allowed`.
- **Pochette** : `album_image`, ou `image` d'un album. Le constructeur choisit entre l'URL renvoyée et `https://usercontent.jamendo.com?type=album&id=<id>&width=<taille>`.
- **Flux** : l'URL `audio` d'un titre, en `audioformat=mp32`.
- **Téléchargement** : `audiodownload` avec `audiodlformat=mp32|ogg|flac`. Un titre dont `audiodownload_allowed` vaut faux ne se télécharge pas ; il se lit quand même en streaming. Le téléchargement d'un album saute ces titres et le dit dans un toast.
- `ping` : `albums?limit=1`. Il sert à valider l'identifiant client à l'enregistrement du formulaire, comme la connexion Subsonic aujourd'hui.

### Internet Archive (API publique, sans clé)

- **Un élément (item) = un album.** Son `identifier` sert d'identifiant d'album.
- **Recherche** : `https://archive.org/advancedsearch.php?q=<requête>&fl[]=identifier&fl[]=title&fl[]=creator&fl[]=year&fl[]=date&rows=50&output=json`, avec `sort[]=downloads desc` pour les populaires.
  - La requête est toujours bornée à `mediatype:audio AND collection:(netlabels OR etree)`.
  - Une recherche de l'utilisateur ajoute `AND (<termes>)`, une fois échappés les caractères spéciaux de Lucene.
  - Le JSON contient parfois des caractères de contrôle bruts dans les chaînes : l'analyse doit les tolérer (relevé sur une vraie réponse).
- **Artistes** : le champ `creator`, une chaîne ou une liste. La recherche montre les créateurs distincts des albums trouvés. L'artiste a pour identifiant son nom, et sa page cherche `creator:"<nom>"`.
- **Titres d'un album** : `https://archive.org/metadata/<identifier>`, liste `files`.
  - Un titre est un fichier audio avec `source == "original"`, de format `VBR MP3`, `MP3`, `Flac`, `Ogg Vorbis`, `Apple Lossless Audio`, `WAVE` ou `24bit Flac`.
  - Les dérivés (`source == "derivative"`) ne sont pas des titres. Ils servent de version MP3 de l'original qu'ils nomment dans leur champ `original`.
  - Titre : `title`, sinon le nom du fichier sans extension. Numéro : `track` (« 02 », « 2/10 »). Durée : `length`, en secondes (« 7266.58 ») ou en « mm:ss ».
  - Tri : le numéro, puis le nom du fichier. Artiste : `creator` du fichier, sinon celui de l'élément.
- **Identifiant d'un titre** : `<identifier>/<nom du fichier original>`.
- **Flux et téléchargement** : `https://archive.org/download/<identifier>/<nom encodé>`. Le serveur accepte `Range`.
- **Pochette** : `https://archive.org/services/img/<identifier>`.
- **ping** : la recherche avec `rows=1`.

### Pour les deux

- Le client HTTP est celui des autres sources (`ureq`), avec le même User-Agent générique et les mêmes délais.
- `whole_albums()` vaut faux : on peut télécharger un titre seul.

## Ce qui est décidé dans le code

- `SourceKind` gagne `Jamendo` et `InternetArchive`. `streams()` les inclut.
- `MusicSourcePort` gagne `featured(&self) -> Result<Vec<RemoteAlbum>, SourceError>`, qui renvoie une liste vide par défaut. La page d'une source affiche « Populaires » quand la source en renvoie, et la liste des artistes sinon.
- **Les albums ajoutés** sont gardés par source dans un petit fichier de la configuration, à côté de `catalog-<source>.json`. Le `catalog()` de ces sources relit les titres de chacun de ces albums.
  - Un album qui ne répond plus (retiré de la source) est gardé tel quel dans la copie locale. Il n'est pas supprimé en silence.
  - Le reste de la synchronisation s'arrête à la première erreur réseau, comme aujourd'hui.
- **Ajouter un album** : son id rejoint la liste et ses titres (déjà chargés sur la page) rejoignent la copie locale du catalogue. La bibliothèque se reconstruit.
- **Retirer un album** : il quitte la liste et ses titres quittent la copie locale. Ils restent en lecture s'ils sont dans la file en cours ; le lecteur ne s'interrompt pas.
- Un album ajouté *et* téléchargé suit les règles de doublons existantes : le titre local remplace le titre distant.

## Ce qui est laissé au constructeur

- Le découpage en `crates/infrastructure/src/remote/jamendo.rs` et `internet_archive.rs` (ou des dossiers), avec de faux serveurs pour les tests, comme pour Bandcamp.
- La forme exacte du fichier des albums ajoutés, et la couche qui le gère.
- Où brancher « Lire » et « Ajouter à la file » dans `ui/remote.rs`, en réutilisant la conversion `RemoteTrack → Track` du catalogue.
- La gestion de la pagination des populaires et des recherches : une seule page suffit pour cette version.

## Ce qui reste à vérifier sur les vrais services

- Le code d'erreur exact de Jamendo pour un identifiant client refusé, et le format exact des URLs `audio` et `audiodownload`.
- Les durées et les numéros des titres sur quelques concerts de la Live Music Archive.
- Le temps de réponse de `advancedsearch` sur téléphone.
