//! Silent audio backend used when no output device is available, so the app
//! still starts (library browsing keeps working).

use std::path::Path;
use std::time::Duration;

use application::ports::audio_port::AudioPort;
use domain::errors::DomainError;

pub struct NullAudio;

impl AudioPort for NullAudio {
    fn play(&self, _path: &Path, _start: Duration) -> Result<(), DomainError> {
        Err(DomainError::Audio("aucune sortie audio disponible".into()))
    }
    fn pause(&self) -> Result<(), DomainError> {
        Ok(())
    }
    fn resume(&self) -> Result<(), DomainError> {
        Ok(())
    }
    fn stop(&self) -> Result<(), DomainError> {
        Ok(())
    }
    fn seek(&self, _position: Duration) -> Result<(), DomainError> {
        Ok(())
    }
    fn set_volume(&self, _volume: f32) -> Result<(), DomainError> {
        Ok(())
    }
    fn position(&self) -> Duration {
        Duration::ZERO
    }
    fn is_playing(&self) -> bool {
        false
    }
    fn is_paused(&self) -> bool {
        false
    }
    fn is_finished(&self) -> bool {
        false
    }
}
