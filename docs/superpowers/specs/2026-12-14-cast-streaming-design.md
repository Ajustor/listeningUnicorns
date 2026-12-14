# Cast des titres en streaming — conception (v0.10.0)

## Intention

Troisième et dernière étape du chantier streaming (v0.8.0 Subsonic, v0.9.0
Bandcamp). Aujourd'hui un titre en streaming ne se diffuse pas : `App::cast_to`
refuse toute file qui en contient un, et `refused_while_casting` refuse d'en
ajouter pendant un cast (« Cast des titres en streaming : bientôt »).
L'utilisateur veut envoyer ses titres Subsonic et Bandcamp vers la licorne
(récepteur listeningUnicorns) et les Chromecast exactement comme ses fichiers.

## Approches

1. **Le téléphone relaie (choisie par l'utilisateur).** Le titre se télécharge
   dans le cache de streaming comme pour une écoute locale ; le serveur de cast
   du téléphone le sert à l'appareil en annonçant sa taille complète et en
   attendant les octets pas encore arrivés.
2. **L'appareil lit l'adresse de la source.** Écartée : l'URL Subsonic porte
   l'identifiant de connexion (jeton dérivé du mot de passe), qui partirait chez
   Google ; l'URL signée Bandcamp expire en 10 min (une longue pause casse la
   lecture) ; la licorne devrait apprendre Subsonic et Bandcamp. Et le téléphone
   doit de toute façon rester allumé, comme pour les fichiers.

## Objectifs

- Plus aucun refus « bientôt » : une file de titres en streaming ou mélangée se
  diffuse ; ajouter un titre en streaming pendant un cast marche.
- L'appareil reçoit titre, artiste, album et pochette du titre en streaming
  (pochette distante déjà récupérée côté session, `remote_covers`).
- Enchaînement : le suivant en streaming est préchargé (prefetch existant) et
  annoncé à l'appareil comme un fichier.
- Un titre indisponible (« <titre> : écoute indisponible ») ou un refus de la
  source est sauté pendant le cast comme en écoute locale, même message.
- Coupure réseau pendant le cast : même comportement et mêmes messages qu'en
  écoute locale (bibliothèque hors connexion, etc.).
- « Cet appareil » (retour du cast) reprend un titre en streaming sur le
  téléphone, à la position atteinte, lecture ou pause conservée (aujourd'hui
  `cast_back` ne reprend rien pour un titre distant).
- Un saut dans le titre pendant le cast est plafonné à ce qui est reçu, comme
  sur le téléphone (`seek_target` / `received_share`).

## Non-objectifs

- Le cast continue sans le téléphone : non, l'app fermée arrête le cast, comme
  pour les fichiers.
- Lecture progressive sur la licorne : elle télécharge le titre entier avant de
  le jouer (comportement actuel, inchangé) ; elle attend donc la fin du
  téléchargement du titre.
- Aucune nouvelle source, aucun changement de format (Bandcamp reste MP3 128).

## Anti-objectifs

- Aucune URL de source, aucun jeton, cookie ni identifiant ne sort du téléphone
  vers l'appareil, ni n'apparaît dans un log, un toast ou une erreur. L'appareil
  ne voit que l'URL `/media/<token>` du serveur de cast.
- Jamais un titre tronqué joué comme s'il était complet : si le téléchargement
  échoue en route, la réponse HTTP est interrompue (connexion fermée avant la
  fin annoncée), pas terminée proprement.
- Un appareil qui attend des octets ne bloque pas le serveur indéfiniment.

## Conception

### Côté lecteur

Rien de neuf dans `PlayerUseCase` : un titre distant devenu prêt est joué par
`audio.play(<chemin du cache>, …)`. Quand la sortie est le cast,
`RemoteAudio::play` reçoit donc le chemin du fichier en cache (`<clé>.<ext>`)
et le publie comme un fichier.

### Serveur de cast : fichiers en croissance

- `MediaShare` / `serve_file` savent servir un fichier encore en
  téléchargement : le serveur obtient pour ce chemin un lecteur bloquant
  (`StreamCache::open_reader` → `GrowingReader`) au lieu d'un `File`.
- Taille connue (`byte_len`) : `Content-Length` complet, `Accept-Ranges`,
  `Range`/206 comme pour un fichier ; une plage au-delà du reçu attend les
  octets.
- Taille inconnue (source sans longueur) : réponse sans longueur (fin à la
  fermeture), sans prise en charge de `Range` tant que le titre n'est pas
  complet (une `Range` reçoit alors 200 entier).
- Attente bornée : si aucun octet n'arrive pendant 30 s (même ordre que
  `LOADING_LIMIT`), la connexion est fermée.
- Échec, indisponibilité ou annulation du téléchargement en cours de réponse :
  connexion fermée sans terminer la réponse.
- Le serveur dépend d'un port, pas de `StreamCache` directement (couche infra
  cast ↔ infra remote) : par exemple un `Fn(&Path) -> Option<Box<dyn Read +
  Seek + Send>>` plus la taille, fourni à la construction. Choix du builder.
