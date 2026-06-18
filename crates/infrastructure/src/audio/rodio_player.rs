use application::ports::audio_port::AudioPort;
use domain::errors::DomainError;
use rodio::{Decoder, OutputStream, OutputStreamHandle, Sink};
use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct SinkState {
    sink: Sink,
}

/// The player wraps an OutputStreamHandle (Send+Sync).
/// Caller is responsible for keeping the OutputStream alive.
pub struct RodioPlayer {
    stream_handle: OutputStreamHandle,
    inner: Arc<Mutex<Option<SinkState>>>,
    volume: Arc<Mutex<f32>>,
}

impl RodioPlayer {
    /// Returns both the player and the OutputStream.
    /// The caller MUST keep `OutputStream` alive for as long as audio plays.
    pub fn new() -> Result<(Self, OutputStream), DomainError> {
        let (stream, stream_handle) =
            OutputStream::try_default().map_err(|e| DomainError::Audio(e.to_string()))?;
        let player = Self {
            stream_handle,
            inner: Arc::new(Mutex::new(None)),
            volume: Arc::new(Mutex::new(0.8)),
        };
        Ok((player, stream))
    }
}

impl AudioPort for RodioPlayer {
    fn play(&self, path: &Path, start_position: Duration) -> Result<(), DomainError> {
        let file = File::open(path).map_err(|e| DomainError::Io(e.to_string()))?;
        let source =
            Decoder::new(BufReader::new(file)).map_err(|e| DomainError::Audio(e.to_string()))?;

        let sink = Sink::try_new(&self.stream_handle)
            .map_err(|e| DomainError::Audio(e.to_string()))?;

        let vol = *self.volume.lock().unwrap();
        sink.set_volume(vol);
        sink.append(source);

        if start_position > Duration::ZERO {
            let _ = sink.try_seek(start_position); // best-effort
        }

        *self.inner.lock().unwrap() = Some(SinkState { sink });
        Ok(())
    }

    fn pause(&self) -> Result<(), DomainError> {
        if let Some(s) = self.inner.lock().unwrap().as_ref() {
            s.sink.pause();
        }
        Ok(())
    }

    fn resume(&self) -> Result<(), DomainError> {
        if let Some(s) = self.inner.lock().unwrap().as_ref() {
            s.sink.play();
        }
        Ok(())
    }

    fn stop(&self) -> Result<(), DomainError> {
        let mut guard = self.inner.lock().unwrap();
        if let Some(s) = guard.as_ref() {
            s.sink.stop();
        }
        *guard = None;
        Ok(())
    }

    fn seek(&self, position: Duration) -> Result<(), DomainError> {
        if let Some(s) = self.inner.lock().unwrap().as_ref() {
            s.sink
                .try_seek(position)
                .map_err(|e| DomainError::Audio(e.to_string()))?;
        }
        Ok(())
    }

    fn set_volume(&self, volume: f32) -> Result<(), DomainError> {
        *self.volume.lock().unwrap() = volume;
        if let Some(s) = self.inner.lock().unwrap().as_ref() {
            s.sink.set_volume(volume);
        }
        Ok(())
    }

    fn position(&self) -> Duration {
        self.inner
            .lock()
            .unwrap()
            .as_ref()
            .map(|s| s.sink.get_pos())
            .unwrap_or(Duration::ZERO)
    }

    fn is_playing(&self) -> bool {
        self.inner
            .lock()
            .unwrap()
            .as_ref()
            .map(|s| !s.sink.is_paused() && !s.sink.empty())
            .unwrap_or(false)
    }

    fn is_paused(&self) -> bool {
        self.inner
            .lock()
            .unwrap()
            .as_ref()
            .map(|s| s.sink.is_paused())
            .unwrap_or(false)
    }

    fn is_finished(&self) -> bool {
        self.inner
            .lock()
            .unwrap()
            .as_ref()
            .map(|s| s.sink.empty())
            .unwrap_or(false)
    }
}
