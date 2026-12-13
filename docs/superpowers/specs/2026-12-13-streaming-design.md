# Streaming depuis les serveurs — conception

Chantier « streaming », demandé après la v0.7.1. Il se livre en trois versions :

1. **v0.8.0** : le catalogue Subsonic dans la bibliothèque, la lecture en streaming et la file mélangée (ce document) ;
2. Bandcamp en streaming ;
3. le cast (Chromecast et vers une autre app listeningUnicorns) des titres en streaming.

Les étapes 2 et 3 auront leur propre conception. Ce document fixe ce qu'elles réutiliseront.

## Intention

L'utilisateur veut écouter les albums de son serveur sans les télécharger d'abord, et les retrouver avec le reste de sa musique au lieu d'aller les chercher dans Réglages › Sources.

**Ce qu'il a choisi :**
- **(b) Une file mélangée :** titres locaux et titres du serveur dans la même file, avec une action « Ajouter à la file ».
- **Les albums du serveur affichés dans la page Albums**, avec une marque de streaming.
- **Tout le catalogue de chaque serveur**, avec un filtre pour n'afficher que ce qui est sur l'appareil.
- **L'approche A :** les titres des serveurs entrent dans la bibliothèque comme des titres « distants ». Le lecteur les lit au travers d'un cache, et il démarre dès les premières secondes reçues.

## Objectifs (v0.8.0)

- Les albums et les titres de chaque source Subsonic apparaissent dans Albums, dans Artistes et dans la recherche, avec une petite icône nuage.
- **Filtre :** un filtre « Tout / Sur l'appareil » en haut de la page Albums et de la page Artistes, qui vaut pour les deux pages. Par défaut, « Tout ».
  - Choix de l'auteur : le filtre est retenu d'un lancement à l'autre, avec les autres réglages.
- **Lecture :** lancer un album, un artiste ou un titre distant marche comme pour un titre local. La file peut mêler titres locaux et distants ; le passage au suivant, l'aléatoire, la répétition et le saut en avant ou en arrière se comportent comme aujourd'hui.
- **« Ajouter à la file »** sur un album et sur un titre, locaux comme distants. Le titre ou l'album s'ajoute en fin de file sans couper la lecture ; si rien ne joue, il démarre.
- **Démarrage rapide :** la lecture d'un titre distant démarre dès qu'il y a de quoi décoder, sans attendre le fichier entier. Le titre suivant de la file est préchargé pour enchaîner sans blanc.
- **Qualité :** un réglage « Qualité en streaming » par source Subsonic : Origine (par défaut), MP3 320, MP3 192 ou MP3 128 kbps.
- **Sans réseau :** les albums distants restent affichés, mais grisés. Les toucher affiche « Hors connexion ». Un titre distant que la file atteint sans réseau est sauté, avec un toast.
- **Téléchargement :** depuis la page d'un album distant de la bibliothèque, on peut aussi télécharger l'album, en passant par la file de téléchargement existante.
- Le widget Android, la notification et les commandes du casque marchent pour les titres distants comme pour les locaux, pochette comprise.

## Non-objectifs (v0.8.0)

- Bandcamp en streaming : c'est l'étape 2. Les sources Bandcamp restent comme aujourd'hui, parcourues dans Réglages › Sources.
- Caster un titre distant : c'est l'étape 3. En v0.8.0, le cast refuse avec le toast « Cast des titres en streaming : bientôt » si la file en contient.
- Afficher les titres distants dans l'onglet Dossiers : ils n'ont pas de dossier.
- Les listes de lecture, les favoris et les notes des serveurs Subsonic.
- Garder la file de lecture d'un lancement à l'autre : l'app ne le fait pas aujourd'hui.

## Anti-objectifs

- Ralentir le démarrage ou l'affichage de la bibliothèque locale en attendant le réseau. Le catalogue distant se charge depuis sa copie locale, puis il est rafraîchi en tâche de fond.
- Casser la bibliothèque locale. Une analyse des fichiers ne doit jamais effacer les titres distants, et un titre distant ne doit jamais être écrit dans l'index de la bibliothèque locale.
- Afficher deux fois un album présent à la fois sur l'appareil et sur le serveur (voir « Doublons »).
- Laisser le cache de streaming remplir le téléphone.
- Faire apparaître le mot de passe ou le jeton Subsonic dans les logs, les toasts, les erreurs ou le `Debug`. Les URLs de streaming portent `t=` et `s=` : elles sont traitées comme des secrets, comme les URLs de téléchargement aujourd'hui.

## Approches considérées

