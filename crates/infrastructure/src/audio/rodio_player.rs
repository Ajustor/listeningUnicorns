use crate::remote::stream_cache::StreamCache;
use application::ports::audio_port::AudioPort;
use domain::errors::DomainError;
use rodio::{Decoder, OutputStream, OutputStreamHandle, Sink, Source};
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A position frozen this long while playing means the output died.
const STALL: Duration = Duration::from_secs(2);

/// After a pause (or a stop) this long the output is reopened before playing: a
/// Bluetooth headset may have put its link to sleep, and Android then closes
/// the stream without anything reopening it.
const LONG_PAUSE: Duration = Duration::from_secs(10);

/// Notices a playing position that stopped moving.
#[derive(Default)]
struct StallWatch {
    last: Option<(Duration, Instant)>,
}

impl StallWatch {
    /// Records the position seen at `now`; true once it has not moved for
    /// `STALL` (then the watch starts over).
    fn observe(&mut self, pos: Duration, now: Instant) -> bool {
        match self.last {
            Some((p, since)) if p == pos => {
                if now.duration_since(since) >= STALL {
                    self.last = None;
                    return true;
                }
                false
            }
            _ => {
                self.last = Some((pos, now));
                false
            }
        }
    }

    fn reset(&mut self) {
        self.last = None;
    }

    /// Like `observe`, but a decoder `waiting` for a file still downloading
    /// is not a dead output: the watch starts over instead.
    fn observe_unless_waiting(&mut self, pos: Duration, now: Instant, waiting: bool) -> bool {
        if waiting {
            self.reset();
            return false;
        }
        self.observe(pos, now)
    }
}

struct SinkState {
    /// Shared with a seek still waiting for its bytes (see `seek`).
    sink: Arc<Sink>,
    /// The file playing, to start it again on a new output.
    path: PathBuf,
}

/// The player wraps an OutputStreamHandle (Send+Sync).
/// Caller is responsible for keeping the OutputStream alive.
pub struct RodioPlayer {
    stream_handle: Mutex<OutputStreamHandle>,
    inner: Arc<Mutex<Option<SinkState>>>,
    volume: Arc<Mutex<f32>>,
    idle_since: Mutex<Option<Instant>>,
    watch: Mutex<StallWatch>,
    /// Files still downloading are read through it, waiting for their bytes.
    stream_cache: Option<Arc<StreamCache>>,
}

impl RodioPlayer {
    /// Returns both the player and the OutputStream.
    /// The caller MUST keep `OutputStream` alive for as long as audio plays.
    pub fn new() -> Result<(Self, OutputStream), DomainError> {
        let (stream, stream_handle) =
            OutputStream::try_default().map_err(|e| DomainError::Audio(e.to_string()))?;
        let player = Self {
            stream_handle: Mutex::new(stream_handle),
            inner: Arc::new(Mutex::new(None)),
            volume: Arc::new(Mutex::new(0.8)),
            idle_since: Mutex::new(None),
            watch: Mutex::new(StallWatch::default()),
            stream_cache: None,
        };
        Ok((player, stream))
    }

    /// Plays files the cache is still downloading without stopping at their
    /// provisional end.
    pub fn with_stream_cache(mut self, cache: Arc<StreamCache>) -> Self {
        self.stream_cache = Some(cache);
        self
    }

    /// Decoder for `path`: through the stream cache while it downloads, else the file.
    fn decode(&self, path: &Path) -> Result<Box<dyn Source<Item = i16> + Send>, DomainError> {
        let growing = self.stream_cache.as_ref().and_then(|c| c.open_reader(path));
        if let Some(reader) = growing {
            let source = Decoder::new(BufReader::new(reader))
                .map_err(|e| DomainError::Audio(e.to_string()))?;
            return Ok(Box::new(source));
        }
        let file = File::open(path).map_err(|e| DomainError::Io(e.to_string()))?;
        let source =
            Decoder::new(BufReader::new(file)).map_err(|e| DomainError::Audio(e.to_string()))?;
        Ok(Box::new(source))
    }

    /// Opens a new output stream in place of the current one. The old one is
    /// dead or about to be replaced; the new one must outlive the app, like
    /// the first (an `OutputStream` cannot be shared across threads).
    fn reopen_output(&self) -> bool {
        match OutputStream::try_default() {
            Ok((stream, handle)) => {
                std::mem::forget(stream);
                *self.stream_handle.lock().unwrap() = handle;
                true
            }
            Err(e) => {
                eprintln!("sortie audio impossible à rouvrir : {e}");
                false
            }
        }
    }

    /// Whether nothing played for `LONG_PAUSE`; playing starts now either way.
    fn idle_too_long(&self) -> bool {
        self.idle_since
            .lock()
            .unwrap()
            .take()
            .is_some_and(|t| t.elapsed() >= LONG_PAUSE)
    }

    /// New sink for `path` at `start`, paused or not, on the current output.
    fn open_sink(&self, path: &Path, start: Duration, paused: bool) -> Result<(), DomainError> {
        let source = self.decode(path)?;

        let sink = Sink::try_new(&self.stream_handle.lock().unwrap())
            .map_err(|e| DomainError::Audio(e.to_string()))?;

        let vol = *self.volume.lock().unwrap();
        sink.set_volume(vol);
        if paused {
            sink.pause();
        }
        sink.append(source);

        let sink = Arc::new(sink);
        if start > Duration::ZERO {
            let _ = self.seek_sink(&sink, path, start); // best-effort
        }

        let old = self.inner.lock().unwrap().replace(SinkState {
            sink,
            path: path.to_path_buf(),
        });
        if let Some(old) = old {
            old.sink.stop();
        }
        self.watch.lock().unwrap().reset();
        Ok(())
    }

