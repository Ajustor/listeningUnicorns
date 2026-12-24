# Source YouTube Music, en écoute seule

Date : 2026-12-24 · Branche : `feat/youtube-music` · Statut : validé

## Intention

Chercher et écouter YouTube Music depuis l'app, comme Jamendo ou Internet Archive.
Révise l'exclusion de `2026-12-09-sources-hors-ligne-design.md`, à la demande de
l'utilisateur et en connaissance du risque : l'accès n'est pas officiel et les
conditions de YouTube ne l'autorisent pas.

## Périmètre

- Sans compte : recherche, nouveautés, albums, artistes, ajout d'albums à la
  bibliothèque, écoute (AAC ~128 kbit/s).
- Pas de téléchargement hors ligne : aucun bouton, et les actions refusent.
- Hors périmètre : compte Google, Premium, Opus, playlists et radios de YouTube,
  yt-dlp.

## Conception

`infrastructure/src/remote/ytmusic.rs` implémente `MusicSourcePort`. Code écrit pour ce
projet : `grapedjuice/ytm-rs`, dont le fonctionnement a servi de référence, est en
GPL-3.0 et rien n'en est copié.

| Besoin | Requête |
|---|---|
| Recherche, albums, artistes, nouveautés | API interne de music.youtube.com (`WEB_REMIX`) |
| Titres d'un album | File de l'app Android VR ; le site donne souvent les clips. Repli : la page d'album |
| Son | `/player` en visionOS, puis iOS Producer |

- **Adresses** : elles expirent. La référence d'un titre est l'identifiant de sa vidéo ;
  `open_stream` demande une adresse neuve à chaque ouverture et à chaque reprise.
- **Blocs de 1 Mio** : une requête unique sur un gros fichier est bridée (~30 Kio/s).
- **Coupure à 1 Mio** : YouTube refuse parfois la suite au client visionOS (HTTP 403). Le
  cache reprend là où il en était, et iOS Producer prend le relais.
- **Refus** : si tous les clients refusent un titre, il est sauté avec la raison donnée.
- **Pochettes** : seulement depuis les serveurs d'images de Google, en HTTPS.

## Limites connues

- Si YouTube bloque aussi iOS Producer, une partie des titres s'arrêtera après 1 Mio.
  La piste suivante serait le HLS.
- Les titres réservés aux comptes (âge, Premium) ne se lisent pas.
- Région et langue fixées à la France.