- **A. Les titres distants font partie de la bibliothèque (retenue).** Le modèle `Track` sait d'où vient un titre. Albums, Artistes, la recherche, la file et l'historique de navigation les traitent sans cas particulier. Seule la lecture, l'analyse des fichiers et les endroits qui touchent un fichier font la différence.
  - C'est le plus gros changement de départ, mais Bandcamp (étape 2) puis Jamendo et Jellyfin en profiteront sans travail en plus.
- **B. Un mélange seulement à l'affichage.** Les pages fusionneraient deux listes, et la file accepterait deux sortes d'éléments. C'est plus rapide à montrer, mais chaque écran devrait traiter les deux sortes à part. Écartée.
- **Lecture directe depuis le réseau, sans cache.** On ne pourrait ni avancer dans un titre ni enchaîner proprement en 4G. Écartée.

## Ce qui est décidé

### Le modèle

- `Track` gagne un champ `remote: Option<RemoteRef>`, avec `serde(default)`. Il vaut `None` pour un fichier local.
- **L'identifiant** d'un titre distant est stable : `TrackId` en UUID v5 sur `remote:<source>/<item>`. Il ne croise jamais un identifiant tiré d'un chemin.
- **Son `path`** est vide. Tout code qui lit `track.path` doit d'abord vérifier `remote`. C'est le cas :
  - de l'arbre des dossiers et du tri par chemin ;
  - de la suppression et de l'analyse des fichiers ;
  - de la pochette intégrée au fichier ;
  - du cast ;
  - de la vérification « déjà téléchargé ».
