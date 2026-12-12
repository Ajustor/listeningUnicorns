# Diffuser vers un Chromecast — conception

Étape 2 de 3 du chantier « cast ». L'étape 1 (diffusion vers un autre
listeningUnicorns, `2026-12-11-cast-entre-appareils-design.md`) est livrée en
0.5.0 à 0.5.2. L'étape 3 sera le HomePod (AirPlay 2), après un essai de
faisabilité.

## Intention

Pouvoir envoyer sa musique sur un Chromecast ou une enceinte Google (Nest,
Google TV, groupe d'enceintes) depuis le bouton « Diffuser », comme vers un
autre listeningUnicorns. Le téléphone reste la télécommande, et **on peut le
verrouiller sans couper la musique**, comme avec Spotify. En revanche,
**fermer l'app arrête la diffusion** (demande de l'utilisateur à l'étape 1,
confirmée).

## Objectifs

- Les Chromecast du réseau apparaissent dans la feuille « Diffuser sur… »,
  à côté des listeningUnicorns, avec leur nom (« Salon ») et un repère de type.
- Choisir un Chromecast y lance le morceau en cours à la même position ; la
  file d'attente continue d'avancer, morceau par morceau, sans blanc entre
  deux morceaux.
- Depuis le téléphone : lecture, pause, avance, morceau suivant ou précédent,
  volume (curseur et touches de volume) agissent sur le Chromecast.
- Le téléphone verrouillé ou l'app en arrière-plan : la musique continue, et
  la file continue d'avancer.
- Fermer l'app (balayée des apps récentes, ou quittée) : le Chromecast
  s'arrête tout de suite. Ce comportement vaut aussi pour la diffusion vers un
  listeningUnicorns, qui aujourd'hui s'arrête seulement 10 s après.
- Si le Chromecast disparaît, ou si une autre app (YouTube…) le prend, la
  lecture revient sur le téléphone en pause, avec un message.
- Les morceaux qu'un Chromecast ne sait pas lire sont sautés avec un message.

## Hors périmètre

- Laisser le Chromecast jouer la file seul, téléphone éteint ou app fermée
  (approche B, écartée).
- Convertir à la volée les formats que le Chromecast ne lit pas (WMA, APE,
  MPC, ALAC…).
- Les morceaux des serveurs personnels non téléchargés : comme à l'étape 1,
  seuls les fichiers présents sur le téléphone sont diffusés.
- Recevoir depuis l'app Google Home ou un autre émetteur Cast : listeningUnicorns
  n'est pas un récepteur Cast.
- Une app réceptrice Cast personnalisée (inscription payante chez Google) :
  on utilise le récepteur multimédia par défaut de Google.

## À ne pas faire

- Ne jamais couper la musique parce que le téléphone se verrouille.
- Ne jamais laisser le Chromecast jouer après la fermeture de l'app.
- Ne pas garder le téléphone éveillé quand rien n'est diffusé.
- Ne pas casser la diffusion vers un listeningUnicorns.

## Approches considérées

- **A. Le téléphone pilote, gardé éveillé (retenue).** Même principe qu'à
  l'étape 1 : le téléphone envoie chaque morceau au Chromecast et lui annonce
  le suivant à l'avance pour enchaîner sans blanc. Il reste éveillé (Wi-Fi et
  processeur) tant qu'une diffusion est en cours. Réutilise presque tout ;
  la file reste celle de l'app (ajouts, aléatoire, réordonnancement intacts).
- **B. Toute la file chargée sur le Chromecast.** Le Chromecast enchaîne seul ;
  le téléphone sert seulement les fichiers, donc doit rester éveillé quand
  même. Chaque modification de la file doit être recopiée sur le Chromecast.
  Beaucoup plus de travail pour un gain faible. Écartée.

L'utilisateur a choisi A.

## Conception

### Découverte

