# Streaming Bandcamp (v0.9.0) — design court

Étape 2 du chantier streaming (spec mère : `2026-12-13-streaming-design.md`). Approuvé par l'utilisateur le 2026-12-13.

## Intention

Les achats Bandcamp entrent dans la bibliothèque comme le catalogue Subsonic : Albums, Artistes et recherche, avec le nuage. Ils se lisent en streaming et se mélangent à la file. Tout ce que la v0.8.0 a construit s'applique tel quel : cache progressif, reprise, préchargement, filtre « Tout / Sur l'appareil », pochettes, hors connexion et refus du cast.

## Objectifs

- **Catalogue :** la collection du fan (`collection_items`, déjà lue pour la page Sources) avec ses `tracklists`. Pour un album sans `tracklists`, la page de l'album (`data-tralbum` → `trackinfo`), à raison d'une page par seconde au plus. Synchronisation au lancement, toutes les 6 h et par « Actualiser », comme Subsonic.
- **Lecture :** l'adresse d'écoute (`trackinfo[].file["mp3-128"]`) est lue sur la page de l'album au moment de jouer, et gardée 10 minutes par album. Si l'adresse est refusée (403, 404 ou 410), l'app relit la page une fois.
- **Qualité :** aucun choix pour Bandcamp. Le formulaire affiche « Streaming : MP3 128 (Bandcamp) ». Le format de téléchargement ne change pas.
- **Doublons :** un achat déjà téléchargé n'apparaît qu'une fois, en local, grâce à la fusion existante.

## Hors périmètre

- Le cast des titres en streaming (étape 3).
- La vitesse de téléchargement Bandcamp.
- Une autre qualité que MP3 128.

## À éviter absolument

- Le cookie `identity` envoyé ailleurs qu'à l'origine exacte du site.
- Une adresse d'écoute (signée) dans une erreur, un toast, un log ou un `Debug`.
- Un titre sans écoute qui ferait passer la bibliothèque hors connexion.

## Contraintes

- Les erreurs ne contiennent jamais d'URL.
- Un titre sans adresse d'écoute (bonus réservé aux acheteurs, limite d'écoute) est refusé tout de suite, sans les 3 reprises réseau. Le toast est « <titre> : écoute indisponible », puis le titre suivant joue. La bibliothèque reste en ligne.
- Pendant la synchronisation, une page d'album illisible (404, pas de `data-tralbum`) fait sauter cet album seulement. Une erreur réseau, le blocage anti-robots ou une session expirée fait échouer toute la synchronisation, et l'ancien catalogue est gardé.

## Approches envisagées

1. **Retenue : le client Bandcamp implémente `catalog` et `open_stream`**, et l'app traite Bandcamp comme Subsonic partout où le streaming était limité à Subsonic. Tout le reste est réutilisé sans changement.
2. Télécharger l'album entier en arrière-plan puis le lire. Écartée : ce n'est pas du streaming, et le temps d'attente est celui d'un téléchargement complet (6 Mo/s mesurés).
3. Utiliser l'adresse de re-téléchargement (FLAC) pour lire. Écartée : elle donne une archive zip pour les albums, et chaque appel consomme le lien.

## Décisions laissées au constructeur (calls du contrôleur)

- **Contrat pour « pas d'écoute » :** `open_stream` renvoie `SourceError::NotFound` quand la source n'a pas d'écoute pour ce titre. `StreamCache` traite `NotFound` comme définitif (pas de reprise, message « écoute indisponible ») et toute autre erreur comme une coupure.
- **Délai entre deux pages d'album :** réglable dans les tests (0 s), 1 s en vrai.
