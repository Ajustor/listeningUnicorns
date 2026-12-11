# Index de bibliothèque, fichiers cachés — conception

## Intention

La bibliothèque met longtemps à apparaître : à chaque lancement, l'app relit
les tags de tous les fichiers avant d'afficher quoi que ce soit. Le but :
qu'elle s'affiche tout de suite, et que les analyses ne lisent que ce qui
manque. Dans la même version, l'app ignore les fichiers cachés (nom commençant
par un point), en particulier les fichiers « ._ » qu'un Mac crée à côté de
chaque morceau. Ce ne sont pas de l'audio : ils doublaient les albums et
échouaient à la lecture avec « mpa: invalid main_data offset ».

## Objectifs

- Au lancement, la bibliothèque connue s'affiche depuis l'index, avant toute
  analyse.
- Une analyse (au lancement ou avec le bouton) parcourt les dossiers sans
  ouvrir les fichiers. Elle ne lit les tags que des fichiers nouveaux, ou dont
  la date de modification ou la taille a changé. Elle retire les disparus.
- Les fichiers et dossiers dont le nom commence par « . » sont ignorés partout.

## Hors périmètre

Pas de surveillance du disque en continu. Pas de bouton « tout relire » : un
tag modifié change la date du fichier, il est donc relu.

## À ne pas faire

Ne jamais perdre l'index d'un dossier illisible, par exemple le dossier de
musique avant que la permission Android soit accordée : sinon le lancement
suivant relirait tout.

## Approches

1. **Fichier JSON (choisie).** Un fichier `library-index.json` dans le dossier
   de configuration de l'app, chargé et réécrit en entier à chaque analyse.
   C'est simple, et serde est déjà là. Quelques milliers de titres font moins
   d'1 Mo.
2. **SQLite** (il existe un `sqlite_repository` inutilisé). Plus adapté à des
   dizaines de milliers de titres, mais demande un schéma, une migration et des
   écritures par ligne. C'est disproportionné ici.
3. **Cache dans chaque dossier.** Écrirait dans les dossiers de musique de
   l'utilisateur, ce qui est exclu.

Choix de Claude, validé par l'utilisateur avec la conception d'ensemble.

## Conception

- **domain :** `IndexedTrack { track, modified_ns: u64, size: u64 }`.
- **application :**
  - le port `LibraryIndexPort { load() -> Vec<IndexedTrack>; save(&[IndexedTrack]) }` ;
  - `LibraryScannerPort::scan_directory_indexed(root, known)`. Sa version par
    défaut fait un scan complet, avec une empreinte nulle qui n'est jamais
    réutilisée ;
  - dans `LibraryUseCase` :
    - `cached_tracks(index, primary, extra)` remplit le dépôt avec les entrées
      situées sous ces racines et les renvoie ;
    - `scan_and_index_roots_indexed(primary, extra, index)` fait l'analyse
      incrémentale. Il garde les entrées des racines non analysées ou en
      erreur, puis sauvegarde.
- **infrastructure :**
  - `JsonLibraryIndex::new(path)` : un fichier absent ou corrompu donne un
    index vide, et l'écriture est atomique (fichier temporaire puis
    renommage) ;
  - `LocalFileScanner` : parcours qui saute les noms en « . » (sauf la racine
    elle-même). Un fichier dont la date et la taille correspondent à l'index
    est repris tel quel, sinon ses tags sont lus.
- **app :**
  - `App` connaît le chemin `config/library-index.json` (les tests ont leur
    dossier temporaire, donc jamais le vrai) ;
  - à la première analyse d'une session, le fil d'analyse envoie d'abord
    `Msg::Cached` avec les titres de l'index, que l'écran affiche, puis
    analyse comme avant.
