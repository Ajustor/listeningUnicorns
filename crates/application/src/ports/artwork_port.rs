use domain::entities::track::Track;

/// Données brutes d'une pochette (octets d'un JPEG/PNG, format détecté au décodage).
pub struct ArtworkData {
    pub bytes: Vec<u8>,
}

/// Fournit la pochette d'une piste (tags embarqués, fichier voisin, etc.).
pub trait ArtworkPort: Send + Sync {
    fn load(&self, track: &Track) -> Option<ArtworkData>;
}
