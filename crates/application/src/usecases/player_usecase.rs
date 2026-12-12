use crate::ports::audio_port::AudioPort;
use domain::entities::player_state::{PlaybackStatus, PlayerState, RepeatMode};
use domain::entities::queue::Queue;
use domain::entities::track::{Track, TrackId};
use domain::errors::DomainError;
use domain::repositories::track_repository::TrackRepository;
use std::sync::{Arc, RwLock};
use std::time::Duration;

pub struct PlayerUseCase {
    audio: Arc<dyn AudioPort>,
    repository: Arc<RwLock<dyn TrackRepository>>,
    queue: Queue,
    state: PlayerState,
    /// Track cast from another device: played, but not part of the library.
    external: Option<Track>,
    /// What was current before the cast tracks: track, position, duration
    /// and status, given back when the cast ends.
    before_external: Option<(TrackId, Duration, Duration, PlaybackStatus)>,
}

impl PlayerUseCase {
    pub fn new(audio: Arc<dyn AudioPort>, repository: Arc<RwLock<dyn TrackRepository>>) -> Self {
        let state = PlayerState::default();
        Self {
            audio,
            repository,
            queue: Queue::new(),
            state,
            external: None,
            before_external: None,
        }
    }

    pub fn play_track(&mut self, id: &TrackId) -> Result<(), DomainError> {
        let track = self
            .repository
            .read()
            .unwrap()
            .find_by_id(id)?
            .ok_or_else(|| DomainError::NotFound(id.to_string()))?;

        self.announce_next(Some(id), true);
        self.audio.play(&track.path, Duration::ZERO)?;
        self.external = None;
        self.before_external = None;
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
            PlaybackStatus::Stopped => {
                if let Some(track) = self.external.clone() {
                    self.play_external(track, Duration::ZERO, true)?;
                } else if let Some(id) = self.state.current_track_id.clone() {
                    self.play_track(&id)?;
                }
            }
        }
        Ok(())
    }

    pub fn stop(&mut self) -> Result<(), DomainError> {
        self.audio.stop()?;
        self.external = None;
        self.before_external = None;
        self.state.status = PlaybackStatus::Stopped;
        self.state.current_track_id = None;
        self.state.position = Duration::ZERO;
        Ok(())
    }

    pub fn skip_to_next(&mut self) -> Result<(), DomainError> {
        let maybe_id = if self.state.repeat == RepeatMode::All {
            self.queue.wrap_next()
        } else {
            self.queue.advance()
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
        } else if let Some(id) = self.state.current_track_id.clone() {
            // First track of the queue: restart it.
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
        self.announce_next(self.state.current_track_id.clone().as_ref(), false);
    }

    /// Tell the output which track follows `playing` (the one about to play
    /// or playing), so it can chain it. Nothing follows a track that is not
    /// the queue's current one. `before_play`: a `play` of `playing` comes
    /// right after, the output may keep the news for it.
    fn announce_next(&self, playing: Option<&TrackId>, before_play: bool) {
        let next = match (playing, self.queue.current()) {
            (Some(p), Some(c)) if p == c => self.queue.peek_next(self.state.repeat),
            _ => None,
        };
        let path = next.and_then(|id| {
            let repo = self.repository.read().unwrap();
            repo.find_by_id(id).ok().flatten().map(|t| t.path)
        });
        if before_play {
            self.audio.set_next_before_play(path.as_deref());
        } else {
            self.audio.set_next(path.as_deref());
        }
    }

    /// The output changed the volume itself: the state follows, nothing is
    /// sent back.
    pub fn follow_volume(&mut self, v: f32) {
        self.state.volume = v.clamp(0.0, 1.0);
    }

    /// Replace the queue and start playing the track at `index`.
    pub fn play_queue(&mut self, track_ids: Vec<TrackId>, index: usize) -> Result<(), DomainError> {
        self.queue.replace(track_ids);
        self.play_queue_at(index)
    }

    pub fn play_queue_at(&mut self, index: usize) -> Result<(), DomainError> {
        if self.queue.is_shuffled() {
            self.queue.unshuffle();
        }
        self.queue.set_current(index);
        if self.state.shuffle {
            self.queue.shuffle();
        }
        if let Some(id) = self.queue.current().cloned() {
            self.play_track(&id)?;
        }
        Ok(())
    }

    pub fn get_state(&self) -> &PlayerState {
        &self.state
    }

    /// The track being played or paused, if any.
    pub fn current_track(&self) -> Option<Track> {
        if let Some(track) = &self.external {
            return Some(track.clone());
        }
        let id = self.state.current_track_id.as_ref()?;
        self.repository.read().unwrap().find_by_id(id).ok().flatten()
    }

    /// Sync position from audio engine and handle end-of-track.
    pub fn tick(&mut self) {
        if self.state.status == PlaybackStatus::Playing {
            self.audio.heal();
            self.state.position = self.audio.position();

            if self.audio.is_finished() {
                if self.external.is_some() {
                    // A cast track never advances the queue.
                    let _ = self.audio.stop();
                    self.state.status = PlaybackStatus::Stopped;
                    self.state.position = Duration::ZERO;
                    return;
                }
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
                let id = self.queue.advance();
                if let Some(id) = id {
                    self.play_track(&id)?;
                } else {
                    // End of queue: keep the last track displayed, rewound.
                    self.audio.stop()?;
                    self.state.status = PlaybackStatus::Stopped;
                    self.state.position = Duration::ZERO;
                }
            }
        }
        Ok(())
    }

    /// Play a track cast from another device (not in the library). The queue
    /// is left untouched; `start` is where playback begins.
    pub fn play_external(
        &mut self,
        track: Track,
        start: Duration,
        playing: bool,
    ) -> Result<(), DomainError> {
        self.audio.set_next_before_play(None);
        self.audio.play(&track.path, start)?;
        if !playing {
            self.audio.pause()?;
        }
        if self.external.is_none() {
            // The first cast track: what was here comes back after.
            self.before_external = self.state.current_track_id.clone().map(|id| {
                (id, self.state.position, self.state.duration, self.state.status)
            });
        }
        self.state.current_track_id = Some(track.id.clone());
        self.state.status = if playing {
            PlaybackStatus::Playing
        } else {
            PlaybackStatus::Paused
        };
        self.state.duration = track.duration.unwrap_or(Duration::ZERO);
        self.state.position = start;
        self.external = Some(track);
        Ok(())
    }

    /// The output was paused or resumed from elsewhere (the device cast
    /// to): the state follows it, without sending it any command.
    pub fn follow_output(&mut self) {
        match self.state.status {
            PlaybackStatus::Playing if self.audio.is_paused() => {
                self.state.status = PlaybackStatus::Paused;
            }
            PlaybackStatus::Paused if self.audio.is_playing() => {
                self.state.status = PlaybackStatus::Playing;
            }
            _ => {}
        }
    }

    pub fn external(&self) -> Option<&Track> {
        self.external.as_ref()
    }

    /// Stop and forget the cast track (no-op when there is none). The track
    /// current before it comes back, paused where it was.
    pub fn end_external(&mut self) {
        if self.external.is_none() {
            return;
        }
        let before = self.before_external.take();
        let _ = self.stop();
        let Some((id, position, duration, status)) = before else {
            return;
        };
        self.state.current_track_id = Some(id);
        self.state.position = position;
        self.state.duration = duration;
        if status == PlaybackStatus::Stopped {
            return;
        }
        // Loaded where it was, paused: play resumes it.
        let Some(track) = self.current_track() else {
            return;
        };
        self.announce_next(Some(&track.id), true);
        let loaded = self.audio.play(&track.path, position);
        if loaded.and_then(|()| self.audio.pause()).is_ok() {
            self.state.status = PlaybackStatus::Paused;
        }
    }

    pub fn toggle_shuffle(&mut self) {
        self.state.shuffle = !self.state.shuffle;
        if self.state.shuffle {
            self.queue.shuffle();
        } else {
            self.queue.unshuffle();
        }
        self.announce_next(self.state.current_track_id.clone().as_ref(), false);
    }

    pub fn cycle_repeat(&mut self) {
        self.state.repeat = match self.state.repeat {
            RepeatMode::None => RepeatMode::All,
            RepeatMode::All => RepeatMode::One,
            RepeatMode::One => RepeatMode::None,
        };
        self.announce_next(self.state.current_track_id.clone().as_ref(), false);
    }

    pub fn queue(&self) -> &Queue {
        &self.queue
    }
}
