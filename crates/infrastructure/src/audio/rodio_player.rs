use application::ports::audio_port::AudioPort;
use domain::errors::DomainError;
use rodio::{Decoder, OutputStream, OutputStreamHandle, Sink, Source};
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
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
    /// Fichier de la piste en cours (pour le repli de `seek` par re-décodage).
    current_path: Arc<Mutex<Option<PathBuf>>>,
    /// Décalage à ajouter à `sink.get_pos()` pour obtenir la position absolue. Vaut 0 en lecture
    /// normale et après un `try_seek` natif (get_pos est alors absolu). Vaut la position cible
    /// après un repli par `skip_duration` (la nouvelle source repart de 0). `>0` ⇒ « mode repli ».
    base_offset: Arc<Mutex<Duration>>,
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
            current_path: Arc::new(Mutex::new(None)),
            base_offset: Arc::new(Mutex::new(Duration::ZERO)),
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

        *self.current_path.lock().unwrap() = Some(path.to_path_buf());
        *self.base_offset.lock().unwrap() = Duration::ZERO;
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
        *self.base_offset.lock().unwrap() = Duration::ZERO;
        *self.current_path.lock().unwrap() = None;
        Ok(())
    }

    /// Déplacement dans la piste. D'abord `try_seek` natif (instantané, supporté par les
    /// décodeurs symphonia : mp3/flac/ogg/wav…). Si le format ne le supporte pas, repli :
    /// on rouvre le fichier et on saute `position` via `skip_duration` (marche pour tout
    /// format décodable), en conservant volume et état pause.
    fn seek(&self, position: Duration) -> Result<(), DomainError> {
        // En « mode repli » (offset>0), on ne retente pas le seek natif (ambigu sur une source
        // déjà issue d'un skip) : on re-décode directement.
        let in_fallback = *self.base_offset.lock().unwrap() > Duration::ZERO;

        if !in_fallback {
            let guard = self.inner.lock().unwrap();
            match guard.as_ref() {
                None => return Ok(()), // rien à lire
                Some(s) => {
                    if s.sink.try_seek(position).is_ok() {
                        // get_pos devient absolu après un seek natif → pas de décalage.
                        drop(guard);
                        *self.base_offset.lock().unwrap() = Duration::ZERO;
                        return Ok(());
                    }
                }
            }
        }

        // Repli : re-décodage + skip_duration.
        let path = self.current_path.lock().unwrap().clone();
        let Some(path) = path else {
            return Ok(());
        };
        let was_paused = self
            .inner
            .lock()
            .unwrap()
            .as_ref()
            .map(|s| s.sink.is_paused())
            .unwrap_or(false);

        let file = File::open(&path).map_err(|e| DomainError::Io(e.to_string()))?;
        let source =
            Decoder::new(BufReader::new(file)).map_err(|e| DomainError::Audio(e.to_string()))?;
        let sink =
            Sink::try_new(&self.stream_handle).map_err(|e| DomainError::Audio(e.to_string()))?;
        sink.set_volume(*self.volume.lock().unwrap());
        sink.append(source.skip_duration(position));
        if was_paused {
            sink.pause();
        }

        *self.base_offset.lock().unwrap() = position;
        *self.inner.lock().unwrap() = Some(SinkState { sink });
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
        let offset = *self.base_offset.lock().unwrap();
        let played = self
            .inner
            .lock()
            .unwrap()
            .as_ref()
            .map(|s| s.sink.get_pos())
            .unwrap_or(Duration::ZERO);
        offset + played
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
