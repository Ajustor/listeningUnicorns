use domain::errors::DomainError;
use std::path::Path;
use std::time::Duration;

/// Interface that infrastructure must implement to provide audio playback.
/// Uses interior mutability so it can be shared via Arc.
pub trait AudioPort: Send + Sync {
    fn play(&self, path: &Path, start_position: Duration) -> Result<(), DomainError>;
    fn pause(&self) -> Result<(), DomainError>;
    fn resume(&self) -> Result<(), DomainError>;
    fn stop(&self) -> Result<(), DomainError>;
    fn seek(&self, position: Duration) -> Result<(), DomainError>;
    fn set_volume(&self, volume: f32) -> Result<(), DomainError>;
    fn position(&self) -> Duration;
    fn is_playing(&self) -> bool;
    fn is_paused(&self) -> bool;
    fn is_finished(&self) -> bool;

    /// Called regularly while playing: an output that stopped consuming
    /// audio (device gone to sleep, route changed) reopens itself and goes
    /// on where it was.
    fn heal(&self) {}

    /// Share (0 to 1) of the playing file already received while it still
    /// downloads, 0 when its size is unknown; `None` when it is all there.
    /// Seeking past it would wait for the network.
    fn received_share(&self) -> Option<f64> {
        None
    }

    /// The track that follows the one being played (`None`: nothing does),
    /// announced before each `play` so an output can chain it gaplessly.
    fn set_next(&self, _next: Option<&Path>) {}

    /// Like `set_next`, said right before a `play`: an output may keep it
    /// for that `play` instead of telling its device at once.
    fn set_next_before_play(&self, next: Option<&Path>) {
        self.set_next(next)
    }
}
