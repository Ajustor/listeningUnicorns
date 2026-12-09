//! Serializable views of the domain, shaped for the UI.

use application::usecases::player_usecase::PlayerUseCase;
use domain::entities::player_state::{PlaybackStatus, RepeatMode};
use domain::entities::track::Track;
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackDto {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// Seconds, 0 when unknown.
    pub duration: f64,
    pub track_number: Option<u32>,
    pub year: Option<u32>,
    pub genre: Option<String>,
}

impl From<Track> for TrackDto {
    fn from(t: Track) -> Self {
        Self {
            id: t.id.to_string(),
            title: t.title,
            artist: t.artist,
            album: t.album,
            duration: t.duration.map(|d| d.as_secs_f64()).unwrap_or(0.0),
            track_number: t.track_number,
            year: t.year,
            genre: t.genre,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Stopped,
    Playing,
    Paused,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Repeat {
    None,
    All,
    One,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerStateDto {
    pub status: Status,
    pub current_id: Option<String>,
    /// Seconds.
    pub position: f64,
    /// Seconds.
    pub duration: f64,
    pub volume: f32,
    pub shuffle: bool,
    pub repeat: Repeat,
    /// Track ids in play order.
    pub queue: Vec<String>,
    pub queue_index: Option<usize>,
}

impl PlayerStateDto {
    pub fn from_player(p: &PlayerUseCase) -> Self {
        let s = p.get_state();
        let q = p.queue();
        Self {
            status: match s.status {
                PlaybackStatus::Stopped => Status::Stopped,
                PlaybackStatus::Playing => Status::Playing,
                PlaybackStatus::Paused => Status::Paused,
            },
            current_id: s.current_track_id.as_ref().map(|id| id.to_string()),
            position: s.position.as_secs_f64(),
            duration: s.duration.as_secs_f64(),
            volume: s.volume,
            shuffle: s.shuffle,
            repeat: match s.repeat {
                RepeatMode::None => Repeat::None,
                RepeatMode::All => Repeat::All,
                RepeatMode::One => Repeat::One,
            },
            queue: q.tracks().iter().map(|id| id.to_string()).collect(),
            queue_index: q.current_index(),
        }
    }
}