Les Chromecast s'annoncent en mDNS sous `_googlecast._tcp.local.`. Le
`Discovery` de l'étape 1 parcourt aussi ce type. Propriétés TXT utiles :
`id` (identifiant), `fn` (nom affiché), `md` (modèle). Le port annoncé est
utilisé tel quel (8009 en général, un autre pour les groupes d'enceintes).

Un appareil découvert porte désormais un genre : listeningUnicorns ou
Chromecast. Les deux listes sont fusionnées dans la feuille « Diffuser sur… »,
triées par nom, chaque ligne avec un repère (icône ou mention « Chromecast »).
Pas d'accord à demander pour un Chromecast, et rien n'est enregistré pour lui :
la ligne lance la diffusion.

Ordinateurs et téléphones peuvent diffuser vers un Chromecast (le client est
du TLS simple) ; le maintien en éveil ne concerne qu'Android.

### Protocole Cast

Le protocole Cast v2 de Google, implémenté directement (pas de bibliothèque :
celles qui existent tirent OpenSSL, pénible à compiler pour Android) :

- connexion TLS au port annoncé ; le Chromecast présente un certificat
  autosigné, accepté sans vérification (même modèle de confiance « réseau
  local » qu'à l'étape 1) ;
- messages encadrés : longueur sur 4 octets (big-endian) puis un message
  protobuf `CastMessage` (version de protocole, source, destination, espace de
  noms, type de charge, charge texte JSON). Le message est assez simple pour
  être encodé et décodé à la main ;
- espaces de noms : `connection` (CONNECT/CLOSE), `heartbeat` (PING/PONG
  toutes les 5 s), `receiver` (LAUNCH du récepteur multimédia par défaut
  `CC1AD845`, GET_STATUS, SET_VOLUME, STOP), `media` (LOAD, PLAY, PAUSE, SEEK,
  STOP, QUEUE_INSERT, GET_STATUS, MEDIA_STATUS).

Correspondance des états Cast vers `CastStatus` (choix du concepteur) :

- PLAYING, BUFFERING → lecture ; PAUSED → pause ;
- IDLE avec la raison FINISHED et rien derrière → morceau fini (`ended`) ;
- IDLE avec la raison ERROR → refus du morceau (voir « Formats ») ;
- l'app réceptrice remplacée (RECEIVER_STATUS avec un autre `appId` ou une
  autre session), ou notre canal fermé par le Chromecast → **prise par une
  autre app** (`TakenOver`), message « <nom> diffuse maintenant autre chose » ;
- connexion perdue ou sans PONG → échec de `status` (perte après trois).

Ce client Cast implémente le `CastClientPort` de l'étape 1 : `cast` envoie un
LOAD, `control` les commandes, `status` traduit le dernier MEDIA_STATUS reçu
en `CastStatus` (état, position, volume, URL du morceau en cours). Ainsi la
sortie distante `RemoteAudio` de l'étape 1 pilote le Chromecast sans changer :
interrogation chaque seconde, perte après trois échecs, prise par une autre
app quand l'URL en cours change. Une connexion TLS persistante par diffusion,
avec un fil qui lit les messages et répond aux PING ; une connexion tombée, ou
sans PONG depuis 15 s, fait échouer `status`.

Métadonnées envoyées avec LOAD : titre, artiste, album, et la pochette quand
elle existe (affichée par les Chromecast avec écran). Type de flux `BUFFERED`,
type de contenu selon l'extension.

### Enchaîner sans blanc

Le lecteur annonce à la sortie audio le morceau suivant quand il en lance un
(nouvelle méthode de `AudioPort`, sans effet par défaut, appelée aussi quand
la file change). `RemoteAudio` publie alors le suivant et le transmet :

- au Chromecast, par QUEUE_INSERT après le morceau en cours : il l'enchaîne
  seul, sans attendre le téléphone ;
- à un listeningUnicorns, par le `next_url` déjà prévu à l'étape 1 (le
  récepteur le télécharge d'avance ; cette moitié était restée inutilisée).

Le premier envoi se fait par un LOAD portant une file d'un seul morceau
(`queueData`), pour que QUEUE_INSERT soit accepté ensuite. Si la file change
(aléatoire, réordonnancement, retrait), le suivant déjà inséré est retiré
(QUEUE_REMOVE) et le nouveau inséré. L'enchaînement sans blanc est **au mieux** :
si le Chromecast refuse les commandes de file, on revient à un LOAD par
morceau, avec un court blanc. *(Choix du concepteur.)*

Quand le Chromecast passe de lui-même au suivant, l'URL en cours devient celle
du suivant annoncé : `RemoteAudio` le reconnaît (ce n'est pas une prise par une
autre app), signale la fin du morceau, et quand le lecteur lance ce suivant,
`RemoteAudio` adopte la lecture déjà en cours au lieu de la recharger.

### Volume

