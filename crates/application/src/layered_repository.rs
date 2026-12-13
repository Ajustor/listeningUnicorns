//! Dépôt en couches : la bibliothèque locale, puis les titres distants en mémoire.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use domain::entities::track::{Track, TrackId};
use domain::errors::DomainError;
use domain::repositories::track_repository::TrackRepository;

pub type RemoteTracks = Arc<RwLock<HashMap<TrackId, Track>>>;

/// `find_by_id` cherche en local puis chez les serveurs ; le reste ne voit que le local.
pub struct LayeredRepository {
    local: Arc<RwLock<dyn TrackRepository>>,
    remote: RemoteTracks,
}

impl LayeredRepository {
    pub fn new(local: Arc<RwLock<dyn TrackRepository>>, remote: RemoteTracks) -> Self {
        Self { local, remote }
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, dyn TrackRepository + 'static> {
        self.local.read().unwrap_or_else(|e| e.into_inner())
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, dyn TrackRepository + 'static> {
        self.local.write().unwrap_or_else(|e| e.into_inner())
    }
}

impl TrackRepository for LayeredRepository {
    fn find_by_id(&self, id: &TrackId) -> Result<Option<Track>, DomainError> {
        if let Some(t) = self.read().find_by_id(id)? {
            return Ok(Some(t));
        }
        let remote = self.remote.read().unwrap_or_else(|e| e.into_inner());
        Ok(remote.get(id).cloned())
    }
    fn find_all(&self) -> Result<Vec<Track>, DomainError> {
        self.read().find_all()
    }
    fn search(&self, query: &str) -> Result<Vec<Track>, DomainError> {
        self.read().search(query)
    }
    fn save(&mut self, track: Track) -> Result<(), DomainError> {
        self.write().save(track)
    }
    fn save_many(&mut self, tracks: Vec<Track>) -> Result<(), DomainError> {
        self.write().save_many(tracks)
    }
    fn delete(&mut self, id: &TrackId) -> Result<(), DomainError> {
        self.write().delete(id)
    }
    fn clear(&mut self) -> Result<(), DomainError> {
        self.write().clear()
    }
    fn count(&self) -> Result<usize, DomainError> {
        self.read().count()
    }
}
