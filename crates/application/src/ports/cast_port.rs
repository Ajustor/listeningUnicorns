use domain::entities::cast::{CastControl, CastMedia, CastStatus, PairReply, PairRequest};

/// Côté récepteur du cast : appelé par le serveur HTTP pour chaque requête.
pub trait CastReceiverPort: Send + Sync {
    /// Demande d'appairage ; peut bloquer jusqu'à 60 s. `Err(motif)` donne un `403`.
    fn pair(&self, req: PairRequest) -> Result<PairReply, String>;
    /// Le jeton présenté est-il celui d'un émetteur de confiance ?
    fn authorized(&self, token: &str) -> bool;
    /// Un morceau à jouer ; `Err(motif)` donne un `403`.
    fn cast(&self, media: CastMedia) -> Result<(), String>;
    fn control(&self, c: CastControl);
    fn status(&self) -> CastStatus;
}

/// Début du message d'erreur d'un `cast` que l'appareil a refusé par sa
/// réponse (média illisible, introuvable…), par opposition à une erreur de
/// transport (délai dépassé, connexion perdue).
pub const DEVICE_REFUSAL: &str = "refusé par l'appareil";

/// Côté émetteur du cast : parle au récepteur apparié.
pub trait CastClientPort: Send + Sync {
    fn cast(&self, media: &CastMedia) -> Result<(), String>;
    fn control(&self, c: &CastControl) -> Result<(), String>;
    fn status(&self) -> Result<CastStatus, String>;
    /// Annonce le morceau suivant (`None` : plus de suivant). Ignoré par défaut.
    fn set_next(&self, _next: Option<&CastMedia>) -> Result<(), String> {
        Ok(())
    }
}
