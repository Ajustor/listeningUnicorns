use std::collections::BTreeMap;

use domain::entities::album::Album;
use domain::entities::track::Track;

/// Regroupe des pistes en albums (clé = nom d'album). Artiste = commun, sinon « Artistes variés ».
/// Pistes triées par n° puis titre ; albums triés par artiste puis titre.
pub fn group_albums(tracks: Vec<Track>) -> Vec<Album> {
    let mut by_title: BTreeMap<String, Vec<Track>> = BTreeMap::new();
    for t in tracks {
        by_title.entry(t.album.clone()).or_default().push(t);
    }
    let mut albums: Vec<Album> = by_title
        .into_iter()
        .map(|(title, mut tracks)| {
            tracks.sort_by(|a, b| {
                a.track_number
                    .unwrap_or(u32::MAX)
                    .cmp(&b.track_number.unwrap_or(u32::MAX))
                    .then_with(|| a.title.cmp(&b.title))
            });
            let artist = album_artist(&tracks);
            Album { title, artist, tracks }
        })
        .collect();
    albums.sort_by(|a, b| a.artist.cmp(&b.artist).then_with(|| a.title.cmp(&b.title)));
    albums
}

fn album_artist(tracks: &[Track]) -> String {
    let mut iter = tracks.iter().map(|t| t.artist.as_str());
    match iter.next() {
        None => "Artiste inconnu".to_string(),
        Some(first) => {
            if iter.all(|a| a == first) {
                first.to_string()
            } else {
                "Artistes variés".to_string()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn track(title: &str, artist: &str, album: &str, n: Option<u32>) -> Track {
        let mut t = Track::new(title, artist, album, PathBuf::from(format!("/m/{title}.mp3")));
        t.track_number = n;
        t
    }

    #[test]
    fn groups_by_album_and_orders_tracks() {
        let albums = group_albums(vec![
            track("B", "Alice", "Album X", Some(2)),
            track("A", "Alice", "Album X", Some(1)),
        ]);
        assert_eq!(albums.len(), 1);
        assert_eq!(albums[0].title, "Album X");
        assert_eq!(albums[0].artist, "Alice");
        let titles: Vec<_> = albums[0].tracks.iter().map(|t| t.title.clone()).collect();
        assert_eq!(titles, vec!["A", "B"], "triées par n° de piste");
    }

    #[test]
    fn various_artists_label() {
        let albums = group_albums(vec![
            track("S1", "Alice", "Comp", Some(1)),
            track("S2", "Bob", "Comp", Some(2)),
        ]);
        assert_eq!(albums.len(), 1);
        assert_eq!(albums[0].artist, "Artistes variés");
    }

    #[test]
    fn albums_sorted_by_artist_then_title() {
        let albums = group_albums(vec![
            track("x", "Zed", "Zeta", Some(1)),
            track("y", "Amy", "Beta", Some(1)),
        ]);
        assert_eq!(albums[0].title, "Beta");
        assert_eq!(albums[1].title, "Zeta");
    }
}
