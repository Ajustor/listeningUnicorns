//! Fusion du catalogue : les titres des serveurs rejoignent la bibliothèque locale.

use std::collections::{HashMap, HashSet};

use domain::entities::source::{RemoteRef, RemoteTrack};
use domain::entities::track::{Track, TrackId};

/// Minuscules, sans accents : la clé de comparaison des albums et des artistes.
pub fn normalize(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ä' | 'ã' | 'å' | 'À' | 'Á' | 'Â' | 'Ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' | 'É' | 'È' | 'Ê' | 'Ë' => 'e',
            'î' | 'ï' | 'í' | 'ì' | 'Î' | 'Ï' => 'i',
            'ô' | 'ö' | 'ó' | 'ò' | 'õ' | 'Ô' | 'Ö' => 'o',
            'ù' | 'û' | 'ü' | 'ú' | 'Ù' | 'Û' | 'Ü' => 'u',
            'ç' | 'Ç' => 'c',
            'ñ' | 'Ñ' => 'n',
            c => c,
        })
        .flat_map(char::to_lowercase)
        .collect()
}

/// Identifiant stable d'un titre distant, distinct de celui d'un chemin local.
pub fn remote_track_id(r: &RemoteRef) -> TrackId {
    let name = format!("remote:{}/{}", r.source.0, r.item);
    TrackId::from_name(&name)
}

/// Titre de bibliothèque correspondant à un titre distant.
pub fn to_track(t: &RemoteTrack) -> Track {
    Track {
        id: remote_track_id(&t.r#ref),
        title: t.title.clone(),
        artist: t.artist.clone(),
        album: t.album.clone(),
        duration: t.duration,
        path: Default::default(),
        track_number: t.track_number,
        year: None,
        genre: None,
        remote: Some(t.r#ref.clone()),
    }
}

/// Un album local : un titre modèle, ses numéros et ses titres normalisés.
type LocalAlbum<'a> = (&'a Track, HashSet<u32>, HashSet<String>);

fn album_key(artist: &str, album: &str) -> (String, String) {
    (normalize(album), normalize(artist))
}

/// Titres distants à ajouter à la bibliothèque (les titres locaux ne changent pas).
/// Sont écartés les titres déjà téléchargés et ceux que le local possède déjà
/// (même album, même numéro ou même titre). Un titre qui rejoint un album local
/// reprend exactement son titre d'album et son artiste.
pub fn merge(
    local: &[Track],
    remote: &[RemoteTrack],
    downloaded: &dyn Fn(&RemoteRef) -> bool,
) -> Vec<Track> {
    let mut albums: HashMap<(String, String), LocalAlbum> = HashMap::new();
    for t in local {
        let entry = albums
            .entry(album_key(&t.artist, &t.album))
            .or_insert_with(|| (t, HashSet::new(), HashSet::new()));
        if let Some(n) = t.track_number {
            entry.1.insert(n);
        }
        entry.2.insert(normalize(&t.title));
    }
    let mut out = Vec::new();
    for r in remote {
        if downloaded(&r.r#ref) {
            continue;
        }
        let mut track = to_track(r);
        if let Some((model, numbers, titles)) = albums.get(&album_key(&r.artist, &r.album)) {
            let same_number = r.track_number.is_some_and(|n| numbers.contains(&n));
            if same_number || titles.contains(&normalize(&r.title)) {
                continue;
            }
            track.album = model.album.clone();
            track.artist = model.artist.clone();
        }
        out.push(track);
    }
    out
}
