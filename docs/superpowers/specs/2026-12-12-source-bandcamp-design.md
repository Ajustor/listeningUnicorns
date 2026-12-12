# Source Bandcamp — conception

Premier des trois chantiers « nouvelles sources ». L'ordre voulu est : 1) Bandcamp, 2) Jamendo + Internet Archive, 3) Jellyfin / Plex.

## Intention

L'utilisateur relie son compte Bandcamp à listeningUnicorns. Il parcourt sa collection (ses achats) comme il parcourt déjà un serveur Subsonic, puis choisit quoi télécharger. Les fichiers achetés, sans DRM, arrivent dans sa bibliothèque hors ligne, dans le format qu'il a choisi.

L'utilisateur a choisi **(b) une source à parcourir**, pas une synchro automatique de toute la collection. Sur un téléphone, une grosse collection en FLAC prendrait trop de place.

## Objectifs

- Ajouter une source de type **Bandcamp** dans Réglages › Sources, à côté des serveurs Subsonic.
- Parcourir la collection par artiste, puis par album, puis par titre, avec les pochettes.
- Rechercher dans la collection : un filtre local sur les artistes, les albums et les titres.
- Télécharger un album, un titre acheté seul ou tous les achats d'un artiste. Ces téléchargements passent par la file existante : progression, annulation, index des téléchargements, puis rescan de la bibliothèque.
- Choisir le format de téléchargement par source : FLAC (défaut), MP3 320, MP3 V0, AAC, Ogg Vorbis, ALAC, WAV ou AIFF.

## Non-objectifs

- Écouter en ligne avant le téléchargement : l'app ne le fait pas non plus pour Subsonic.
- Synchroniser automatiquement les nouveaux achats.
- Acheter dans l'app, gérer la liste d'envies ou la page fan.
- Récupérer les achats physiques (vinyles, CD) et les précommandes pas encore sorties : ils sont ignorés.

## Anti-objectifs

- Faire sortir le cookie de session de l'app : jamais dans les logs, les toasts, les URLs affichées ni le `Debug`. Les paramètres `sig=` et `token=` des URLs de téléchargement sont traités de la même façon.
- Casser les sources Subsonic existantes ou leurs fichiers téléchargés.
- Laisser un téléchargement interrompu ou un ZIP corrompu à moitié décompressé dans la bibliothèque.

## Contraintes : comment Bandcamp fonctionne (API non documentée)

Ce comportement a été relevé dans bandcampsync (meeb/bandcampsync). Il n'est pas garanti et peut changer sans préavis.

