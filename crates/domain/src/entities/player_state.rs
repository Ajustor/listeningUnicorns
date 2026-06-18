use std::time::Duration;
use super::track::TrackId;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PlaybackStatus {
    Stopped,
    Playing,
    Paused,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RepeatMode {
    None,
    All,
    One,
}

#[derive(Debug, Clone)]
pub struct PlayerState {
    pub status: PlaybackStatus,
    pub current_track_id: Option<TrackId>,
    pub position: Duration,
    pub duration: Duration,
    pub volume: f32,
    pub shuffle: bool,
    pub repeat: RepeatMode,
}

impl Default for PlayerState {
    fn default() -> Self {
        Self {
            status: PlaybackStatus::Stopped,
            current_track_id: None,
            position: Duration::ZERO,
            duration: Duration::ZERO,
            volume: 0.8,
            shuffle: false,
            repeat: RepeatMode::None,
        }
    }
}
