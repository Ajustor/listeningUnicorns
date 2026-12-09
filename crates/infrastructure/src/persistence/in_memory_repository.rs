use domain::entities::track::{Track, TrackId};
use domain::errors::DomainError;
use domain::repositories::track_repository::TrackRepository;
use std::collections::HashMap;

/// In-memory store. Fast for < 100 k tracks; swap for SqliteRepository for persistence.
pub struct InMemoryTrackRepository {
    tracks: HashMap<TrackId, Track>,
}

impl InMemoryTrackRepository {
    pub fn new() -> Self {
        Self {
            tracks: HashMap::new(),
        }
    }
}

impl Default for InMemoryTrackRepository {
    fn default() -> Self {
        Self::new()
    }
}

impl TrackRepository for InMemoryTrackRepository {
    fn find_by_id(&self, id: &TrackId) -> Result<Option<Track>, DomainError> {
        Ok(self.tracks.get(id).cloned())
    }

    fn find_all(&self) -> Result<Vec<Track>, DomainError> {
        let mut tracks: Vec<Track> = self.tracks.values().cloned().collect();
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
            .filter(|t| {
                t.title.to_lowercase().contains(&q)
                    || t.artist.to_lowercase().contains(&q)
                    || t.album.to_lowercase().contains(&q)
            })
            .cloned()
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

    fn clear(&mut self) -> Result<(), DomainError> {
        self.tracks.clear();
        Ok(())
    }

    fn delete(&mut self, id: &TrackId) -> Result<(), DomainError> {
        self.tracks.remove(id);
        Ok(())
    }

    fn count(&self) -> Result<usize, DomainError> {
        Ok(self.tracks.len())
    }
}