- Les albums de `set_library` gardent leur clé (titre, artiste de l'album). Un `Album` sait s'il contient au moins un titre local ; c'est ce qui sert au filtre et à la marque nuage.

### Le catalogue

- **Synchronisation par source Subsonic :** `search3` avec une requête vide, page après page (`songCount=500`, `songOffset`), jusqu'à une page vide. On obtient ainsi tous les titres en peu de requêtes. Navidrome, Gonic et Airsonic acceptent la requête vide.
  - **Si le serveur refuse la requête vide :** l'app essaie de lire la liste des albums (`getAlbumList2`, `type=alphabeticalByName`, paginée), puis `getAlbum` album par album. La lecture s'arrête au premier échec.
- **Le port** `MusicSourcePort` gagne `catalog(&self, progress) -> Result<Vec<RemoteTrack>, SourceError>`. L'implémentation par défaut renvoie une liste vide ; c'est le cas de Bandcamp en v0.8.0.
- **Copie locale :** un fichier JSON par source dans le dossier de configuration, `catalog-<source>.json`. Il contient les `RemoteTrack` et la date de synchronisation.
  - Il est chargé au démarrage, en même temps que l'index de la bibliothèque et sans réseau.
  - Il est réécrit à chaque synchronisation réussie.
  - Il est supprimé avec sa source. Les titres de cette source quittent alors la bibliothèque et la file.
- **Quand synchroniser :**
  - au démarrage, puis toutes les 6 heures tant que l'app tourne ;
  - à l'ajout ou à la modification d'une source ;
  - à la demande, par « Actualiser » dans Réglages › Sources.
  - En cas d'échec, l'ancienne copie reste en place, et le toast n'apparaît que pour une synchronisation demandée à la main.
- **Les pochettes** des titres distants passent par le cache de pochettes distantes existant (`remote_cover`).

### Les doublons

- **Un titre distant déjà téléchargé** n'est pas affiché : le titre local le remplace. On le repère par l'index des téléchargements, qui relie une `RemoteRef` à un chemin.
- **Un album distant qui a la même clé qu'un album local** (titre et artiste normalisés par `normalize`) ne forme qu'un seul album :
  - ses titres distants qui manquent en local s'y ajoutent, avec la marque nuage ;
  - un titre distant qui a le même numéro et le même titre normalisé qu'un titre local est masqué.
- **Le filtre « Sur l'appareil »** masque les titres distants et les albums qui n'ont que des titres distants.

### La lecture

- **`AudioPort::play` garde un chemin.** Pour un titre distant, ce chemin est celui de son fichier de cache. `RodioPlayer` reçoit le gestionnaire du cache : pour un fichier encore en cours de téléchargement, il ouvre un lecteur qui attend les octets au lieu de s'arrêter à la fin provisoire du fichier. Les autres sorties (cast, sortie muette) ne changent pas.
  - Choix fait au plan : ça évite de changer toutes les implémentations d'`AudioPort`. Contrainte : `application` ne dépend ni de `ureq` ni de `rodio`.
- **Résolution :** `PlayerUseCase` reçoit un port `MediaResolver`. Pour un titre distant, il demande son chemin de cache. Tant que le début du titre n'est pas arrivé, le lecteur est « en chargement », et c'est son `tick` qui lance la lecture dès que le début est là. L'interface n'est jamais bloquée en attendant le réseau.
- **Cache progressif :**
  - Un titre distant est téléchargé dans `<dossier de cache>/stream/<hash de la ref>.<ext>` par un fil dédié.
  - Le lecteur lit ce fichier pendant qu'il grossit. Une lecture au-delà de ce qui est reçu attend les octets, et un saut au-delà de ce qui est reçu attend aussi.
  - Une fois complet, le fichier sert pour les relectures.
- **Démarrage et attente :** le lecteur démarre dès que le décodeur arrive à s'initialiser. Pendant l'attente, l'état affiché est « Chargement… », à la place de la position du titre.
- **Coupure réseau :** le téléchargement reprend avec un en-tête `Range` depuis l'octet reçu, jusqu'à 3 essais espacés de 1 puis 3 puis 10 secondes. Si les trois échouent, le titre est sauté et le toast « <titre> : lecture impossible (réseau) » s'affiche.
- **Préchargement :** quand le titre en cours est entièrement reçu, et si le suivant est distant, son téléchargement démarre. Il y a au plus deux téléchargements de streaming à la fois, le titre en cours et le suivant.
- **Plafond du cache :** 500 Mo. Au-delà, les fichiers les plus anciennement lus sont supprimés, sans jamais toucher au titre en cours ni au suivant.
- **Vidage :** le cache est vidé quand on supprime une source et quand on change sa qualité. Il ne l'est pas à la fermeture de l'app, pour que les relectures restent rapides.
- **Requête Subsonic :** `stream.view?id=<item>`.
  - En qualité Origine, avec `format=raw`.
  - Sinon, avec `format=mp3&maxBitRate=<320|192|128>`.
  - L'extension du fichier de cache vient du `suffix` du titre en qualité Origine, et `mp3` sinon.
- **La durée** affichée vient du catalogue, sans attendre le décodeur.

### L'interface

- **La marque nuage** est l'icône de 12 px en `p.dim`. Elle se place à côté du titre de l'album sur sa vignette, et à côté de chaque titre distant dans la page d'un album ou d'une liste.
- **Le filtre** est une paire de pastilles « Tout » / « Sur l'appareil », dans le style des pastilles existantes de la page Albums. Il est placé en haut des pages Albums et Artistes.
- **Hors connexion :** les vignettes et les lignes distantes sont grisées (opacité 0,5).
- **« Ajouter à la file »** :
  - sur la page d'un album, c'est un bouton à côté de « Lire » ;
  - sur une ligne de titre, c'est une entrée du menu, ou un appui long sur téléphone.
  - Le toast dit « Ajouté à la file » ou « <n> titres ajoutés à la file ».
- **Qualité en streaming :** c'est un sélecteur dans le formulaire d'une source Subsonic, comme le format de Bandcamp. Le choix est stocké dans `Source.format`, qui vaut `None` pour Origine.
- **Réglages › Sources :** la ligne d'une source Subsonic montre le nombre de titres du catalogue et la date de la dernière synchronisation, par exemple « 12 430 titres · il y a 2 h ». Un bouton « Actualiser » lance une synchronisation.

### Ce qui ne change pas

- La navigation d'un serveur depuis Réglages › Sources reste là telle quelle.
- La file de téléchargement, les dossiers par album et l'index des téléchargements gardent leur fonctionnement.
- Les sources Bandcamp restent hors de la bibliothèque jusqu'à l'étape 2.

## Ce qui est laissé au développeur

- La façon dont `RodioPlayer` construit le décodeur sur un fichier qui grossit (`rodio::Decoder` accepte un `Read + Seek`).
- Où vit le gestionnaire du cache de streaming. Il doit pouvoir être testé sans réseau, avec une fausse source.
- Le découpage du travail entre `domain`, `application`, `infrastructure` et `app`, dans le respect de l'architecture actuelle.
- Le moment où la page Albums se reconstruit après une synchronisation, sans coupure de la lecture ni perte de la position de défilement.

## Ce qui reste à vérifier sur un vrai serveur

- `search3` avec une requête vide sur le serveur de l'utilisateur, et le temps de synchronisation d'un gros catalogue.
- La lecture progressive d'un FLAC : `symphonia` peut lire la fin du fichier pour sa durée. Si c'est le cas, prévoir un repli qui attend le fichier entier pour ce format.
