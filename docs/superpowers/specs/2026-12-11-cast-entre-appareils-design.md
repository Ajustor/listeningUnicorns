# Diffuser vers un autre listeningUnicorns — conception

Étape 1 de 3 du chantier « cast ». Les étapes suivantes sont le Chromecast,
qui réutilisera la diffusion réseau décrite ici, puis le HomePod (AirPlay 2),
précédé d'un essai de faisabilité.

## Intention

Envoyer ce qu'on écoute sur un autre appareil du même réseau où tourne
listeningUnicorns, par exemple un PC branché aux enceintes ou une tablette. Le
téléphone devient alors la télécommande. L'utilisateur veut à terme caster
aussi vers Chromecast et HomePod, et a validé l'ordre : listeningUnicorns
d'abord, parce que c'est entièrement maîtrisé et que la diffusion réseau sert
ensuite au Chromecast.

## Objectifs

- **Découverte :** sans configuration, les appareils listeningUnicorns ouverts
  sur le même réseau local apparaissent dans « Diffuser sur… », sur Android
  comme sur ordinateur.
- **Diffuser :** la lecture continue sur l'appareil choisi, au même endroit du
  morceau. L'appareil local se met en pause.
- **Télécommande :**
  - l'émetteur garde la main : lecture/pause, suivant/précédent, déplacement
    dans le morceau, volume, file d'attente ;
  - sa notification et son widget pilotent aussi l'appareil distant ;
  - l'enchaînement des morceaux se fait seul.
- **Récepteur :**
  - il affiche ce qu'il joue et l'appareil d'origine (« Diffusé depuis
    Pixel 8 ») ;
  - on peut y mettre en pause ou arrêter, et l'émetteur le voit ;
  - sur Android, il joue avec sa notification habituelle, ce qui le garde en
    vie en arrière-plan.
- **Revenir sur cet appareil :** la lecture distante s'arrête et reprend en
  local à la même position.
- **Accord :** un appareil inconnu doit être accepté une fois sur le
  récepteur, puis il est retenu. C'est le choix de l'utilisateur.

## Hors périmètre

- Chromecast et HomePod (étapes 2 et 3).
- Diffuser vers plusieurs appareils à la fois, ou synchroniser des pièces.
- Chiffrer le flux sur le réseau local : HTTP simple (voir les risques).
- Caster les morceaux d'un serveur Subsonic non téléchargés : seuls les
  fichiers présents sur l'émetteur sont diffusés. Un titre non disponible est
  sauté, avec un message.
- Renommer son appareil : il porte le nom du système.

## À ne pas faire

- Ne jamais exposer la bibliothèque : seul le fichier en cours de diffusion
  (et le suivant, préchargé) est accessible, par une adresse secrète et
  temporaire.
- Ne jamais jouer quoi que ce soit envoyé par un appareil non accepté.
- Ne pas bloquer l'interface pendant la découverte ou le transfert.

## Approches considérées

1. **Envoi du fichier (choisie).**
   - L'émetteur sert le fichier en HTTP, le récepteur le télécharge puis le lit
     avec son propre moteur.
   - La qualité est celle d'origine, le récepteur n'a pas besoin de la musique,
     et c'est la même brique que pour le Chromecast.
   - Coût : un court délai avant le son, le temps du téléchargement (environ
     1 s pour 10 Mo sur un Wi-Fi local).
2. **Flux audio décodé** (PCM envoyé en continu). Écarté : beaucoup plus de
   débit, sensible aux coupures du Wi-Fi, déplacement dans le morceau
   compliqué, et inutile pour le Chromecast.
3. **Le récepteur lit sa propre copie** (bibliothèques identiques). Écarté :
   ne marche que si les deux appareils ont les mêmes fichiers.

## Conception

### Identité et découverte

- **Identité :** chaque installation a un identifiant stable (UUID, créé une
  fois dans le dossier de configuration) et un nom. Sur Android, c'est le nom
  de l'appareil (`Settings.Global.DEVICE_NAME`, sinon `Build.MODEL`) ; sur
  ordinateur, le nom de la machine.
- **Annonce mDNS :**
  - service `_listeningunicorns._tcp.local.`, avec la crate `mdns-sd` (sans
    runtime asynchrone) ;
  - TXT : `id`, `name`, `proto=1` ;
  - un appareil dont le `proto` diffère est listé grisé (« mise à jour
    nécessaire »).
- **Moment de l'annonce :** tant que l'app tourne. Sur Android, il faut un
  `WifiManager.MulticastLock` (permission `CHANGE_WIFI_MULTICAST_STATE`),
  pris pendant la recherche et pendant que l'app est visible ou en lecture.
- **Ne pas se lister soi-même** (même `id`).

### Transport

Un serveur HTTP/1.1 par appareil (crate `tiny_http`), sur un port libre choisi
par le système et annoncé dans mDNS. Il sert les deux rôles. Le corps des
requêtes et des réponses est en JSON.

**Côté récepteur :**
- `POST /pair` avec `{id, name}` :
  - la réponse attend la décision de l'utilisateur, 60 s au plus ;
  - en cas d'accord : `{token}` ;
  - en cas de refus, de délai dépassé, ou si l'app n'est pas au premier plan :
    `403` avec un motif lisible.
- `POST /cast` avec `{url, next_url?, title, artist, album, duration_ms, position_ms, playing, cover_url?}` :
  remplace ce qui est joué. Le récepteur télécharge, puis joue à
  `position_ms`.
