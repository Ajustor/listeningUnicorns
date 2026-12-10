# Artiste d'un album et lecteur Android (session média)

Date : 2026-12-10. Deux fonctionnalités indépendantes, livrées dans cet ordre :
lecteur Android d'abord, artiste d'album ensuite.

## 1. Lecteur Android : session média

### Pourquoi
Les touches multimédia (casque, Bluetooth, voiture) ne marchent que quand l'app
est à l'écran : Rune ne les reçoit que comme des touches de l'activité. Il n'y a
pas de lecteur dans le volet de notifications ni sur l'écran de verrouillage.

### Objectifs
- Une `MediaSession` (API du framework `android.media.session`, sans AndroidX)
  tenue par `PlaybackService` (service `mediaPlayback` livré en 0.2.2).
- Notification `MediaStyle` liée à la session : pochette, titre, artiste,
  lecture/pause, précédent, suivant ; barre de progression (Android 13+) via
  l'état de lecture (position, durée, vitesse).
- Écran de verrouillage et volet : le lecteur système qui découle de la session.
- Boutons du casque, du Bluetooth et de la voiture, écran éteint, app en arrière-plan.
- Après un balayage de l'app : tant que le processus vit, les boutons média et le
  lecteur du volet continuent de marcher. En lecture, le service au premier plan
  garde le processus ; en pause, la notification reste (effaçable) avec sa session.

### Non-objectifs
- Widget d'écran d'accueil (chantier séparé, plus tard si demandé).
- Contrôles média système sur ordinateur (MPRIS, Windows, macOS) : plus tard,
  non testé par l'utilisateur pour l'instant.
- Android Auto (navigation dans la bibliothèque depuis la voiture).
- Relancer la lecture par un bouton média une fois le processus tué par le système
  (demande un `MediaBrowserService` et une file sauvegardée : plus tard).

### Conception
- Les commandes de la session (play, pause, suivant, précédent, seek) arrivent
  en Kotlin sur le fil principal et passent à Rust par JNI. Elles agissent sur
  le lecteur depuis le fil `session` (crates/app/src/session.rs), qui tourne même
  quand l'interface dort ; l'interface se met à jour à son prochain réveil.
- Rust publie les métadonnées et l'état (titre, artiste, album, durée, position,
  lecture ou pause, pochette en octets) quand ils changent, depuis le fil
  `session` ; Kotlin met à jour la session et la notification.
- La pochette passe en octets bruts (celle des tags) et Kotlin la décode réduite
  (≈ 512 px) avec `BitmapFactory` : aucune nouvelle dépendance Rust.
- Le focus audio existant (appels, notifications, écouteurs débranchés) ne change pas.
- La notification existante « en cours de lecture » devient la notification
  `MediaStyle` (une seule notification).

### Contraintes
- Pas de dépendance AndroidX (le build n'a pas Gradle) ; framework uniquement.
- `startForeground` dans les 5 s sur chaque chemin de démarrage du service ;
  aucun `startForegroundService` depuis l'arrière-plan sans exception rattrapée.
- Rien de bloquant sur le fil principal Android.

### À vérifier sur la version publiée
Casque filaire et Bluetooth, écran éteint ; lecteur du volet et de l'écran de
verrouillage ; contrôles après balayage de l'app, en lecture et en pause.

## 2. Artiste d'un album

### Pourquoi
Un dossier sans tags donne un album de « Unknown Artist » ; une compilation (titres
d'artistes différents) est éclatée en plusieurs albums, puisqu'un album est
aujourd'hui la paire (nom d'album, artiste).

### Approches
- **A, retenue.** L'association est mémorisée dans l'app et appliquée à chaque
  chargement de la bibliothèque. Aucun fichier modifié, annulable, marche sur
  Android (droit de lecture seul sur la musique). Les autres lecteurs ne voient
  pas le changement.
- B, écartée. Écrire le tag « artiste de l'album » dans les fichiers : visible
  partout, mais demande sur Android une autorisation système par modification et
  risque d'abîmer les fichiers de l'utilisateur.

### Comportement
- Page d'un album : bouton « Artiste de l'album ». Il ouvre un choix parmi les
  artistes existants, avec un champ pour en taper un nouveau, et « Rétablir »
  quand une association existe.
- Une association s'applique à tous les titres de l'album : ils forment un seul
  album, rangé sous cet artiste dans l'onglet Artistes.
- Chaque titre garde son propre artiste affiché, sauf « Unknown Artist », qui est
  remplacé par l'artiste de l'album.
- Identité d'un album pour l'association : son nom et son dossier (dossier parent
  des fichiers), pour que deux « Best Of » de dossiers différents ne fusionnent pas.
  Si un album s'étend sur plusieurs dossiers (sous-dossiers CD1/CD2), l'association
  est faite sur chacun des dossiers concernés.
- Les titres téléchargés hors ligne suivent la même règle.

### Stockage
Un fichier de réglages JSON à côté des autres (dossier de configuration de
l'app), écrit de façon atomique. Un fichier illisible équivaut à « aucune
association ».

### À vérifier sur la version publiée
Un dossier sans tags rangé sous un artiste choisi ; une compilation regroupée ;
« Rétablir » ; persistance après redémarrage, sur Android et ordinateur.

## Laissé au constructeur
Noms des types et fichiers, forme exacte du sélecteur d'artiste dans l'interface
Rune existante, taille exacte de la pochette transmise, découpage des tâches.
