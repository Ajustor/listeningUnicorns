use super::track::Track;

/// Un album = un groupe de pistes partageant le même nom d'album.
#[derive(Debug, Clone)]
pub struct Album {
    pub title: String,
    pub artist: String,
    pub tracks: Vec<Track>,
}
