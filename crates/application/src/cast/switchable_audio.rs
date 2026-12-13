use crate::ports::audio_port::AudioPort;
use domain::errors::DomainError;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

/// Sortie audio qui délègue à la sortie active : locale, ou un appareil distant.
pub struct SwitchableAudio {
    local: Arc<dyn AudioPort>,
    current: RwLock<Arc<dyn AudioPort>>,
    /// Last announced next track, given again to a new output.
    next: Mutex<Option<PathBuf>>,
}

impl SwitchableAudio {
    pub fn new(local: Arc<dyn AudioPort>) -> SwitchableAudio {
        SwitchableAudio {
            current: RwLock::new(local.clone()),
            local,
            next: Mutex::new(None),
        }
    }

    fn cur(&self) -> Arc<dyn AudioPort> {
        self.current
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn set_output(&self, out: Arc<dyn AudioPort>) {
        let next = self.next.lock().unwrap_or_else(|e| e.into_inner()).clone();
        out.set_next(next.as_deref());
        *self.current.write().unwrap_or_else(|e| e.into_inner()) = out;
    }

    pub fn local(&self) -> Arc<dyn AudioPort> {
        self.local.clone()
    }

    pub fn is_remote(&self) -> bool {
        let cur = self.cur();
        !std::ptr::eq(
            Arc::as_ptr(&cur) as *const (),
            Arc::as_ptr(&self.local) as *const (),
        )
    }
}

impl AudioPort for SwitchableAudio {
    fn play(&self, path: &Path, start_position: Duration) -> Result<(), DomainError> {
        self.cur().play(path, start_position)
    }
    fn pause(&self) -> Result<(), DomainError> {
        self.cur().pause()
    }
    fn resume(&self) -> Result<(), DomainError> {
        self.cur().resume()
    }
    fn stop(&self) -> Result<(), DomainError> {
        self.cur().stop()
    }
    fn seek(&self, position: Duration) -> Result<(), DomainError> {
        self.cur().seek(position)
    }
    fn set_volume(&self, volume: f32) -> Result<(), DomainError> {
        self.cur().set_volume(volume)
    }
    fn position(&self) -> Duration {
        self.cur().position()
    }
    fn is_playing(&self) -> bool {
        self.cur().is_playing()
    }
    fn is_paused(&self) -> bool {
        self.cur().is_paused()
    }
    fn is_finished(&self) -> bool {
        self.cur().is_finished()
    }
    fn heal(&self) {
        self.cur().heal()
    }
    fn received_share(&self) -> Option<f64> {
        self.cur().received_share()
    }
    fn set_next(&self, next: Option<&Path>) {
        *self.next.lock().unwrap_or_else(|e| e.into_inner()) = next.map(Path::to_path_buf);
        self.cur().set_next(next)
    }
    fn set_next_before_play(&self, next: Option<&Path>) {
        *self.next.lock().unwrap_or_else(|e| e.into_inner()) = next.map(Path::to_path_buf);
        self.cur().set_next_before_play(next)
    }
}
