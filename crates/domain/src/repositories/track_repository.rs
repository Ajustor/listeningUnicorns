use crate::entities::track::{Track, TrackId};
use crate::errors::DomainError;

pub trait TrackRepository: Send + Sync {
    fn find_by_id(&self, id: &TrackId) -> Result<Option<Track>, DomainError>;
    fn find_all(&self) -> Result<Vec<Track>, DomainError>;
    fn search(&self, query: &str) -> Result<Vec<Track>, DomainError>;
    fn save(&mut self, track: Track) -> Result<(), DomainError>;
    fn save_many(&mut self, tracks: Vec<Track>) -> Result<(), DomainError>;
    fn delete(&mut self, id: &TrackId) -> Result<(), DomainError>;
    fn clear(&mut self) -> Result<(), DomainError>;
    fn count(&self) -> Result<usize, DomainError>;
}