Pendant une diffusion vers un Chromecast, le curseur de volume de l'app et les
touches de volume du téléphone règlent **le volume du Chromecast** (SET_VOLUME
du récepteur), et laissent celui du téléphone tel quel, comme Spotify. Les
touches marchent aussi téléphone verrouillé ou app en arrière-plan : la
session multimédia Android passe en volume distant (`VolumeProvider`) pendant
la diffusion, et revient au volume local à la fin. Le volume affiché suit
celui que le Chromecast annonce (il peut aussi être changé depuis Google Home).
*(Choix du concepteur, d'après « comme sur Spotify ».)*

### Garder le téléphone éveillé

Tant qu'une diffusion est en cours (vers un Chromecast ou un listeningUnicorns),
sur Android :

- le service de lecture reste au premier plan, même en pause (aujourd'hui il
  quitte le premier plan en pause) ;
- il tient un verrou de réveil partiel et un verrou Wi-Fi haute performance,
  comme le service de téléchargement ; les deux sont rendus dès la fin de la
  diffusion.

Ainsi, téléphone verrouillé : le serveur de fichiers répond, l'interrogation
chaque seconde continue, et la file avance.

Une diffusion en pause depuis 15 minutes s'arrête d'elle-même (retour local
en pause, message), pour ne pas garder le téléphone éveillé indéfiniment.

### Fermer l'app arrête la diffusion

À la fermeture de l'app (`onTaskRemoved` et `onDestroy` de l'activité quand elle
se termine, qui appellent déjà `PlaybackService.closeApp`), un appel natif
synchrone arrête la diffusion en cours avant que le processus ne soit tué :
STOP du récepteur au Chromecast (l'app de Google se ferme, l'écran revient à
son affichage de veille), ou `stop` au listeningUnicorns. Il attend au plus
1 s ; un appareil déjà injoignable est abandonné. Le même STOP du récepteur
sert au retour sur « Cet appareil ». Sur ordinateur, fermer la fenêtre fait
de même. *(Choix du concepteur.)*

Si le téléphone disparaît sans avoir pu prévenir (processus tué, Wi-Fi perdu) :
un listeningUnicorns s'arrête après 10 s sans nouvelles (0.5.2) ; un
Chromecast finit le morceau en cours et le suivant déjà annoncé, puis
s'arrête faute de fichiers.

### Formats

Lus par le récepteur par défaut : MP3, AAC/M4A (AAC), FLAC, OGG Vorbis, Opus,
WAV. Un morceau d'un autre format est sauté avant l'envoi, avec le message
« <titre> : format non lu par <nom> : sauté ». Un morceau que le Chromecast
refuse quand même (MEDIA_STATUS en erreur, ex. un M4A en ALAC) est sauté de la
même façon. Trois refus de suite arrêtent la diffusion (retour local en pause).

### Serveur de fichiers

Deux corrections laissées de côté à l'étape 1, nécessaires ici :

- une en-tête `Range` invalide ou à plusieurs plages est ignorée (réponse 200
  avec le fichier entier), au lieu de 416 ;
- `HEAD /media/<jeton>` répond avec les en-têtes (taille, type, `Accept-Ranges`)
  sans le contenu.

Le partage de la pochette (`/cover/<jeton>`) revient, retiré à l'étape 1 faute
d'usage : le fichier de pochette est créé à la publication et supprimé quand
son morceau quitte le partage.

### Interface

- Feuille « Diffuser sur… » : les Chromecast parmi les appareils, avec leur
  repère. Pas de fenêtre d'accord pour eux.
- Pendant la diffusion, le bouton affiche « Sur <nom> » comme à l'étape 1.
- Messages : « <nom> diffuse maintenant autre chose » (prise par une autre
  app), « <nom> ne répond plus » (perte), « Diffusion arrêtée après 15 minutes
  de pause » (pause trop longue), plus les messages de format ci-dessus.

## Risques

- **Pas de Chromecast pour tester ici.** Le protocole est testé contre un faux
  Chromecast local (serveur TLS qui parle Cast) ; l'essai réel se fait par
  l'utilisateur sur la version publiée.
- **Économie d'énergie des fabricants** (Xiaomi, Samsung…) : certaines
  surcouches tuent quand même les apps en arrière-plan. Le Fairphone de
  l'utilisateur suit Android de près ; pas de contournement prévu.
- **Batterie** : le téléphone reste éveillé pendant une diffusion. C'est le
  prix de « verrouiller sans couper », comme chez Spotify.
- **Groupes d'enceintes** : un groupe se comporte comme un Chromecast sur un
  autre port ; non testé.

## Laissé au concepteur

- Le découpage exact du client Cast (encodage protobuf, fil de lecture,
  correspondance requêtes/réponses par `requestId`).
- La forme de la nouvelle méthode d'`AudioPort` pour annoncer le suivant, et
  quand le lecteur la rappelle (file modifiée, aléatoire, répétition).
- Le repère visuel des Chromecast dans la feuille.
- Le faux Chromecast des tests.
