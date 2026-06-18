use std::sync::{Arc, RwLock};
use std::time::Duration;
use domain::entities::player_state::{PlayerState, PlaybackStatus, RepeatMode};
use domain::entities::queue::Queue;
use domain::entities::track::{Track, TrackId};
use domain::errors::DomainError;
use domain::repositories::track_repository::TrackRepository;
use crate::ports::audio_port::AudioPort;
use rand::Rng;

/// Index de la piste courante dans une nouvelle file, s'il y figure (sert à préserver
/// le curseur de lecture quand la liste est reconstruite).
pub fn cursor_for_current(ids: &[TrackId], current: Option<&TrackId>) -> Option<usize> {
    current.and_then(|id| ids.iter().position(|t| t == id))
}

/// Tire un index aléatoire dans `0..len`, différent de `current` quand c'est possible.
pub fn pick_random_next(len: usize, current: Option<usize>, rng: &mut impl Rng) -> Option<usize> {
    match len {
        0 => None,
        1 => Some(0),
        _ => {
            let cur = current.unwrap_or(usize::MAX);
            loop {
                let idx = rng.gen_range(0..len);
                if idx != cur {
                    return Some(idx);
                }
            }
        }
    }
}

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
        let state = PlayerState::default();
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

    /// Joue une piste directement (hors bibliothèque/repo), p.ex. une piste distante résolue en fichier local.
    pub fn play_track_direct(&mut self, track: Track) -> Result<(), DomainError> {
        self.audio.play(&track.path, std::time::Duration::ZERO)?;
        self.state.status = PlaybackStatus::Playing;
        self.state.current_track_id = Some(track.id.clone());
        self.state.duration = track.duration.unwrap_or_default();
        self.state.position = std::time::Duration::ZERO;
        self.queue.replace(vec![track.id.clone()]);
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

    fn select_next_index(&self, wrap: bool) -> Option<usize> {
        let len = self.queue.len();
        if len == 0 {
            return None;
        }
        if self.state.shuffle {
            return pick_random_next(len, self.queue.current_index(), &mut rand::thread_rng());
        }
        match self.queue.current_index() {
            Some(i) if i + 1 < len => Some(i + 1),
            Some(_) => {
                if wrap {
                    Some(0)
                } else {
                    None
                }
            }
            None => Some(0),
        }
    }

    pub fn skip_to_next(&mut self) -> Result<(), DomainError> {
        let wrap = self.state.repeat == RepeatMode::All;
        match self.select_next_index(wrap) {
            Some(idx) => {
                self.queue.set_current(idx);
                if let Some(id) = self.queue.current().cloned() {
                    self.play_track(&id)?;
                }
            }
            None => self.stop()?,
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

    /// Remplace la file en conservant le curseur sur la piste en cours si elle est encore
    /// présente (sinon curseur = None). Préserve la lecture pendant une recherche/un import.
    pub fn set_queue_preserving_current(&mut self, track_ids: Vec<TrackId>) {
        let idx = cursor_for_current(&track_ids, self.state.current_track_id.as_ref());
        self.queue.replace(track_ids);
        if let Some(i) = idx {
            self.queue.set_current(i);
        }
    }

    pub fn play_queue_at(&mut self, index: usize) -> Result<(), DomainError> {
        self.queue.set_current(index);
        if let Some(id) = self.queue.current().cloned() {
            self.play_track(&id)?;
        }
        Ok(())
    }

    /// Remplace la file par `ids` et lance la première piste.
    pub fn play_ids(&mut self, ids: Vec<TrackId>) -> Result<(), DomainError> {
        self.queue.replace(ids);
        if !self.queue.is_empty() {
            self.play_queue_at(0)?;
        }
        Ok(())
    }

    /// Remplace la file par `ids` et lit la piste à `index` (clampé). Pour lire un album à
    /// partir d'une piste donnée.
    pub fn play_ids_at(&mut self, ids: Vec<TrackId>, index: usize) -> Result<(), DomainError> {
        self.queue.replace(ids);
        if !self.queue.is_empty() {
            let i = index.min(self.queue.len().saturating_sub(1));
            self.play_queue_at(i)?;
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
        if self.state.repeat == RepeatMode::One {
            if let Some(id) = self.state.current_track_id.clone() {
                self.play_track(&id)?;
            }
            return Ok(());
        }
        let wrap = self.state.repeat == RepeatMode::All;
        match self.select_next_index(wrap) {
            Some(idx) => {
                self.queue.set_current(idx);
                if let Some(id) = self.queue.current().cloned() {
                    self.play_track(&id)?;
                }
            }
            None => {
                self.state.status = PlaybackStatus::Stopped;
                self.state.current_track_id = None;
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

#[cfg(test)]
mod tests {
    use super::*;
    use rand::SeedableRng;
    use rand::rngs::StdRng;

    #[test]
    fn cursor_for_current_finds_present_track() {
        let a = TrackId::from_path(std::path::Path::new("/a.mp3"));
        let b = TrackId::from_path(std::path::Path::new("/b.mp3"));
        let c = TrackId::from_path(std::path::Path::new("/c.mp3"));
        let ids = vec![a.clone(), b.clone(), c.clone()];
        assert_eq!(cursor_for_current(&ids, Some(&b)), Some(1));
        let missing = TrackId::from_path(std::path::Path::new("/z.mp3"));
        assert_eq!(cursor_for_current(&ids, Some(&missing)), None);
        assert_eq!(cursor_for_current(&ids, None), None);
    }

    #[test]
    fn pick_random_next_avoids_current_and_stays_in_range() {
        let mut rng = StdRng::seed_from_u64(42);
        for _ in 0..100 {
            let idx = pick_random_next(5, Some(2), &mut rng).unwrap();
            assert!(idx < 5);
            assert_ne!(idx, 2);
        }
    }

    #[test]
    fn pick_random_next_edge_cases() {
        let mut rng = StdRng::seed_from_u64(1);
        assert_eq!(pick_random_next(0, None, &mut rng), None);
        assert_eq!(pick_random_next(1, Some(0), &mut rng), Some(0));
    }
}
