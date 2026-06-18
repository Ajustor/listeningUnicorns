use crate::entities::track::{Track, TrackId, TrackOverride};
use crate::errors::DomainError;

pub trait TrackRepository: Send + Sync {
    fn find_by_id(&self, id: &TrackId) -> Result<Option<Track>, DomainError>;
    fn find_all(&self) -> Result<Vec<Track>, DomainError>;
    fn search(&self, query: &str) -> Result<Vec<Track>, DomainError>;
    fn save(&mut self, track: Track) -> Result<(), DomainError>;
    fn save_many(&mut self, tracks: Vec<Track>) -> Result<(), DomainError>;
    fn delete(&mut self, id: &TrackId) -> Result<(), DomainError>;
    fn count(&self) -> Result<usize, DomainError>;
    /// Enregistre/maj la surcharge non destructive d'une piste.
    fn set_override(&mut self, id: &TrackId, ov: TrackOverride) -> Result<(), DomainError>;
    /// Masque durablement une piste à la lecture (sans supprimer le fichier ni la ligne `tracks`).
    /// L'exclusion survit à un re-scan/re-save de la piste de base.
    fn exclude(&mut self, id: &TrackId) -> Result<(), DomainError>;
}
