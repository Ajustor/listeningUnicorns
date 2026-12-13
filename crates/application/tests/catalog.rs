use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use application::catalog::{merge, remote_track_id};
use application::layered_repository::LayeredRepository;
use domain::entities::source::{RemoteRef, RemoteTrack, SourceId};
use domain::entities::track::{Track, TrackId};
use domain::errors::DomainError;
use domain::repositories::track_repository::TrackRepository;

fn rref(source: &SourceId, item: &str) -> RemoteRef {
    RemoteRef {
        source: source.clone(),
        item: item.into(),
    }
}

fn remote(
    source: &SourceId,
    item: &str,
    title: &str,
    artist: &str,
    album: &str,
    n: u32,
) -> RemoteTrack {
    RemoteTrack {
        r#ref: rref(source, item),
        title: title.into(),
        artist: artist.into(),
        album: album.into(),
        album_id: None,
        track_number: Some(n),
        duration: None,
        size: None,
        suffix: "mp3".into(),
        cover: None,
    }
}

fn local(title: &str, artist: &str, album: &str, n: u32) -> Track {
    let mut t = Track::new(
        title,
        artist,
        album,
        PathBuf::from(format!("/m/{album}/{title}.mp3")),
    );
    t.track_number = Some(n);
    t
}

#[test]
fn remote_ids_are_stable_and_distinct() {
    let s = SourceId::new();
    let a = remote_track_id(&rref(&s, "t1"));
    assert_eq!(a, remote_track_id(&rref(&s, "t1")));
    assert_ne!(a, remote_track_id(&rref(&s, "t2")));
    let as_path = TrackId::from_path(std::path::Path::new(&format!("remote:{s}/t1")));
    assert_ne!(a, as_path);
}

#[test]
fn downloaded_remote_tracks_are_hidden() {
    let s = SourceId::new();
    let r = vec![
        remote(&s, "t1", "A", "X", "Y", 1),
        remote(&s, "t2", "B", "X", "Y", 2),
    ];
    let hidden = rref(&s, "t1");
    let out = merge(&[], &r, &|x| *x == hidden);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].title, "B");
}

#[test]
fn remote_tracks_join_the_local_album_and_hide_duplicates() {
    let s = SourceId::new();
    let l = vec![local("Sel", "Nova Lune", "Marées", 1)];
    let r = vec![
        remote(&s, "t1", "Sel", "NOVA LUNE", "marees", 1),
        remote(&s, "t2", "Phare", "NOVA LUNE", "marees", 2),
    ];
    let out = merge(&l, &r, &|_| false);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].title, "Phare");
    assert_eq!(out[0].album, "Marées");
    assert_eq!(out[0].artist, "Nova Lune");
    assert_eq!(out[0].remote, Some(rref(&s, "t2")));
    assert!(out[0].path.as_os_str().is_empty());
}

#[test]
fn remote_album_without_local_match_is_kept_whole() {
    let s = SourceId::new();
    let l = vec![local("Sel", "Nova Lune", "Marées", 1)];
    let r = vec![
        remote(&s, "t1", "A", "Autre", "Disque", 1),
        remote(&s, "t2", "B", "Autre", "Disque", 2),
    ];
    assert_eq!(merge(&l, &r, &|_| false).len(), 2);
}

#[derive(Default)]
struct Mem(HashMap<TrackId, Track>);

impl TrackRepository for Mem {
    fn find_by_id(&self, id: &TrackId) -> Result<Option<Track>, DomainError> {
        Ok(self.0.get(id).cloned())
    }
    fn find_all(&self) -> Result<Vec<Track>, DomainError> {
        Ok(self.0.values().cloned().collect())
    }
    fn search(&self, _: &str) -> Result<Vec<Track>, DomainError> {
        Ok(vec![])
    }
    fn save(&mut self, t: Track) -> Result<(), DomainError> {
        self.0.insert(t.id.clone(), t);
        Ok(())
    }
    fn save_many(&mut self, ts: Vec<Track>) -> Result<(), DomainError> {
        ts.into_iter().for_each(|t| {
            self.0.insert(t.id.clone(), t);
        });
        Ok(())
    }
    fn delete(&mut self, id: &TrackId) -> Result<(), DomainError> {
        self.0.remove(id);
        Ok(())
    }
    fn clear(&mut self) -> Result<(), DomainError> {
        self.0.clear();
        Ok(())
    }
    fn count(&self) -> Result<usize, DomainError> {
        Ok(self.0.len())
    }
}

#[test]
fn layered_repository_finds_remote_after_local() {
    let s = SourceId::new();
    let l = local("Sel", "Nova Lune", "Marées", 1);
    let mut mem = Mem::default();
    mem.save(l.clone()).unwrap();
    let rt = application::catalog::to_track(&remote(&s, "t1", "Phare", "N", "M", 2));
    let map = Arc::new(RwLock::new(HashMap::from([(rt.id.clone(), rt.clone())])));
    let repo = LayeredRepository::new(Arc::new(RwLock::new(mem)), map);
    assert_eq!(repo.find_by_id(&l.id).unwrap().unwrap().title, "Sel");
    assert_eq!(repo.find_by_id(&rt.id).unwrap().unwrap().title, "Phare");
    assert_eq!(repo.count().unwrap(), 1);
}

#[test]
fn same_number_or_same_title_alone_is_not_a_duplicate() {
    let s = SourceId::new();
    let l = vec![local("Sel", "Nova Lune", "Marées", 1)];
    let r = vec![
        remote(&s, "t1", "Autre", "Nova Lune", "Marées", 1),
        remote(&s, "t2", "Sel", "Nova Lune", "Marées", 2),
    ];
    let out = merge(&l, &r, &|_| false);
    let titles: Vec<_> = out.iter().map(|t| t.title.as_str()).collect();
    assert_eq!(titles, ["Autre", "Sel"]);
}
