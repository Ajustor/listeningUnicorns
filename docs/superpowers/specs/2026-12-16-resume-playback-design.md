# Reprendre la lecture au retour dans l'app — conception

## Intention

Quand l'utilisateur rouvre l'app, il retrouve la file qu'il écoutait, sur le
bon titre et au bon moment, comme s'il ne l'avait jamais fermée.

## Objectifs

- Garder : la file dans son ordre joué et son ordre d'origine (aléatoire
  compris), le titre en cours, la position, les réglages aléatoire et
  répétition.
- Les titres explorés (joués depuis une page de source sans être dans la
  bibliothèque) sont gardés avec leurs informations et restent dans la file.
- À la réouverture : titre en cours chargé **en pause** à la position gardée ;
  lecture le relance. Rien ne démarre seul.
- Un titre introuvable au retour (fichier supprimé, album retiré) est retiré de
  la file sans bloquer le reste. Si le titre en cours a disparu, le suivant
  (sinon le précédent) devient le titre en cours, depuis son début.

## Non-objectifs

- Reprendre un cast : la reprise se fait toujours sur l'appareil.
- Un titre reçu par cast depuis un autre appareil (`external`) n'est pas gardé.
- Le volume n'est pas gardé (Android suit le volume système).

## Anti-objectifs

- Écraser une lecture que l'utilisateur a lancée avant la fin du chargement.
- Faire du réseau au lancement juste pour reprendre : un titre distant n'est
  résolu qu'au moment où l'utilisateur appuie sur lecture.
- Bloquer l'interface pour écrire le fichier.

## Contraintes

- Android peut tuer l'app sans prévenir (balayage depuis les récents) :
  l'enregistrement ne peut pas dépendre d'un « à la fermeture ». On enregistre
  au fil de l'eau.
- Les identifiants de titres sont stables d'un lancement à l'autre (fichiers
  locaux indexés, titres distants en UUID v5).
- Écriture atomique (`.part` puis renommage), comme les autres fichiers de
  configuration.

## Approches

1. **Enregistrer au fil de l'eau (choisie)** : à chaque changement de file, de
   titre, d'aléatoire / répétition, de pause, au passage en arrière-plan, et
   toutes les 5 s de position pendant la lecture. Coût : quelques petites
   écritures ; fiable même si Android tue l'app.
2. Enregistrer seulement à la fermeture (sortie de Rune / `onDestroy`) : rate
   le cas courant sur Android, où le processus est tué sans rappel. Écartée.
3. Enregistrer dans la base SQLite de la bibliothèque : mélange l'état du
   lecteur et l'index des fichiers, sans gain sur un petit JSON. Écartée.

## Conception

- **Fichier** : `playback.json` dans le dossier de configuration de l'app
  (à côté de `sources.json`). Sans dossier de configuration, rien n'est gardé.
- **Contenu** (`SavedPlayback`, serde, dans `domain`) : ordre joué, ordre
  d'origine, index courant, aléatoire, répétition, position en secondes, et les
  `RemoteTrack` des titres explorés présents dans la file.
- **Lecteur** (`PlayerUseCase`) : `snapshot()` donne l'état à garder ;
  `restore(saved, keep)` remet la file (en ne gardant que les titres que `keep`
  accepte), les réglages, et le titre en cours en pause à la position, **sans
  toucher à la sortie audio** (« reprise à froid »). Lecture depuis cet état
  charge le titre à la position (chemin de `resume_here`) ; une recherche
  (seek) à froid ne change que la position ; suivant / précédent marchent
  comme d'habitude.
- **App** : la restauration a lieu une fois, quand la bibliothèque locale est
  chargée et que les catalogues des sources sont lus, et seulement si le
  lecteur n'a encore rien en file. Les titres explorés gardés sont republiés
  (comme `publish_played`) avant de restaurer.
- **Enregistrement** : dans la boucle `poll` et dans le fil de lecture
  (`session`, qui tourne aussi quand l'interface dort en arrière-plan sur
  Android), l'app compare l'état du lecteur au
  dernier enregistré ; elle écrit (sur un fil à part) quand la file, l'index,
  l'aléatoire, la répétition ou l'état lecture/pause change, quand l'app passe
  en arrière-plan, ou quand la position a bougé d'au moins 5 s pendant la
  lecture. Rien n'est écrit avant la restauration (sinon une file vide
  écraserait la sauvegarde). Une file vidée efface la sauvegarde.

## Laissé au constructeur

- Le nom exact des champs et des fonctions internes à l'app.
- La forme de la comparaison « a changé » (clé, hachage, structure).
- Les messages d'erreur d'écriture : aucun toast (échec silencieux, réessayé au
  prochain changement).
