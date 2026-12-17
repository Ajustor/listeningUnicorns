use crate::ports::audio_port::AudioPort;
use crate::ports::media_resolver_port::{MediaResolver, Resolved};
use domain::entities::playback::SavedPlayback;
use domain::entities::player_state::{PlaybackStatus, PlayerState, RepeatMode};
use domain::entities::queue::Queue;
use domain::entities::track::{Track, TrackId};
use domain::errors::DomainError;
use domain::repositories::track_repository::TrackRepository;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;

/// Kept between a seek and the end of what is received: the share of bytes
/// only estimates the share of time.
const SEEK_MARGIN: Duration = Duration::from_secs(5);

/// Where a seek to `target` may go in a file of `duration` of which
/// `received` (see `AudioPort::received_share`) is there: back anywhere, but
/// forward only up to what is received, less a margin, so the output never
/// waits for the network.
pub fn seek_target(
    target: Duration,
    duration: Duration,
    received: Option<f64>,
    position: Duration,
) -> Duration {
    let Some(share) = received else {
        return target;
    };
    let limit = duration
        .mul_f64(share.clamp(0.0, 1.0))
        .saturating_sub(SEEK_MARGIN)
        .max(position);
    target.min(limit)
}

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
    /// Gives the file of a remote track (none: remote tracks cannot play).
    resolver: Option<Arc<dyn MediaResolver>>,
    /// Whether the resolver was ever told about a remote track: until then a
    /// local-only queue never calls it.
    streamed: bool,
    /// Last track that could not be played, for the UI to show once.
    error: Option<String>,
    /// Tracks skipped in a row because they failed: stops a queue where
    /// nothing plays from looping.
    failures: usize,
    /// Where the loading track goes once started (`resume_here` while it
    /// loaded); only ever for the current track.
    resume_at: Option<Duration>,
    /// The last track skipped because it could not be played, until another
    /// one is played (see `output_failed`).
    skipped: Option<TrackId>,
    /// Restored at launch (`restore`): the current track shows paused but
    /// nothing is on the output yet; play loads it where it was.
    cold: bool,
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
            resolver: None,
            streamed: false,
            error: None,
            failures: 0,
            resume_at: None,
            skipped: None,
            cold: false,
        }
    }

    pub fn set_resolver(&mut self, r: Arc<dyn MediaResolver>) {
        self.resolver = Some(r);
    }

    /// The last track that could not be played, once.
    pub fn take_error(&mut self) -> Option<String> {
        self.error.take()
    }

    pub fn play_track(&mut self, id: &TrackId) -> Result<(), DomainError> {
        let track = self
            .repository
            .read()
            .unwrap()
            .find_by_id(id)?
            .ok_or_else(|| DomainError::NotFound(id.to_string()))?;
        self.resume_at = None;
        self.skipped = None;
        self.cold = false;

        // The resolver hears of the new current track before of its next:
        // else it would cancel the download of the track being moved to.
        if track.remote.is_some() {
            return self.play_remote(track);
        }
        if self.streamed {
            // Nothing remote plays any more: the resolver drops its download.
            if let Some(r) = &self.resolver {
                r.resolve(&track);
            }
        }
        self.announce_next(Some(id), true);
        self.audio.play(&track.path, Duration::ZERO)?;
        self.failures = 0;
        self.external = None;
        self.before_external = None;
        self.state.current_track_id = Some(id.clone());
        self.state.status = PlaybackStatus::Playing;
        self.state.loading = false;
        self.state.duration = track.duration.unwrap_or(Duration::ZERO);
        self.state.position = Duration::ZERO;
        Ok(())
    }

    /// Where a remote track stands with the resolver.
    fn resolve(&mut self, track: &Track) -> Resolved {
        match &self.resolver {
            Some(r) => {
                self.streamed = true;
                r.resolve(track)
            }
            None => Resolved::Failed(format!("{} : lecture impossible (réseau)", track.title)),
        }
    }

    /// A remote track becomes current: it plays if its file is ready, else it
    /// loads (playing, at 0) until a `tick` finds it ready.
    fn play_remote(&mut self, track: Track) -> Result<(), DomainError> {
        let resolved = self.resolve(&track);
        self.announce_next(Some(&track.id), true);
        if let Resolved::Pending = resolved {
            // Whatever played before must not go on while this one loads.
            self.audio.stop()?;
        }
        self.external = None;
        self.before_external = None;
        self.state.current_track_id = Some(track.id.clone());
        self.state.status = PlaybackStatus::Playing;
        self.state.duration = track.duration.unwrap_or(Duration::ZERO);
        self.state.position = Duration::ZERO;
        self.state.loading = true;
        self.settle(resolved)
    }

    /// Acts on what the resolver said of the current (loading) track.
    fn settle(&mut self, resolved: Resolved) -> Result<(), DomainError> {
        match resolved {
            Resolved::Pending => Ok(()),
            Resolved::Ready(path) => self.start_loaded(&path),
            Resolved::Failed(m) => self.skip_failed(m),
        }
    }

    /// The loading track's file is ready: it plays from the start.
    fn start_loaded(&mut self, path: &Path) -> Result<(), DomainError> {
        self.state.loading = false;
        self.state.position = Duration::ZERO;
        if self.audio.play(path, Duration::ZERO).is_err() {
            // The resolver knows when the source refused the track midway (no
            // stream, session expired); otherwise the network is the likely cause.
            let track = self.current_track();
            let verdict = track.as_ref().map(|t| self.resolve(t));
            let message = match verdict {
                Some(Resolved::Failed(m)) => m,
                _ => {
                    let title = track.map(|t| t.title).unwrap_or_default();
                    format!("{title} : lecture impossible (réseau)")
                }
            };
            return self.skip_failed(message);
        }
        self.failures = 0;
        match self.resume_at.take() {
            Some(at) => self.seek(at),
            None => Ok(()),
        }
    }

    /// The current track cannot be played: the error is kept for the UI and
    /// the queue moves on, as at the end of a track. When nothing in the queue
    /// plays (or it repeats this very track), playback stops.
    fn skip_failed(&mut self, message: String) -> Result<(), DomainError> {
        let failed = self.state.current_track_id.clone();
        self.error = Some(message);
        self.resume_at = None;
        self.state.loading = false;
        self.failures += 1;
        let result = if self.state.repeat == RepeatMode::One
            || self.failures >= self.queue.len().max(1)
        {
            self.failures = 0;
            self.state.status = PlaybackStatus::Stopped;
            self.state.position = Duration::ZERO;
            self.audio.stop()
        } else {
            self.handle_finished()
        };
        self.skipped = failed;
        result
    }

    /// The current track is a server's title its source failed (download
    /// cut, title refused): skipped with the source's message, as when it
    /// fails to load. False when its file is fine, or not a server's.
    fn skip_if_source_failed(&mut self) -> bool {
        if self.external.is_some() || self.state.loading {
            return false;
        }
        let Some(track) = self.current_track().filter(|t| t.remote.is_some()) else {
            return false;
        };
        // The current track is already the resolver's: asking does not
        // cancel anything.
        match self.resolve(&track) {
            Resolved::Failed(m) => {
                let _ = self.skip_failed(m);
                true
            }
            _ => false,
        }
    }

    /// The output could not play the track `id` (the device cast to failed
    /// or refused it). A server's title its source failed is skipped with the
    /// source's message, as it would be here: true then, also when it was
    /// skipped already. False: the output's own failure, nothing done.
    pub fn output_failed(&mut self, id: &TrackId) -> bool {
        if self.skipped.as_ref() == Some(id) {
            return true;
        }
        if self.state.status == PlaybackStatus::Stopped
            || self.state.current_track_id.as_ref() != Some(id)
        {
            return false;
        }
        self.skip_if_source_failed()
    }

    pub fn toggle_play_pause(&mut self) -> Result<(), DomainError> {
        match self.state.status {
            // While loading nothing is on the output: only the state changes,
            // and a `tick` starts the track once playing again.
            PlaybackStatus::Playing => {
                if !self.state.loading {
                    self.audio.pause()?;
                }
                self.state.status = PlaybackStatus::Paused;
            }
            PlaybackStatus::Paused if self.cold => {
                return self.resume_here(self.state.position, false);
            }
            PlaybackStatus::Paused => {
                if !self.state.loading {
                    self.audio.resume()?;
                }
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
        self.cold = false;
        self.external = None;
        self.before_external = None;
        self.failures = 0;
        self.resume_at = None;
        self.skipped = None;
        self.state.loading = false;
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

    /// Seeks the playing track; in a file still downloading, forward only up
    /// to what is received (see `seek_target`).
    pub fn seek(&mut self, position: Duration) -> Result<(), DomainError> {
        let duration = self
            .current_track()
            .and_then(|t| t.duration)
            .unwrap_or(Duration::ZERO);
        let received = self.audio.received_share();
        if self.cold {
            // Nothing on the output yet: play starts there.
            self.state.position = if duration.is_zero() {
                position
            } else {
                position.min(duration)
            };
            return Ok(());
        }
        let position = seek_target(position, duration, received, self.state.position);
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
    /// A remote next track has no file to chain: the resolver fetches it.
    fn announce_next(&mut self, playing: Option<&TrackId>, before_play: bool) {
        let next = match (playing, self.queue.current()) {
            (Some(p), Some(c)) if p == c => self.queue.peek_next(self.state.repeat),
            _ => None,
        };
        let next = next.and_then(|id| {
            let repo = self.repository.read().unwrap();
            repo.find_by_id(id).ok().flatten()
        });
        let remote = next.as_ref().filter(|t| t.remote.is_some());
        let path: Option<PathBuf> = match &next {
            Some(t) if t.remote.is_none() => Some(t.path.clone()),
            _ => None,
        };
        if before_play {
            self.audio.set_next_before_play(path.as_deref());
        } else {
            self.audio.set_next(path.as_deref());
        }
        if let Some(r) = &self.resolver {
            if remote.is_some() || self.streamed {
                r.prefetch(remote);
                self.streamed = true;
            }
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
        self.failures = 0;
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

    /// Add tracks to the queue, in order, without cutting playback (after the
    /// current track and earlier batches when shuffled). When nothing plays
    /// (stopped, even with the last track still shown), the first one starts.
    pub fn enqueue(&mut self, ids: Vec<TrackId>) -> Result<(), DomainError> {
        if ids.is_empty() {
            return Ok(());
        }
        let idle = self.state.status == PlaybackStatus::Stopped && self.external.is_none();
        if idle {
            // Last of the original order: `play_queue_at` counts from there.
            let at = self.queue.len();
            self.queue.append(ids);
            return self.play_queue_at(at);
        }
        self.queue.append(ids);
        self.announce_next(self.state.current_track_id.clone().as_ref(), false);
        Ok(())
    }

    /// Take the tracks `gone` accepts out of the queue (their source went
    /// away). If the current one goes, the next kept track plays when one was
    /// playing; otherwise playback stops.
    pub fn remove_tracks(&mut self, gone: &dyn Fn(&TrackId) -> bool) -> Result<(), DomainError> {
        let current = self.state.current_track_id.clone();
        let current_gone = self.external.is_none() && current.as_ref().is_some_and(gone);
        let next = match (current_gone, self.queue.current_index()) {
            (true, Some(i)) => self.queue.tracks()[i + 1..].iter().find(|t| !gone(t)).cloned(),
            _ => None,
        };
        self.queue.retain(|t| !gone(t));
        if self.before_external.as_ref().is_some_and(|(id, ..)| gone(id)) {
            self.before_external = None;
        }
        if !current_gone {
            self.announce_next(current.as_ref(), false);
            return Ok(());
        }
        let playing = self.state.status == PlaybackStatus::Playing;
        match next {
            Some(id) if playing => {
                if let Some(i) = self.queue.tracks().iter().position(|t| *t == id) {
                    self.queue.set_current(i);
                }
                self.play_track(&id)
            }
            _ => self.stop(),
        }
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
        if self.state.status == PlaybackStatus::Playing && self.state.loading {
            // Still loading: asked again until its file is ready (or failed).
            if let Some(track) = self.current_track() {
                let resolved = self.resolve(&track);
                if let Resolved::Ready(_) = resolved {
                    self.announce_next(Some(&track.id), true);
                }
                let _ = self.settle(resolved);
            } else {
                // Gone from the library while loading: nothing left to load.
                let _ = self.stop();
            }
            return;
        }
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
                // A server's title ended early by its download failing is
                // skipped with the source's message.
                if !self.skip_if_source_failed() {
                    let _ = self.handle_finished();
                }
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
        self.cold = false;
        self.audio.play(&track.path, start)?;
        self.state.loading = false;
        self.resume_at = None;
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
        if self.state.loading {
            // Nothing on the output yet: it has nothing to say.
            return;
        }
        match self.state.status {
            PlaybackStatus::Playing if self.audio.is_paused() => {
                self.state.status = PlaybackStatus::Paused;
            }
            PlaybackStatus::Paused if self.audio.is_playing() => {
                self.state.status = PlaybackStatus::Playing;
                // Started from the output itself (a cast device): it holds
                // the track now.
                self.cold = false;
            }
            _ => {}
        }
    }

    /// The file of the current track, to hand to another output: a local
    /// track's path, a remote one's file once the resolver has it. None when
    /// stopped or still loading (a `tick` then starts it on the new output).
    /// A remote track its source failed meanwhile is skipped with its
    /// message: the file is then the next one's.
    pub fn current_file(&mut self) -> Option<PathBuf> {
        loop {
            if self.state.status == PlaybackStatus::Stopped || self.state.loading {
                return None;
            }
            let track = self.current_track()?;
            if track.remote.is_none() {
                return Some(track.path);
            }
            // The current track is already the resolver's: asking does not
            // cancel anything.
            match self.resolve(&track) {
                Resolved::Ready(path) => return Some(path),
                Resolved::Pending => return None,
                // Skipping either stops, loads or plays another track.
                Resolved::Failed(m) => {
                    if self.skip_failed(m).is_err() {
                        return None;
                    }
                }
            }
        }
    }

    /// Plays the current track again on the output now in use (back from a
    /// cast), at `position`, paused if `paused`. Nothing when stopped. A
    /// remote file still downloading is opened at the start then sought
    /// within what is received; one not ready yet loads, and goes to
    /// `position` once started.
    pub fn resume_here(&mut self, position: Duration, paused: bool) -> Result<(), DomainError> {
        if self.state.status == PlaybackStatus::Stopped {
            return Ok(());
        }
        let Some(track) = self.current_track() else {
            return Ok(());
        };
        self.resume_at = None;
        self.cold = false;
        let status = if paused {
            PlaybackStatus::Paused
        } else {
            PlaybackStatus::Playing
        };
        if track.remote.is_none() {
            self.announce_next(Some(&track.id), true);
            self.audio.play(&track.path, position)?;
            self.state.loading = false;
            self.state.position = position;
        } else {
            match self.resolve(&track) {
                Resolved::Ready(path) => {
                    self.announce_next(Some(&track.id), true);
                    self.audio.play(&path, Duration::ZERO)?;
                    self.state.loading = false;
                    self.state.position = Duration::ZERO;
                    self.seek(position)?;
                }
                Resolved::Pending => {
                    self.audio.stop()?;
                    self.state.loading = true;
                    self.state.position = position;
                    self.state.status = status;
                    self.resume_at = Some(position);
                    return Ok(());
                }
                Resolved::Failed(m) => {
                    self.skip_failed(m)?;
                    // The next track waits, paused, as this one would have.
                    if paused && self.state.status == PlaybackStatus::Playing {
                        self.toggle_play_pause()?;
                    }
                    return Ok(());
                }
            }
        }
        if paused {
            self.audio.pause()?;
        }
        self.state.status = status;
        Ok(())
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
        let path = if track.remote.is_some() {
            match self.resolve(&track) {
                Resolved::Ready(p) => p,
                // Not on the device any more: left stopped, play loads it again.
                _ => return,
            }
        } else {
            track.path.clone()
        };
        self.announce_next(Some(&track.id), true);
        // A server's file may still be downloading: opened at the start, then
        // sought within what is received (see `seek`), never waiting for bytes.
        let remote = track.remote.is_some();
        let start = if remote { Duration::ZERO } else { position };
        let mut loaded = self.audio.play(&path, start);
        if remote && loaded.is_ok() {
            self.state.position = Duration::ZERO;
            loaded = self.seek(position);
        }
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

    /// Restored and not played yet: nothing is on the output, the position is
    /// the state's (see `restore`).
    pub fn is_cold(&self) -> bool {
        self.cold
    }

    /// What to keep for the next launch (`explored` is the app's to fill).
    pub fn snapshot(&self) -> SavedPlayback {
        SavedPlayback {
            tracks: self.queue.tracks().to_vec(),
            original: self.queue.original().to_vec(),
            index: self.queue.current_index(),
            shuffle: self.state.shuffle,
            repeat: self.state.repeat,
            position_secs: self.state.position.as_secs_f64(),
            explored: Vec::new(),
        }
    }

    /// Puts back what `snapshot` gave, keeping only the tracks `keep` accepts.
    /// The current track, if kept, shows paused at its position without
    /// anything sent to the output: play loads it there (see `cold`).
    pub fn restore(&mut self, saved: &SavedPlayback, keep: &dyn Fn(&TrackId) -> bool) {
        let tracks: Vec<TrackId> = saved.tracks.iter().filter(|id| keep(id)).cloned().collect();
        let original: Vec<TrackId> = saved.original.iter().filter(|id| keep(id)).cloned().collect();
        // The current track, where it lands once the dropped ones are gone,
        // and whether it is the saved one. Gone: the next kept one, else the
        // one before, from its start.
        let (index, same) = match saved.index.filter(|&i| i < saved.tracks.len()) {
            None => (None, false),
            Some(i) => {
                let before = saved.tracks[..i].iter().filter(|id| keep(id)).count();
                if keep(&saved.tracks[i]) {
                    (Some(before), true)
                } else if before < tracks.len() {
                    (Some(before), false)
                } else {
                    (before.checked_sub(1), false)
                }
            }
        };
        let current = index.and_then(|i| tracks.get(i)).cloned();
        self.queue = Queue::restore(original, tracks, index, saved.shuffle);
        self.state.shuffle = saved.shuffle;
        self.state.repeat = saved.repeat;
        self.state.loading = false;
        self.resume_at = None;
        self.external = None;
        self.before_external = None;
        match current {
            Some(id) => {
                let duration = self
                    .repository
                    .read()
                    .unwrap()
                    .find_by_id(&id)
                    .ok()
                    .flatten()
                    .and_then(|t| t.duration)
                    .unwrap_or(Duration::ZERO);
                let position = if same {
                    Duration::try_from_secs_f64(saved.position_secs.max(0.0))
                        .unwrap_or(Duration::ZERO)
                } else {
                    Duration::ZERO
                };
                self.state.current_track_id = Some(id);
                self.state.duration = duration;
                self.state.position = position;
                self.state.status = PlaybackStatus::Paused;
                self.cold = true;
            }
            None => {
                self.state.current_track_id = None;
                self.state.duration = Duration::ZERO;
                self.state.position = Duration::ZERO;
                self.state.status = PlaybackStatus::Stopped;
                self.cold = false;
            }
        }
    }
}
