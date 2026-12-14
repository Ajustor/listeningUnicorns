//! Fusion du catalogue : les titres des serveurs rejoignent la bibliothèque locale.

use std::collections::{HashMap, HashSet};

use domain::entities::source::{RemoteAlbum, RemoteRef, RemoteTrack};
use domain::entities::track::{Track, TrackId};
use domain::errors::SourceError;

use crate::ports::music_source_port::MusicSourcePort;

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

/// Un album local : un titre modèle et ses couples (numéro, titre normalisé).
type LocalAlbum<'a> = (&'a Track, HashSet<(Option<u32>, String)>);

fn album_key(artist: &str, album: &str) -> (String, String) {
    (normalize(album), normalize(artist))
}

/// Titres distants à ajouter à la bibliothèque (les titres locaux ne changent pas).
/// Sont écartés les titres déjà téléchargés et ceux que le local possède déjà
/// (même album, même numéro et même titre normalisé). Un titre qui rejoint un album local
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
            .or_insert_with(|| (t, HashSet::new()));
        entry.1.insert((t.track_number, normalize(&t.title)));
    }
    let mut out = Vec::new();
    for r in remote {
        if downloaded(&r.r#ref) {
            continue;
        }
        let mut track = to_track(r);
        if let Some((model, owned)) = albums.get(&album_key(&r.artist, &r.album)) {
            if owned.contains(&(r.track_number, normalize(&r.title))) {
                continue;
            }
            track.album = model.album.clone();
            track.artist = model.artist.clone();
        }
        out.push(track);
    }
    out
}

/// Titres des albums ajoutés, dans l'ordre. Un album disparu de la source (`NotFound`)
/// garde ses titres de `previous` ; toute autre erreur fait échouer la synchro.
pub fn saved_catalog(
    client: &dyn MusicSourcePort,
    saved: &[RemoteAlbum],
    previous: &[RemoteTrack],
    progress: &mut dyn FnMut(usize),
) -> Result<Vec<RemoteTrack>, SourceError> {
    let mut out: Vec<RemoteTrack> = Vec::new();
    for album in saved {
        match client.album_tracks(&album.r#ref) {
            Ok(tracks) if !tracks.is_empty() => {
                for mut t in tracks {
                    if t.album_id.is_none() {
                        t.album_id = Some(album.r#ref.item.clone());
                    }
                    out.push(t);
                }
            }
            // Un album vide équivaut à un album disparu (Jamendo répond `results: []`).
            Ok(_) | Err(SourceError::NotFound) => {
                out.extend(
                    previous
                        .iter()
                        .filter(|t| t.album_id.as_deref() == Some(album.r#ref.item.as_str()))
                        .cloned(),
                );
            }
            Err(e) => return Err(e),
        }
        progress(out.len());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::music_source_port::MusicSourcePort;
    use domain::entities::source::{RemoteArtist, SearchResults, SourceId};
    use std::collections::HashMap;
    use std::io::Write;

    struct Fake(HashMap<String, Result<Vec<RemoteTrack>, SourceError>>);

    impl MusicSourcePort for Fake {
        fn ping(&self) -> Result<(), SourceError> {
            Ok(())
        }
        fn artists(&self) -> Result<Vec<RemoteArtist>, SourceError> {
            Ok(vec![])
        }
        fn artist_albums(&self, _: &RemoteRef) -> Result<Vec<RemoteAlbum>, SourceError> {
            Ok(vec![])
        }
        fn album_tracks(&self, a: &RemoteRef) -> Result<Vec<RemoteTrack>, SourceError> {
            self.0
                .get(&a.item)
                .cloned()
                .unwrap_or(Err(SourceError::NotFound))
        }
        fn search(&self, _: &str) -> Result<SearchResults, SourceError> {
            Err(SourceError::NotFound)
        }
        fn cover(&self, _: &str, _: u32) -> Result<Vec<u8>, SourceError> {
            Ok(vec![])
        }
        fn download(
            &self,
            _: &RemoteRef,
            _: &mut dyn Write,
            _: &mut dyn FnMut(u64, Option<u64>) -> bool,
        ) -> Result<(), SourceError> {
            Ok(())
        }
    }

    fn rref(s: &SourceId, item: &str) -> RemoteRef {
        RemoteRef {
            source: s.clone(),
            item: item.into(),
        }
    }

    fn album(s: &SourceId, item: &str) -> RemoteAlbum {
        RemoteAlbum {
            r#ref: rref(s, item),
            title: item.into(),
            artist: "A".into(),
            year: None,
            cover: None,
            track_count: 1,
        }
    }

    fn track(s: &SourceId, item: &str, album_id: Option<&str>) -> RemoteTrack {
        RemoteTrack {
            r#ref: rref(s, item),
            title: item.into(),
            artist: "A".into(),
            album: "Al".into(),
            album_id: album_id.map(Into::into),
            track_number: None,
            duration: None,
            size: None,
            suffix: "mp3".into(),
            cover: None,
        }
    }

    #[test]
    fn saved_catalog_concatenates_albums() {
        let s = SourceId::new();
        let fake = Fake(HashMap::from([
            (
                "1".into(),
                Ok(vec![track(&s, "t1", Some("1")), track(&s, "t2", None)]),
            ),
            ("2".into(), Ok(vec![track(&s, "t3", Some("2"))])),
        ]));
        let mut seen = vec![];
        let out = saved_catalog(&fake, &[album(&s, "1"), album(&s, "2")], &[], &mut |n| {
            seen.push(n)
        })
        .unwrap();
        let ids: Vec<_> = out.iter().map(|t| t.r#ref.item.as_str()).collect();
        assert_eq!(ids, ["t1", "t2", "t3"]);
        assert_eq!(out[1].album_id.as_deref(), Some("1"));
        assert_eq!(seen.last(), Some(&3));
    }

    #[test]
    fn saved_catalog_keeps_missing_album() {
        let s = SourceId::new();
        let fake = Fake(HashMap::from([
            ("1".into(), Ok(vec![track(&s, "t1", Some("1"))])),
            ("2".into(), Err(SourceError::NotFound)),
        ]));
        let previous = vec![
            track(&s, "old1", Some("1")),
            track(&s, "old2", Some("2")),
            track(&s, "old3", Some("2")),
        ];
        let out = saved_catalog(
            &fake,
            &[album(&s, "1"), album(&s, "2")],
            &previous,
            &mut |_| {},
        )
        .unwrap();
        let ids: Vec<_> = out.iter().map(|t| t.r#ref.item.as_str()).collect();
        assert_eq!(ids, ["t1", "old2", "old3"]);
    }

    #[test]
    fn saved_catalog_keeps_album_answered_empty() {
        let s = SourceId::new();
        let fake = Fake(HashMap::from([("2".into(), Ok(vec![]))]));
        let previous = vec![track(&s, "old2", Some("2"))];
        let out = saved_catalog(&fake, &[album(&s, "2")], &previous, &mut |_| {}).unwrap();
        let ids: Vec<_> = out.iter().map(|t| t.r#ref.item.as_str()).collect();
        assert_eq!(ids, ["old2"]);
    }

    #[test]
    fn saved_catalog_fails_on_network_error() {
        let s = SourceId::new();
        let fake = Fake(HashMap::from([
            ("1".into(), Err(SourceError::Unreachable("coupé".into()))),
            ("2".into(), Ok(vec![track(&s, "t3", Some("2"))])),
        ]));
        let res = saved_catalog(&fake, &[album(&s, "1"), album(&s, "2")], &[], &mut |_| {});
        assert!(matches!(res, Err(SourceError::Unreachable(_))));
    }
}