- **Authentification :** seul le cookie `identity` est nécessaire. Il est envoyé en en-tête `Cookie`.
- **fan_id :**
  1. `GET https://bandcamp.com/` ;
  2. lire `<div id="HomepageApp" data-blob="…">` ;
  3. décoder les entités HTML, puis le JSON ;
  4. le fan_id est à `pageContext.identity.fanId` (un entier > 0) ;
  5. sinon (page qui n'est pas le défi anti-robots), `GET https://bandcamp.com/api/fan/2/collection_summary` avec le cookie, et lire `fan_id` dans le JSON. Si les deux échouent, l'utilisateur n'est pas connecté.
  - En cours de route, un 401/403, une redirection vers `/login` ou une erreur JSON qui parle de connexion (collection, page de re-téléchargement) signale une session expirée : fan_id et collection sont oubliés.
- **Collection :**
  - `POST https://bandcamp.com/api/fancollection/1/collection_items` avec le corps JSON `{"fan_id", "count": 100, "older_than_token"}`.
  - Le premier jeton vaut `"<unix_now>:0:a::"`.
  - On passe à la page suivante avec le `token` du dernier élément. On s'arrête quand la page est vide ou que le jeton ne change plus.
  - La réponse contient `items` et `redownload_urls`, cette dernière indexée par `"<sale_item_type><sale_item_id>"`.
  - Champs utiles d'un élément : `band_name`, `item_title`, `item_id`, `item_type`/`tralbum_type` (album ou titre), `item_art_id`, `sale_item_type`, `sale_item_id`, `token`.
  - `sale_item_type` vaut en pratique `p` (paiement) : un titre acheté seul se reconnaît à `item_type == "track"` ou `tralbum_type == "t"`, jamais au préfixe de la clé.
  - À ignorer : `item_type == "package"` (achat physique), `is_preorder`, `hidden`.
- **Pochettes :** `https://f4.bcbits.com/img/a<item_art_id>_<taille>.jpg`. La taille est un code Bandcamp, par exemple 2 pour 350 px et 10 pour 1200 px. Le constructeur choisit le code le plus proche de la taille demandée.
- **Liste des titres d'un album :**
  - d'abord `tracklists` dans la réponse de la collection, si elle est présente ;
  - sinon la page de l'album : JSON `data-tralbum`, champ `trackinfo` (titre, numéro, durée).
  - Le choix entre les deux revient au constructeur, qui vérifiera sur un vrai compte.
- **Téléchargement :**
  1. `GET` sur l'URL de `redownload_urls` ;
  2. lire `<div id="pagedata" data-blob>`, puis `digital_items[]`, en prenant l'entrée dont `item_id` correspond ;
  3. prendre `downloads[<format>].url`, où le format est une clé Bandcamp : `flac`, `mp3-320`, `mp3-v0`, `aac-hi`, `vorbis`, `alac`, `wav`, `aiff-lossless` ;
  4. appeler la même URL avec `/download/` remplacé par `/statdownload/`. Si le corps ne vaut pas `…result: 'ok'…`, extraire la valeur `"download_url"` du corps et l'utiliser ;
  5. récupérer le fichier : un **ZIP pour un album**, un **fichier audio seul pour un titre**. La nature du fichier se détecte au contenu (signature ZIP `PK\x03\x04`), pas au nom.
- **Réponses en erreur :** une réponse `text/html` au lieu du fichier, une page contenant `email-reauth-error` ou un fichier vide sont des erreurs.
- **Protection anti-robots :** bandcampsync imite un navigateur au niveau TLS (curl_cffi), parce que Bandcamp sert parfois une page « Client Challenge » (cookie `_fs_ch_…`). Notre client ureq ne peut pas imiter TLS.
  - Il envoie un User-Agent de navigateur courant.
  - Il reconnaît la page de défi (« Client Challenge » / `_fs-ch-` dans le corps) et la signale clairement au lieu d'échouer sans explication.
  - C'est le **principal risque** du chantier : il sera mesuré dès la première tâche, sur le vrai compte.

## Approches envisagées

- **A. Bandcamp comme nouveau type de source (choisie).** Il entre dans le moule existant : `SourceKind`, `MusicSourcePort`, l'écran de navigation distante et la file de téléchargements. Jamendo, Internet Archive, Jellyfin et Plex réutiliseront le même moule. Coût : le port doit apprendre à télécharger un album entier, parce que Bandcamp ne donne pas un titre seul d'un album acheté.
- **B. Un écran Bandcamp à part :** une grille de pochettes avec son propre circuit de téléchargement. Écartée : c'est un deuxième circuit et un nouvel écran à maintenir, pour un résultat équivalent.

## Conception

### Domaine

- `SourceKind` gagne `Bandcamp`. Les sources Subsonic déjà enregistrées se relisent sans changement.
- `Source` gagne `format: Option<String>` (`serde(default)`) ; pour Bandcamp, `None` veut dire `flac`. Pour Bandcamp, `base_url` vaut `https://bandcamp.com` et `user` le nom du fan s'il est connu (affichage seulement).
- Le **secret** de la source est la valeur du cookie `identity`. Il est rangé là où sont déjà les mots de passe Subsonic (`SourceStore::secret`).

### Port et cas d'usage

- `MusicSourcePort` gagne deux capacités, avec une implémentation par défaut qui ne change rien pour Subsonic :
  - `fn whole_albums(&self) -> bool` : vaut `false` par défaut et `true` pour Bandcamp. Il indique qu'un titre d'album ne se télécharge pas seul.
  - `fn download_album(&self, album: &RemoteRef, dir: &Path, progress) -> Result<Vec<(RemoteRef, PathBuf)>, SourceError>`. Par défaut, il renvoie « non pris en charge ». Pour Bandcamp, il télécharge le ZIP dans un fichier temporaire du dossier cible. Il décompresse ensuite en refusant les chemins avec `/`, `\` ou `..`, puis renvoie chaque fichier audio avec le `RemoteRef` du titre correspondant. Le rapprochement se fait par le numéro de piste du nom de fichier Bandcamp « Artiste - Album - NN Titre.ext ». La pochette `cover.jpg` du ZIP est gardée dans le dossier.
- Le `DownloadUseCase` gagne une tâche « album entier ». Elle apparaît comme un seul élément dans la file, avec sa progression en octets du ZIP, et peut s'annuler. Une fois terminée, elle inscrit chaque fichier dans l'index des téléchargements.
- Si la décompression échoue ou si la tâche est annulée, le dossier de l'album est remis dans son état d'avant et le ZIP temporaire est supprimé.
- Dans l'interface, pour une source `whole_albums()` :
  - « Télécharger l'album » utilise `download_album` ;
  - « Télécharger l'artiste » enchaîne les albums de l'artiste, plus ses titres achetés seuls ;
  - sur un titre d'album, le bouton de téléchargement est remplacé par « Télécharger l'album ».
- Un titre acheté seul passe par `download`, comme pour Subsonic.

### Client Bandcamp (infrastructure)

- Nouveau `crates/infrastructure/src/remote/bandcamp.rs`, avec ureq, comme `subsonic.rs`. Son `Debug` est écrit à la main et n'affiche jamais le cookie.
- La collection est chargée **une fois par session de navigation**, toutes pages confondues, puis gardée en mémoire. Elle sert à `artists`, `artist_albums`, `search` et `album_tracks`, qui ne font aucun appel réseau supplémentaire quand les titres sont dans `tracklists`.
- Les artistes sont regroupés par `band_name`. Un `RemoteRef.item` est construit ainsi :
  - pour un artiste : `band:<band_name>` ;
  - pour un album ou un titre acheté seul : `<sale_item_type><sale_item_id>` ;
  - pour un titre d'album : `<sale_item_type><sale_item_id>#<numéro>`.
- `ping` vérifie le fan_id. C'est ce qu'appelle le bouton « Tester » du formulaire.

### Messages d'erreur (en français, sans URL ni cookie)

- Cookie absent ou invalide, fan_id absent : « Session Bandcamp expirée : reconnecte-toi ».
- Page de défi anti-robots : « Bandcamp a bloqué la connexion, réessaie plus tard ».
- Format indisponible pour cet achat : « <titre> : format <format> indisponible sur Bandcamp ».
- Le lien de téléchargement a expiré (`email-reauth-error`) : « Lien Bandcamp expiré : recharge la collection ».

### Connexion

- **Partout :** le formulaire de source Bandcamp a un champ masqué « Cookie identity ». Une aide d'une ligne explique comment le copier depuis le navigateur (outils de développement › Stockage › Cookies › bandcamp.com › identity). L'app accepte la valeur seule ou une ligne `identity=…`.
- **Android :** un bouton « Se connecter à Bandcamp » ouvre une activité avec une `android.webkit.WebView` (pas d'AndroidX) sur `https://bandcamp.com/login`.
  - Une fois l'utilisateur connecté, `CookieManager` fournit `identity`, qui remplit le champ, puis la vue se ferme.
  - Si la page de défi bloque aussi la WebView, le champ manuel reste disponible.
- Le format se choisit dans le formulaire, par une rangée de pastilles.

### Ce qui reste au constructeur

- Le choix entre `tracklists` et la page de l'album pour les titres.
- Le code de taille des pochettes.
- La règle exacte pour rapprocher un fichier du ZIP de son titre (repli : l'ordre alphabétique des fichiers).
- La découpe des tâches.

## Vérification

- Les tests utilisent un faux serveur Bandcamp local : page d'accueil avec data-blob, collection en deux pages, page de téléchargement, statdownload, ZIP et titre seul. Il est sous la feature de test existante ou une nouvelle, comme `cast-fake`.
- Cas à couvrir :
  - collection vide ;
  - collection paginée ;
  - éléments physiques ou en précommande ignorés ;
  - format absent ;
  - ZIP avec un chemin `../` refusé ;
  - annulation au milieu du téléchargement (le dossier reste propre) ;
  - cookie expiré ;
  - page de défi ;
  - le cookie n'apparaît dans aucun `Debug` ni message d'erreur.
- Contrôle manuel : sur la release publiée, avec le vrai compte de l'utilisateur.
