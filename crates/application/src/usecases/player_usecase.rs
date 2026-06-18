use std::sync::{Arc, RwLock};
use std::time::Duration;
use domain::entities::player_state::{PlayerState, PlaybackStatus, RepeatMode};
use domain::entities::queue::Queue;
use domain::entities::track::TrackId;
use domain::errors::DomainError;
use domain::repositories::track_repository::TrackRepository;
use crate::ports::audio_port::AudioPort;

pub struct PlayerUseCase {
    audio: Arc<dyn AudioPort>,
    repository: Arc<RwLock<dyn TrackRepository>>,
    queue: Queue,
    state: PlayerState,
}

impl PlayerUseCase {
    pub fn new(
        audio: Arc<dyn AudioPort>,
        repository: Arc<RwLock<dyn TrackRepository>>,
    ) -> Self {
        let mut state = PlayerState::default();
        state.volume = 0.8;
        Self {
            audio,
            repository,
            queue: Queue::new(),
            state,
        }
    }

    pub fn play_track(&mut self, id: &TrackId) -> Result<(), DomainError> {
        let track = self
            .repository
            .read()
            .unwrap()
            .find_by_id(id)?
            .ok_or_else(|| DomainError::NotFound(id.to_string()))?;

        self.audio.play(&track.path, Duration::ZERO)?;
        self.state.current_track_id = Some(id.clone());
        self.state.status = PlaybackStatus::Playing;
        self.state.duration = track.duration.unwrap_or(Duration::ZERO);
        self.state.position = Duration::ZERO;
        Ok(())
    }

    pub fn toggle_play_pause(&mut self) -> Result<(), DomainError> {
        match self.state.status {
            PlaybackStatus::Playing => {
                self.audio.pause()?;
                self.state.status = PlaybackStatus::Paused;
            }
            PlaybackStatus::Paused => {
                self.audio.resume()?;
                self.state.status = PlaybackStatus::Playing;
            }
            PlaybackStatus::Stopped => {}
        }
        Ok(())
    }

    pub fn stop(&mut self) -> Result<(), DomainError> {
        self.audio.stop()?;
        self.state.status = PlaybackStatus::Stopped;
        self.state.current_track_id = None;
        self.state.position = Duration::ZERO;
        Ok(())
    }

    pub fn next(&mut self) -> Result<(), DomainError> {
        let maybe_id = if self.state.repeat == RepeatMode::All {
            self.queue.wrap_next()
        } else {
            self.queue.next()
        };
        if let Some(id) = maybe_id {
            self.play_track(&id)?;
        } else {
            self.stop()?;
        }
        Ok(())
    }

    pub fn previous(&mut self) -> Result<(), DomainError> {
        // Restart if more than 3 s played, else go to previous track
        if self.state.position > Duration::from_secs(3) {
            if let Some(id) = self.state.current_track_id.clone() {
                return self.play_track(&id);
            }
        }
        if let Some(id) = self.queue.prev() {
            self.play_track(&id)?;
        }
        Ok(())
    }

    pub fn set_volume(&mut self, volume: f32) -> Result<(), DomainError> {
        let volume = volume.clamp(0.0, 1.0);
        self.audio.set_volume(volume)?;
        self.state.volume = volume;
        Ok(())
    }

    pub fn seek(&mut self, position: Duration) -> Result<(), DomainError> {
        self.audio.seek(position)?;
        self.state.position = position;
        Ok(())
    }

    pub fn set_queue(&mut self, track_ids: Vec<TrackId>) {
        self.queue.replace(track_ids);
    }

    pub fn play_queue_at(&mut self, index: usize) -> Result<(), DomainError> {
        self.queue.set_current(index);
        if let Some(id) = self.queue.current().cloned() {
            self.play_track(&id)?;
        }
        Ok(())
    }

    pub fn get_state(&self) -> &PlayerState {
        &self.state
    }

    /// Sync position from audio engine and handle end-of-track.
    pub fn tick(&mut self) {
        if self.state.status == PlaybackStatus::Playing {
            self.state.position = self.audio.position();

            if self.audio.is_finished() {
                let _ = self.handle_finished();
            }
        }
    }

    fn handle_finished(&mut self) -> Result<(), DomainError> {
        match self.state.repeat {
            RepeatMode::One => {
                if let Some(id) = self.state.current_track_id.clone() {
                    self.play_track(&id)?;
                }
            }
            RepeatMode::All => {
                let id = self.queue.wrap_next();
                if let Some(id) = id {
                    self.play_track(&id)?;
                }
            }
            RepeatMode::None => {
                let id = self.queue.next();
                if let Some(id) = id {
                    self.play_track(&id)?;
                } else {
                    self.state.status = PlaybackStatus::Stopped;
                    self.state.current_track_id = None;
                }
            }
        }
        Ok(())
    }

    pub fn toggle_shuffle(&mut self) {
        self.state.shuffle = !self.state.shuffle;
    }

    pub fn cycle_repeat(&mut self) {
        self.state.repeat = match self.state.repeat {
            RepeatMode::None => RepeatMode::All,
            RepeatMode::All => RepeatMode::One,
            RepeatMode::One => RepeatMode::None,
        };
    }

    pub fn queue(&self) -> &Queue {
        &self.queue
    }
}
