# Music Player

Lecteur de musique local, épuré, pour desktop et mobile. Cœur en Rust (clean
architecture), interface en [Rune](https://github.com/anomalyco/rune) (UI native
rendue par GPU).

| Desktop | Mobile |
|---|---|
| ![Albums](docs/screenshots/desktop-albums.png) | ![Mobile](docs/screenshots/mobile.png) |

![Lecteur](docs/screenshots/desktop-playing.png)

## Fonctionnalités

- Bibliothèque : **Titres**, **Albums**, **Artistes**, recherche instantanée
  (insensible aux accents et à la casse).
- Pochettes extraites des tags (ou `cover.jpg` / `folder.jpg`), chargées en
  arrière-plan ; la couleur d'accent de l'interface suit la pochette en cours.
- Lecteur : lecture/pause, précédent/suivant, barre de progression déplaçable,
  volume, aléatoire, répétition (tout / un titre), file « À suivre ».
- Interface adaptative :
  - **écran large** : barre latérale et barre de lecture en bas ;
  - **téléphone** : onglets en bas, mini-lecteur flottant, lecteur plein écran
    (glisser vers le bas pour fermer), marges de sécurité (encoche, barre système).
- Animations : ressorts sur les boutons, transitions de pages et de pochettes,
  barres d'égaliseur sur le titre en cours, pochette qui « respire »
  lecture/pause, progression fluide.
- Raccourcis : `Espace` lecture/pause, `←`/`→` ±10 s, `N`/`P` suivant/précédent,
  `S` aléatoire, `R` répétition, `Échap` fermer / retour, touches média.

## Architecture

```
crates/
  domain/          entités (Track, Queue, PlayerState), erreurs, trait de dépôt
  application/     cas d'usage (lecteur, bibliothèque) + ports (audio, scanner)
  infrastructure/  rodio (audio), lofty + walkdir (scan, pochettes), dépôts
  app/             interface Rune (état, vues, thème, icônes)
```

L'interface n'appelle que les cas d'usage ; le scan et l'extraction des pochettes
tournent sur des threads et reviennent par des canaux, l'UI ne bloque jamais.

## Lancer

Prérequis : la chaîne Rust fixée par `rust-toolchain.toml` (installée
automatiquement par `rustup`) et, sous Linux, `libasound2-dev pkg-config`
(+ `libxkbcommon0 libwayland-client0` à l'exécution).

```sh
cargo run --release
```

Le dossier `~/Musique` (ou `~/Music`) est analysé au démarrage ; change-le dans
**Réglages**. Le choix est mémorisé.

### Captures sans écran

Les builds debug de Rune savent rendre une scène en PNG :

```sh
MUSIC_DEMO_DIR=/chemin/vers/musique cargo run -- --snap out.png --scene albums --size 390x844
# scènes : tracks, albums, album, artists, playing, queue, settings, empty
```

### Tests

```sh
cargo test --workspace
```

Les tests de l'interface pilotent la vraie mise en page sans fenêtre (taps,
navigation, mise en page téléphone / desktop).

## Mises à jour automatiques

Au démarrage, l'app interroge la dernière *release* GitHub du dépôt. Si elle est
plus récente :

- **desktop** : un bandeau propose « Mettre à jour » ; le binaire est téléchargé
  et remplace l'exécutable en place, puis « Redémarrer » ;
- **Android** : « Télécharger » ouvre l'APK, le système propose l'installation
  par-dessus (même clé de signature obligatoire).

**Réglages › À propos** affiche la version et permet de vérifier à la main.
`MUSIC_PLAYER_NO_UPDATE=1` désactive la vérification ;
`MUSIC_PLAYER_RELEASES_API=<url>` (à la compilation) change la source.

> Le dépôt est privé : l'API GitHub refuse les requêtes anonymes, il faut donc
> que les releases soient lisibles publiquement (dépôt public, ou releases
> publiées dans un dépôt public dédié via `MUSIC_PLAYER_RELEASES_API`).

### Publier une version

1. Monter `version` dans `crates/app/Cargo.toml` (ex. `0.3.0`).
2. `git tag v0.3.0 && git push origin v0.3.0`.

Le workflow **Release** construit Linux, Windows, macOS et l'APK Android puis
publie la release : les apps installées la proposent au lancement suivant.

Secrets requis pour l'APK (Settings › Secrets and variables › Actions) :

- `ANDROID_KEYSTORE_B64` : le keystore encodé en base64 (`base64 -w0 music-player-release.keystore`) ;
- `ANDROID_KEYSTORE_PASSWORD` : son mot de passe.

## Android

```sh
rustup target add aarch64-linux-android
ANDROID_KEYSTORE=… ANDROID_KEYSTORE_PASSWORD=… \
  scripts/android-build.sh --release --abi arm64-v8a --install   # ANDROID_HOME, NDK, kotlinc, keytool
```

Au premier lancement, l'app demande l'autorisation « Musique et audio »
(`MusicActivity`, `android/java/`). Si elle est refusée, la bibliothèque affiche
un bouton « Autoriser », qui ouvre les réglages Android de l'app quand le système
ne propose plus la fenêtre. Le dossier par défaut est `/storage/emulated/0/Music`.
Pour en changer : Réglages › Parcourir…, un explorateur intégré qui liste la
mémoire du téléphone et les cartes SD, et le nombre de titres de chaque dossier.

iOS est supporté par Rune mais pas encore empaqueté ici.