- Le type MIME vient de l'extension du fichier en cache (`content_type_of`) ;
  `<clé>.part` n'est jamais publié (le résolveur ne rend `Ready` qu'une fois
  l'extension connue).
- Le fichier courant et le suivant publiés restent protégés de l'éviction du
  cache (500 Mo) tant qu'ils sont partagés — à vérifier : l'éviction épargne
  déjà courant et suivant du résolveur.

### Informations et pochette

- `LibraryInfo::info(path)` retrouve aujourd'hui le titre par
  `TrackId::from_path` : un chemin de cache doit renvoyer au `Track` distant
  (correspondance chemin de cache → titre, via `cache_key` / `remote_tracks`).
- La pochette publiée d'un titre en streaming est celle de `remote_covers`
  (téléchargée côté session) ; absente, pas de pochette, la diffusion continue.

### App

- Retirer les deux refus « bientôt » (`cast_to`, `refused_while_casting`) et le
  filtre `remote.is_none()` du démarrage du cast (`cast/mod.rs` ~551) : un titre
  en streaming courant est publié s'il est prêt ; en chargement, le lecteur le
  jouera sur la sortie cast à son `tick`.
- `cast_back` : un titre distant est résolu (`resolve`) et repris localement ;
  pas prêt, il est rechargé comme après une restauration (status chargement).
- `received_share` passe par la sortie cast pour le titre publié, afin que le
  plafond de saut s'applique aussi pendant le cast.

### Tests attendus (exemples)

- Serveur : un fichier qui grossit est servi en entier avec la bonne
  `Content-Length` ; une `Range` au-delà du reçu attend puis répond ; un
  téléchargement qui échoue en route ferme la connexion avant la fin annoncée ;
  30 s sans octet ferment la connexion (horloge/attente injectable).
- App : cast d'une file en streaming accepté (plus de toast « bientôt ») ; ajout
  d'un titre distant pendant le cast accepté ; retour « Cet appareil » sur un
  titre distant reprend à la position.
- `LibraryInfo` : un chemin de cache rend le titre distant.

## Décisions de conception (appels du concepteur, après relecture)

- **Suivant en streaming** : seul un chemin `Ready` est publié. Le lecteur
  n'annonce jamais d'avance un suivant en streaming (`announce_next` le
  précharge seulement : le résoudre annulerait le téléchargement du courant),
  donc rien n'est annoncé à l'appareil ; à la fin du titre courant, le lecteur passe au suivant comme
  aujourd'hui (chargement puis `play` sur la sortie cast, une LOAD normale,
  sans enchaînement sans blanc pour ce titre-là). Un suivant indisponible est
  sauté par le lecteur avec son message, comme en écoute locale.
- **Délai de 30 s** : une source qui ne livre aucun octet pendant 30 s fait
  échouer le titre sur l'appareil ; il est alors traité comme aujourd'hui pour
  un titre que l'appareil n'a pas pu lire. Pas de remplissage ni de maintien de
  connexion artificiel.
- **Interruption de la réponse** : vérifier tôt (premier pas du plan) ce que
  `tiny_http` fait quand le lecteur de corps renvoie une erreur. S'il ne ferme
  pas la connexion avant la longueur annoncée, le serveur prend la main sur le
  socket pour cette réponse (ou n'annonce pas de longueur) : la garantie
  « jamais tronqué » prime sur la forme du code.
- **Chemin stable** : `Ready` n'est rendu qu'une fois l'extension connue
  (`<clé>.<ext>`) ; le chemin publié ne change donc plus. `<clé>.part` n'est
  jamais publié.
- **Retour « Cet appareil » sur un titre pas prêt** : la position atteinte et
  l'état lecture/pause sont gardés ; la position est appliquée une fois le
  titre prêt, plafonnée à ce qui est reçu (`seek_target`).
- **Éviction** : tout fichier partagé par le serveur de cast (courant, suivant
  annoncé) est protégé de l'éviction tant qu'il est partagé, même s'il n'est
  plus le courant/suivant du résolveur.
- **Fils du serveur** : une requête en attente d'octets occupe un fil au plus
  30 s ; la limite `MAX_IN_FLIGHT` (32) suffit.

## Laissé au builder

Forme exacte du port lecteur du serveur, emplacement de la correspondance
chemin de cache → titre, gestion fine des threads du serveur (limite
`MAX_IN_FLIGHT`).

## Contraintes du projet

- Jamais de secret ni d'URL signée dans les logs, toasts, erreurs.
- Ne jamais passer rustfmt sur `crates/app/src/state.rs`, `update.rs`,
  `ui/update.rs`, `player_usecase.rs` (ni `lib.rs` / `cargo fmt`).
- Tests sans toucher au vrai `~/.config` / `~/.cache`.
- Version 0.10.0, publiée par la release ; l'utilisateur teste sur la release.
