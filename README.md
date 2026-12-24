# listeningUnicorns

Lecteur de musique local, épuré, pour desktop et mobile : la première app hors
tech de la suite Unicorns (browsingUnicorns, writingUnicorns…), avec la même
palette et la même licorne. Cœur en Rust (clean architecture), interface en
[Rune](https://github.com/anomalyco/rune) (UI native rendue par GPU).

| Desktop | Mobile |
|---|---|
| ![Albums](docs/screenshots/desktop-albums.png) | ![Mobile](docs/screenshots/mobile.png) |

![Lecteur](docs/screenshots/desktop-playing.png)

## Fonctionnalités

- Bibliothèque : **Titres**, **Albums**, **Artistes**, recherche instantanée
  (insensible aux accents et à la casse).
- Pochettes extraites des tags (ou `cover.jpg` / `folder.jpg`), chargées en
  arrière-plan.
- Thème de la suite Unicorns : fond nuit violet, texte lavande, accent cyan,
  dégradé de l'icône (`crates/app/src/ui/theme.rs`). L'icône est dessinée par
  `scripts/draw-icon.py` (`assets/icon.png`, `assets/icon.ico`,
  `android/res/mipmap-*`).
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

## Sources et hors ligne

Ajoute un serveur personnel dans **Réglages › Sources**, parcours son catalogue
depuis **Albums › Serveurs**, puis télécharge les titres pour les écouter
hors ligne : ils rejoignent ta bibliothèque et se lisent sans réseau. La
lecture directe depuis le serveur (streaming) n'est pas prise en charge. Le
protocole Subsonic / OpenSubsonic est supporté, donc Navidrome, Gonic,
Airsonic, Ampache et les autres serveurs compatibles.

| Réglages › Sources | Serveur |
|---|---|
| ![Sources sur desktop](docs/screenshots/desktop-sources.png) | ![Parcours sur desktop](docs/screenshots/desktop-browse.png) |
| ![Sources sur mobile](docs/screenshots/mobile-sources.png) | ![Parcours sur mobile](docs/screenshots/mobile-browse.png) |

- **Mot de passe** : un fichier privé par serveur, jamais dans `sources.json`
  (droits 0600 sous Linux, macOS et Android).
- **`http://`** : un avertissement rappelle que le mot de passe circule en clair.
  Préfère `https://` dès que le serveur est accessible hors de chez toi.
- **Dossier hors ligne** : les téléchargements ne vont jamais dans ta
  bibliothèque. Sur desktop, `listening-unicorns/Hors ligne` dans le dossier de
  données de l'utilisateur (`~/.local/share/` sous Linux, `%APPDATA%` sous
  Windows, `~/Library/Application Support/` sous macOS). Sur Android, le dossier
  `Music` propre à l'app : `Android/data/com.ajustor.listeningunicorns/files/Music`.
  Les titres sont rangés en `Serveurs/<id de la source>/<Artiste>/<Album>/<nn> - <Titre>.<ext>`.
- **Android** : les téléchargements continuent en arrière-plan, avec une
  notification « Téléchargement n/total · titre » et un bouton « Annuler tout ».
  Android 13+ demande l'autorisation des notifications ; refusée, les
  téléchargements continuent sans notification.

### YouTube Music

**Réglages › Sources › Ajouter YouTube Music** : recherche, nouveautés, albums et
artistes, sans compte, en **écoute en ligne seulement** (AAC ~128 kbit/s). Le
téléchargement hors ligne n'est pas proposé.

> L'accès n'est pas officiel : YouTube n'a pas d'API publique pour cela, et ses
> conditions d'utilisation ne l'autorisent pas. Il peut cesser de marcher à tout
> moment, en entier ou pour certains titres. Pour voir ce qui a changé :
> `cargo run --release --example ytmusic_probe -p infrastructure -- "artiste titre"`.

Non pris en charge : Spotify, qui impose de contourner un DRM.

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
`LISTENING_UNICORNS_NO_UPDATE=1` désactive la vérification ;
`LISTENING_UNICORNS_RELEASES_API=<url>` (à la compilation) change la source.

> L'app interroge l'API GitHub sans authentification : les releases doivent être
> lisibles publiquement (le dépôt est public pour cette raison). Pour publier
> ailleurs, compiler avec `LISTENING_UNICORNS_RELEASES_API`.

### Publier une version

1. Monter `version` dans `crates/app/Cargo.toml` (ex. `0.3.0`).
2. `git tag v0.3.0 && git push origin v0.3.0`.

Le workflow **Release** construit Linux, Windows, macOS et l'APK Android puis
publie la release : les apps installées la proposent au lancement suivant.

Secrets requis pour l'APK (Settings › Secrets and variables › Actions) :

- `ANDROID_KEYSTORE_B64` : le keystore encodé en base64 (voir ci-dessous) ;
- `ANDROID_KEYSTORE_PASSWORD` : son mot de passe.

La clé de release vit hors du dépôt, dans `~/.android/listening-unicorns.keystore`
(alias `listening-unicorns`, mot de passe dans `~/.android/listening-unicorns.keystore.password`).
Sauvegarde-la : si elle est perdue, les APK déjà installés ne pourront plus être
mis à jour, et il faudra désinstaller puis réinstaller l'app.

```sh
base64 -w0 ~/.android/listening-unicorns.keystore | gh secret set ANDROID_KEYSTORE_B64
gh secret set ANDROID_KEYSTORE_PASSWORD < ~/.android/listening-unicorns.keystore.password
```

## Android

```sh
rustup target add aarch64-linux-android
# clé : ~/.android/listening-unicorns.keystore (+ .password) ou ANDROID_KEYSTORE / ANDROID_KEYSTORE_PASSWORD
scripts/android-build.sh --release --abi arm64-v8a --install   # ANDROID_HOME, NDK, kotlinc, keytool
```

Au premier lancement, l'app demande l'autorisation « Musique et audio »
(`MusicActivity`, `android/java/`). Si elle est refusée, la bibliothèque affiche
un bouton « Autoriser », qui ouvre les réglages Android de l'app quand le système
ne propose plus la fenêtre. Le dossier par défaut est `/storage/emulated/0/Music`.
Pour en changer : Réglages › Parcourir…, un explorateur intégré qui liste la
mémoire du téléphone et les cartes SD, et le nombre de titres de chaque dossier.

iOS est supporté par Rune mais pas encore empaqueté ici.