- `POST /control` avec `{action: play|pause|seek|stop|volume, value?}`.
- `GET /status` renvoie
  `{state: loading|playing|paused|ended|stopped|error, position_ms, volume, track_url, error?}`.
- **Authentification :** toutes ces routes, sauf `/pair`, exigent
  `Authorization: Bearer <token>`.

**Côté émetteur :**
- `GET /media/<jeton>` et `GET /cover/<jeton>`, avec la prise en charge des
  requêtes `Range` (indispensable pour le Chromecast à l'étape 2).
- Les jetons sont aléatoires (128 bits) et valables pour la seule diffusion en
  cours ; au plus le morceau courant et le suivant sont servis.

### Accords

- **Côté récepteur :** `cast-trusted.json` associe à chaque `id` d'émetteur
  son nom et son jeton.
- **Côté émetteur :** `cast-paired.json` associe à chaque `id` de récepteur
  son jeton.
- **Révocation :** dans les réglages du récepteur, une liste « Appareils
  autorisés » permet de les retirer. C'est l'appel du concepteur, minimal mais
  nécessaire pour revenir sur un accord.
- **Demande d'accord :** le récepteur affiche une feuille « Accepter
  « Pixel 8 » ? » avec Refuser et Accepter.

### Lecture côté émetteur : une sortie audio commutable

- **Principe :** le `PlayerUseCase` ne change pas. L'`AudioPort` qu'il pilote
  devient commutable : il délègue à la sortie locale (rodio) ou à une sortie
  distante, `RemoteAudio`.
- **Ce que fait `RemoteAudio` :**
  - `play(path, start)` : rend le fichier disponible sous un jeton, retrouve
    ses informations (titre, pochette) dans la bibliothèque, puis envoie
    `/cast` ;
  - `pause`, `resume`, `seek`, `stop` et `set_volume` : envoient `/control` ;
  - `position`, `is_playing` et `is_finished` : lisent le dernier `/status`,
    demandé toutes les secondes par un fil dédié. La position est extrapolée
    entre deux réponses.
- **Ce qui marche sans rien changer :** la file d'attente, l'enchaînement en
  fin de morceau (`tick` voit `is_finished`), la notification, le widget et la
  session média.
- **Diffuser :** relever la position locale, mettre en pause la sortie locale,
  basculer, puis `play(path, position)` sur le distant.
- **Revenir :** `stop` sur le distant, basculer, puis `play(path, position)`
  en local, en pause si le distant l'était.
- **Récepteur injoignable :** après 3 réponses de `/status` manquées, on
  revient en local, en pause, avec le message « Connexion perdue avec
  <nom> ».
- **Récepteur pris par un autre émetteur** (`/status` renvoie un `track_url`
  qui n'est plus le nôtre) : le dernier arrivé gagne. L'émetteur évincé
  revient en local, en pause, avec le message « <nom> diffuse maintenant un
  autre appareil ». C'est l'appel du concepteur.
- **Émetteur disparu** (app fermée, Wi-Fi perdu) : le récepteur termine le
  morceau en cours puis s'arrête, et vide son cache. Il ne réclame rien à
  personne. C'est l'appel du concepteur.

### Lecture côté récepteur

- Le morceau reçu est téléchargé dans le cache de l'app, puis joué par son
  `PlayerUseCase` comme un titre « externe » : il n'est pas dans la
  bibliothèque, mais la barre de lecture, la notification et l'écran de
  verrouillage l'affichent.
- Le suivant (`next_url`) est préchargé.
- Le cache est vidé à la fin de la diffusion.
- La lecture locale en cours est mise en pause, et non perdue.
- Un bandeau « Diffusé depuis <nom> » propose un bouton Arrêter.

### Interface côté émetteur

- **Accès :** dans l'écran de lecture, un bouton « Diffuser » ouvre la feuille
  « Diffuser sur… », qui contient :
  - « Cet appareil » ;
  - la liste des appareils trouvés, actualisée en continu ;
  - les états « Recherche… » et « Aucun appareil trouvé — l'app doit être
    ouverte sur l'autre appareil, sur le même Wi-Fi ».
- **Choix d'un appareil :** « En attente d'acceptation sur <nom>… » s'il
  n'est pas encore accepté, puis la lecture bascule.
- **Pendant la diffusion :** l'écran de lecture et la mini-barre affichent
  « Sur <nom> ».

## Risques

- **Réseau :** le flux circule en clair sur le réseau local. Le jeton évite
  qu'un tiers ne pilote ou ne liste quoi que ce soit, mais quelqu'un qui écoute
  le Wi-Fi pourrait capter le fichier diffusé. C'est accepté pour un réseau
  domestique, et noté pour l'utilisateur.
- **Wi-Fi :** les réseaux invités ou d'entreprise bloquent souvent mDNS ou le
  trafic entre appareils. L'état « Aucun appareil trouvé » doit le dire.
- **Windows :** la première écoute réseau déclenche une alerte du pare-feu.
- **Android 14+ :** des restrictions sur le réseau local en arrière-plan
  peuvent apparaître. À vérifier sur le téléphone de l'utilisateur, un Fairphone
  5 sous Android 15.

## Laissé au concepteur

- Le découpage exact en modules, avec le cœur dans `application` et
  `infrastructure`, et l'interface dans `app` ;
- la forme de la feuille et des messages, dans le style existant ;
- les délais exacts, en dehors de ceux fixés ici.
