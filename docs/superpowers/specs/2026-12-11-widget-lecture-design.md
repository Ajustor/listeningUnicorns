# Widget de lecture (Android) — conception courte

## Intention

Suivre et piloter la lecture depuis l'écran d'accueil, sans ouvrir l'app.

## Approches

- **A. Compact 4×1 (choisie par l'utilisateur).** Pochette, titre, artiste, et
  boutons précédent / lecture-pause / suivant. Il est mis à jour à chaque
  changement de morceau ou d'état, sans aucun coût en batterie.
- **B. Grand 4×2**, avec une barre de progression. Écarté : la barre devrait
  être rafraîchie toutes les quelques secondes, ce qui consomme de la batterie
  et la ferait avancer par à-coups.
- **C. Redimensionnable.** Écarté pour l'instant, c'est le plus long à faire.

## Comportement (validé par l'utilisateur)

- **Pendant la lecture ou en pause :** la pochette, le titre, l'artiste et les
  trois boutons. Le bouton du milieu affiche pause ou lecture.
- **App fermée ou rien en lecture :** l'icône de l'app et « Rien en lecture ».
  Un appui n'importe où ouvre l'app.
- **Fermeture de l'app :** le widget repasse à « Rien en lecture » avant que le
  processus se termine.

```
┌──────────────────────────────────────────────┐
│ [pochette]  Bienvenudo a Tropico   ⏮  ⏯  ⏭  │
│             Kalypso Media                    │
└──────────────────────────────────────────────┘
```

## Conception (choix de Claude)

- **Classe `PlayerWidget`** (un `AppWidgetProvider`) :
  - `update(context, state)` construit l'affichage du widget et l'applique à
    tous les widgets posés ;
  - `onUpdate` affiche l'état connu du processus, sinon « Rien en lecture ».
- **Mises à jour :** `PlaybackService` appelle le widget à chaque nouvel état et
  à l'arrêt ; `closeApp` le fait aussi.
- **Boutons :** un appui envoie un message au widget lui-même, pas au service.
  - Si la lecture est connue, il transmet la commande, comme la notification.
  - Sinon (processus relancé, donc état périmé), il repasse à « Rien en
    lecture ».
  - Ce choix évite les restrictions de démarrage de service en arrière-plan.
- **Apparence :** palette de la suite.
  - fond `#241a3d` aux coins arrondis, texte `#ece7ff`, artiste `#b9b0d8` ;
  - icônes média du système ;
  - pochette réduite à 192 px au plus.
- **Hors périmètre :** relancer la lecture app fermée, barre de progression,
  redimensionnement.
