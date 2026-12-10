use domain::entities::source::{RemoteAlbum, RemoteArtist, RemoteRef, RemoteTrack, SearchResults};
use domain::errors::SourceError;
use std::io::Write;

/// Accès à une source de musique distante (ex. un serveur Subsonic).
pub trait MusicSourcePort: Send + Sync {
    fn ping(&self) -> Result<(), SourceError>;
    fn artists(&self) -> Result<Vec<RemoteArtist>, SourceError>;
    fn artist_albums(&self, artist: &RemoteRef) -> Result<Vec<RemoteAlbum>, SourceError>;
    fn album_tracks(&self, album: &RemoteRef) -> Result<Vec<RemoteTrack>, SourceError>;
    fn search(&self, q: &str) -> Result<SearchResults, SourceError>;
    fn cover(&self, cover: &str, size: u32) -> Result<Vec<u8>, SourceError>;
    /// Télécharge une piste dans `out`. `progress` reçoit (octets reçus, total connu) ;
    /// s'il renvoie `false`, le téléchargement s'arrête avec `SourceError::Cancelled`.
    fn download(
        &self,
        track: &RemoteRef,
        out: &mut dyn Write,
        progress: &mut dyn FnMut(u64, Option<u64>) -> bool,
    ) -> Result<(), SourceError>;
}
