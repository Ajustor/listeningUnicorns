use domain::entities::track::{Track, TrackId, TrackOverride};
use domain::errors::DomainError;
use domain::repositories::track_repository::TrackRepository;
use std::collections::{HashMap, HashSet};

/// In-memory store. Fast for < 100 k tracks; swap for SqliteRepository for persistence.
pub struct InMemoryTrackRepository {
    tracks: HashMap<TrackId, Track>,
    overrides: HashMap<TrackId, TrackOverride>,
    excluded: HashSet<TrackId>,
}

impl InMemoryTrackRepository {
    pub fn new() -> Self {
        Self {
            tracks: HashMap::new(),
            overrides: HashMap::new(),
            excluded: HashSet::new(),
        }
    }
}

/// Applique une surcharge non destructive sur une piste (champs `Some` uniquement).
fn apply_override(mut t: Track, ov: Option<&TrackOverride>) -> Track {
    if let Some(o) = ov {
        if let Some(v) = &o.title {
            t.title = v.clone();
        }
        if let Some(v) = &o.artist {
            t.artist = v.clone();
        }
        if let Some(v) = &o.album {
            t.album = v.clone();
        }
        if o.track_number.is_some() {
            t.track_number = o.track_number;
        }
        if o.year.is_some() {
            t.year = o.year;
        }
        if let Some(v) = &o.genre {
            t.genre = Some(v.clone());
        }
    }
    t
}

impl Default for InMemoryTrackRepository {
    fn default() -> Self {
        Self::new()
    }
}

impl TrackRepository for InMemoryTrackRepository {
    fn find_by_id(&self, id: &TrackId) -> Result<Option<Track>, DomainError> {
        if self.excluded.contains(id) {
            return Ok(None);
        }
        Ok(self
            .tracks
            .get(id)
            .cloned()
            .map(|t| apply_override(t, self.overrides.get(id))))
    }

    fn find_all(&self) -> Result<Vec<Track>, DomainError> {
        let mut tracks: Vec<Track> = self
            .tracks
            .values()
            .filter(|t| !self.excluded.contains(&t.id))
            .cloned()
            .map(|t| {
                let id = t.id.clone();
                apply_override(t, self.overrides.get(&id))
            })
            .collect();
        tracks.sort_by(|a, b| {
            a.artist
                .cmp(&b.artist)
                .then(a.album.cmp(&b.album))
                .then(
                    a.track_number
                        .unwrap_or(u32::MAX)
                        .cmp(&b.track_number.unwrap_or(u32::MAX)),
                )
                .then(a.title.cmp(&b.title))
        });
        Ok(tracks)
    }

    fn search(&self, query: &str) -> Result<Vec<Track>, DomainError> {
        let q = query.to_lowercase();
        let mut tracks: Vec<Track> = self
            .tracks
            .values()
            .filter(|t| !self.excluded.contains(&t.id))
            .cloned()
            .map(|t| {
                let id = t.id.clone();
                apply_override(t, self.overrides.get(&id))
            })
            .filter(|t| {
                t.title.to_lowercase().contains(&q)
                    || t.artist.to_lowercase().contains(&q)
                    || t.album.to_lowercase().contains(&q)
            })
            .collect();
        tracks.sort_by(|a, b| a.title.cmp(&b.title));
        Ok(tracks)
    }

    fn save(&mut self, track: Track) -> Result<(), DomainError> {
        self.tracks.insert(track.id.clone(), track);
        Ok(())
    }

    fn save_many(&mut self, tracks: Vec<Track>) -> Result<(), DomainError> {
        for t in tracks {
            self.tracks.insert(t.id.clone(), t);
        }
        Ok(())
    }

    fn delete(&mut self, id: &TrackId) -> Result<(), DomainError> {
        self.tracks.remove(id);
        Ok(())
    }

    fn count(&self) -> Result<usize, DomainError> {
        Ok(self.tracks.len())
    }

    fn set_override(&mut self, id: &TrackId, ov: TrackOverride) -> Result<(), DomainError> {
        self.overrides.insert(id.clone(), ov);
        Ok(())
    }

    fn exclude(&mut self, id: &TrackId) -> Result<(), DomainError> {
        self.excluded.insert(id.clone());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn override_overrides_at_read_and_survives_resave() {
        let mut repo = InMemoryTrackRepository::new();
        let mut t = Track::new("Base", "BaseArtist", "BaseAlbum", PathBuf::from("/m/x.mp3"));
        t.id = domain::entities::track::TrackId::from_path(&t.path);
        repo.save(t.clone()).unwrap();
        repo.set_override(
            &t.id,
            domain::entities::track::TrackOverride {
                title: Some("Edited".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(repo.find_by_id(&t.id).unwrap().unwrap().title, "Edited");
        repo.save(t.clone()).unwrap(); // re-scan/re-save de la base
        assert_eq!(
            repo.find_by_id(&t.id).unwrap().unwrap().title,
            "Edited",
            "l'override survit"
        );
    }

    #[test]
    fn exclude_hides_track_and_survives_resave() {
        let mut repo = InMemoryTrackRepository::new();
        let mut t = Track::new("Song", "Artist", "Album", PathBuf::from("/m/del.mp3"));
        t.id = domain::entities::track::TrackId::from_path(&t.path);
        repo.save(t.clone()).unwrap();
        assert!(repo.find_by_id(&t.id).unwrap().is_some());

        repo.exclude(&t.id).unwrap();
        assert!(repo.find_by_id(&t.id).unwrap().is_none(), "masquée par id");
        assert!(
            !repo.find_all().unwrap().iter().any(|x| x.id == t.id),
            "absente de find_all"
        );

        repo.save(t.clone()).unwrap(); // re-scan/re-save de la base
        assert!(
            repo.find_by_id(&t.id).unwrap().is_none(),
            "l'exclusion survit au re-save"
        );
        assert!(
            !repo.find_all().unwrap().iter().any(|x| x.id == t.id),
            "toujours absente après re-save"
        );
    }
}