    /// `try_seek` waits for the audio thread to seek. In a file still
    /// downloading, that thread may be waiting for bytes: the seek then runs on
    /// its own thread, so the caller (the UI, holding the player) never waits
    /// for the network. A later seek replaces it and lets its thread go.
    fn seek_sink(
        &self,
        sink: &Arc<Sink>,
        path: &Path,
        position: Duration,
    ) -> Result<(), DomainError> {
        let growing = self
            .stream_cache
            .as_ref()
            .is_some_and(|c| c.is_growing(path));
        if growing {
            let sink = sink.clone();
            let _ = std::thread::Builder::new()
                .name("seek".into())
                .spawn(move || {
                    let _ = sink.try_seek(position);
                });
            return Ok(());
        }
        sink.try_seek(position)
            .map_err(|e| DomainError::Audio(e.to_string()))
    }

    /// Reopens the output and starts the current file again where it was.
    fn restart_on_new_output(&self, paused: bool) {
        let current = self
            .inner
            .lock()
            .unwrap()
            .as_ref()
            .map(|s| (s.path.clone(), s.sink.get_pos()));
        let Some((path, pos)) = current else {
            return;
        };
        if self.reopen_output() {
            let _ = self.open_sink(&path, pos, paused);
        }
    }
}

impl AudioPort for RodioPlayer {
    fn play(&self, path: &Path, start_position: Duration) -> Result<(), DomainError> {
        if self.idle_too_long() {
            self.reopen_output();
        }
        self.open_sink(path, start_position, false)
    }

    fn pause(&self) -> Result<(), DomainError> {
        if let Some(s) = self.inner.lock().unwrap().as_ref() {
            s.sink.pause();
        }
        *self.idle_since.lock().unwrap() = Some(Instant::now());
        Ok(())
    }

    fn resume(&self) -> Result<(), DomainError> {
        if self.idle_too_long() {
            self.restart_on_new_output(false);
        }
        if let Some(s) = self.inner.lock().unwrap().as_ref() {
            s.sink.play();
        }
        self.watch.lock().unwrap().reset();
        Ok(())
    }

    fn stop(&self) -> Result<(), DomainError> {
        let mut guard = self.inner.lock().unwrap();
        if let Some(s) = guard.as_ref() {
            s.sink.stop();
        }
        *guard = None;
        *self.idle_since.lock().unwrap() = Some(Instant::now());
        Ok(())
    }

    /// See `seek_sink`: never waits for the network.
    fn seek(&self, position: Duration) -> Result<(), DomainError> {
        let Some((sink, path)) = self
            .inner
            .lock()
            .unwrap()
            .as_ref()
            .map(|s| (s.sink.clone(), s.path.clone()))
        else {
            return Ok(());
        };
        self.seek_sink(&sink, &path, position)?;
        self.watch.lock().unwrap().reset();
        Ok(())
    }

    fn received_share(&self) -> Option<f64> {
        let path = self.inner.lock().unwrap().as_ref()?.path.clone();
        self.stream_cache.as_ref()?.received_share(&path)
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

    fn heal(&self) {
        let (pos, path) = {
            let guard = self.inner.lock().unwrap();
            match guard.as_ref() {
                Some(s) if !s.sink.is_paused() && !s.sink.empty() => {
                    (s.sink.get_pos(), s.path.clone())
                }
                _ => {
                    self.watch.lock().unwrap().reset();
                    return;
                }
            }
        };
        let waiting = self
            .stream_cache
            .as_ref()
            .is_some_and(|c| c.is_growing(&path));
        let stalled =
            self.watch
                .lock()
                .unwrap()
                .observe_unless_waiting(pos, Instant::now(), waiting);
        if stalled {
            eprintln!("sortie audio bloquée : réouverture");
            self.restart_on_new_output(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_still_downloading_never_stalls() {
        let mut w = StallWatch::default();
        let t = Instant::now();
        let pos = Duration::from_secs(7);
        assert!(!w.observe_unless_waiting(pos, t, false));
        // Playback caught up with the download: the decoder waits for bytes.
        for s in 1..10u64 {
            assert!(!w.observe_unless_waiting(pos, t + Duration::from_secs(s), true));
        }
        // Download done: a frozen position counts again, from now on.
        let done = t + Duration::from_secs(10);
        assert!(!w.observe_unless_waiting(pos, done, false));
        assert!(!w.observe_unless_waiting(pos, done + Duration::from_millis(1900), false));
        assert!(w.observe_unless_waiting(pos, done + STALL, false));
    }

    #[test]
    fn moving_position_never_stalls() {
        let mut w = StallWatch::default();
        let t = Instant::now();
        for i in 0..10u64 {
            let pos = Duration::from_millis(250 * i);
            assert!(!w.observe(pos, t + Duration::from_millis(250 * i)));
        }
    }

    #[test]
    fn frozen_position_stalls_after_two_seconds_then_starts_over() {
        let mut w = StallWatch::default();
        let t = Instant::now();
        let pos = Duration::from_secs(42);
        assert!(!w.observe(pos, t));
        assert!(!w.observe(pos, t + Duration::from_millis(1900)));
        assert!(w.observe(pos, t + Duration::from_millis(2000)));
        // Starts over: a single sighting is not a stall.
        assert!(!w.observe(pos, t + Duration::from_millis(2100)));
    }

    #[test]
    fn reset_forgets_the_frozen_position() {
        let mut w = StallWatch::default();
        let t = Instant::now();
        let pos = Duration::from_secs(1);
        w.observe(pos, t);
        w.reset();
        assert!(!w.observe(pos, t + Duration::from_secs(5)));
    }
}
