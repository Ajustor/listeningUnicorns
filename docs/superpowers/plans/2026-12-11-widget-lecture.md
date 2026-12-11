# Widget de lecture — plan d'implémentation

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Un widget 4×1 qui affiche la lecture en cours et la pilote.

**Architecture:**
- un `AppWidgetProvider` en Kotlin, sans AndroidX ;
- il est alimenté par `PlaybackService` ;
- ses boutons envoient leurs messages au widget lui-même.

**Tech Stack:** Kotlin, framework Android (`RemoteViews`), ressources compilées
par `aapt2` dans `scripts/android-build.sh`.

**Spec:** `docs/superpowers/specs/2026-12-11-widget-lecture-design.md`

## Global Constraints

- Ni Gradle ni AndroidX : uniquement des API du framework, minSdk 26.
- Couleurs : fond `#241a3d`, titre `#ece7ff`, artiste `#b9b0d8`.
- Commits sous l'identité git de l'utilisateur, sans aucune attribution IA.

## Review Focus

1. Le processus a été tué alors que le widget montre encore « lecture » : un
   appui sur un bouton le remet à « Rien en lecture », sans plantage.
2. Aucun widget n'est posé : les mises à jour ne coûtent rien et ne lèvent pas
   d'exception.
3. Pochette absente : l'icône de l'app s'affiche à la place.
4. Fermeture de l'app : le widget passe à « Rien en lecture » avant la fin du
   processus.

---

### Task 1: Widget

**Files:**
- Create: `android/java/com/ajustor/listeningunicorns/PlayerWidget.kt`
- Create: `android/res/layout/widget_player.xml`
- Create: `android/res/drawable/widget_background.xml`
- Create: `android/res/xml/widget_player_info.xml`
- Modify: `android/AndroidManifest.xml`, avec un `<receiver>` exporté pour
  `APPWIDGET_UPDATE` et sa `meta-data`
- Modify: `PlaybackService.kt` :
  - `render`/`post` et `stop` appellent `PlayerWidget.update` ;
  - `closeApp(context)` le fait aussi avant de terminer le processus ;
  - `widgetCommand(context, action)` transmet la commande, ou remet le widget
    au repos.
- Modify: `MusicActivity.kt`, pour l'appel `closeApp(this)`

**Interfaces:**
- `PlayerWidget.update(context: Context, title: String?, artist: String, playing: Boolean, cover: Bitmap?)`.
  Un `title` nul signifie « Rien en lecture ».
- Actions : `com.ajustor.listeningunicorns.WIDGET_PREVIOUS`, `WIDGET_TOGGLE`
  et `WIDGET_NEXT`, en `PendingIntent.getBroadcast` explicites vers
  `PlayerWidget`.
- `appwidget-provider` :
  - `minWidth="250dp"`, `minHeight="40dp"` ;
  - `targetCellWidth="4"`, `targetCellHeight="1"` ;
  - `updatePeriodMillis="0"`, `resizeMode="none"` ;
  - `widgetCategory="home_screen"`.

- [ ] Écrire les ressources et le code.
- [ ] Le build Android passe : `bash scripts/android-build.sh`, avec les
  variables de l'environnement local.
- [ ] Vérifier dans l'APK que `aapt2 dump resources` contient
  `layout/widget_player` et `xml/widget_player_info`.
- [ ] Commit `feat(android): widget de lecture sur l'écran d'accueil`.
- [ ] Essai manuel sur la version publiée, selon l'habitude de l'utilisateur :
  poser le widget, lire, mettre en pause, passer au suivant, fermer l'app.
