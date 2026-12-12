//! Receiver side of the hub: pairing requests, received tracks (downloaded,
//! then played as the player's external track) and the remote's commands.

use std::cell::RefCell;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Weak;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{RecvTimeoutError, SyncSender, sync_channel};
use std::time::{Duration, Instant};

use application::ports::cast_port::CastReceiverPort;
use application::usecases::player_usecase::PlayerUseCase;
use domain::entities::cast::{
    CastControl, CastMedia, CastState, CastStatus, ControlAction, PairReply, PairRequest,
};
use domain::entities::player_state::PlaybackStatus;
use domain::entities::track::Track;
use ring::rand::{SecureRandom, SystemRandom};

use super::{Inner, lock};
use crate::platform;
use crate::state::Msg;

/// How long a pairing request waits for the user's answer.
const PAIR_TIMEOUT: Duration = Duration::from_secs(60);
/// How often the end of a received track is looked for.
const SWEEP_PERIOD: Duration = Duration::from_millis(500);
/// Largest file accepted from a sender.
const MAX_DOWNLOAD: u64 = 1 << 30;

/// A pairing request waiting for the user (the « Accepter « <nom> » ? » sheet).
pub struct PairAsk {
    pub id: String,
    pub name: String,
    pub(crate) reply: SyncSender<bool>,
}

impl PairAsk {
    /// Answers the sender (it waits at most 60 s).
    pub fn answer(self, accept: bool) {
        let _ = self.reply.send(accept);
    }
}

/// What this device receives.
pub(crate) struct Receiving {
    /// The device casting here: the only one whose commands count.
    sender_id: String,
    url: String,
    /// Where to start; a seek during the download moves it.
    start_ms: u64,
    /// Play or pause once loaded; follows play/pause during the download.
    playing: bool,
    /// Volume asked for during the download.
    volume: Option<f32>,
    /// Being downloaded: not playing yet.
    loading: bool,
    error: Option<String>,
    last_seen: Instant,
    generation: u64,
    /// The next track, fetched ahead: its URL and file.
    next: Option<(String, PathBuf)>,
}

thread_local! {
    /// Id and name of the sender whose token the current request carries
    /// (the server checks the token then serves the request on the same
    /// thread).
    static SENDER: RefCell<Option<(String, String)>> = const { RefCell::new(None) };
}

fn random_token() -> String {
    let mut raw = [0u8; 16];
    if SystemRandom::new().fill(&mut raw).is_err() {
        // Never a predictable token: the pairing fails instead.
        return String::new();
    }
    raw.iter().map(|b| format!("{b:02x}")).collect()
}

impl CastReceiverPort for Inner {
    fn pair(&self, req: PairRequest) -> Result<PairReply, String> {
        if !platform::is_foreground() {
            return Err("Ouvre listeningUnicorns sur cet appareil pour accepter".into());
        }
        let (reply, answer) = sync_channel(1);
        self.send(Msg::PairAsked {
            id: req.id.clone(),
            name: req.name.clone(),
            reply,
        });
        let accepted = match answer.recv_timeout(PAIR_TIMEOUT) {
            Ok(a) => a,
            Err(RecvTimeoutError::Timeout) => {
                self.send(Msg::PairClosed(req.id.clone()));
                return Err(format!("Pas de réponse sur {}", self.me.name));
            }
            Err(RecvTimeoutError::Disconnected) => false,
        };
        if !accepted {
            return Err(format!("Refusé sur {}", self.me.name));
        }
        let token = random_token();
        if token.is_empty() {
            return Err("jeton impossible à créer".into());
        }
        let mut t = lock(&self.trusted);
        t.insert(req.id, req.name, token.clone());
        if let Err(e) = t.save() {
            eprintln!("Appareils autorisés non enregistrés : {e}");
        }
        Ok(PairReply { token })
    }

    fn authorized(&self, token: &str) -> bool {
        let sender = lock(&self.trusted)
            .list()
            .into_iter()
            .find(|d| !d.token.is_empty() && d.token == token)
            .map(|d| (d.id, d.name));
        let ok = sender.is_some();
        SENDER.with(|s| *s.borrow_mut() = sender);
        ok
    }

    fn cast(&self, media: CastMedia) -> Result<(), String> {
        let (sender_id, sender) = SENDER.with(|s| s.borrow().clone()).unwrap_or_default();
        let foreground = platform::is_foreground();
        if !foreground {
            let playing = lock(self.ctx.player).get_state().status == PlaybackStatus::Playing;
            let receiving = lock(&self.receiving)
                .as_ref()
                .is_some_and(|r| r.sender_id == sender_id);
            if cast_refused(foreground, playing, receiving) {
                return Err(format!("Ouvre listeningUnicorns sur {}", self.me.name));
            }
        }
        let generation = self.receive_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let prefetched = {
            let mut r = lock(&self.receiving);
            let next = r.as_mut().and_then(|r| r.next.take());
            *r = Some(Receiving {
                sender_id,
                url: media.url.clone(),
                start_ms: media.position_ms,
                playing: media.playing,
                volume: None,
                loading: true,
                error: None,
                last_seen: Instant::now(),
                generation,
                next: None,
            });
            next.filter(|(url, path)| *url == media.url && path.is_file())
                .map(|(_, path)| path)
        };
        // A pointer to the hub, not the hub: the download may outlive it.
        let me = self.weak_self();
        std::thread::spawn(move || {
            if let Some(inner) = me.upgrade() {
                inner.receive(media, sender, generation, prefetched);
            }
        });
        Ok(())
    }

    fn control(&self, c: CastControl) {
        let sender_id = SENDER.with(|s| s.borrow().as_ref().map(|(id, _)| id.clone()));
        {
            let mut r = lock(&self.receiving);
            // Nothing received, or cast by another device: not its business.
            let Some(r) = r
                .as_mut()
                .filter(|r| Some(&r.sender_id) == sender_id.as_ref())
            else {
                return;
            };
            r.last_seen = Instant::now();
            // Still downloading: kept for when the track starts.
            if r.loading && c.action != ControlAction::Stop {
                match c.action {
                    ControlAction::Play => r.playing = true,
                    ControlAction::Pause => r.playing = false,
                    ControlAction::Seek => r.start_ms = seek_ms(c.value),
                    ControlAction::Volume => r.volume = Some(volume(c.value)),
                    ControlAction::Stop => {}
                }
                return;
            }
        }
        if c.action == ControlAction::Stop {
            self.stop_receiving();
            return;
        }
        let mut p = lock(self.ctx.player);
        if p.external().is_none() {
            return;
        }
        let status = p.get_state().status;
        let _ = match c.action {
            ControlAction::Play if status != PlaybackStatus::Playing => p.toggle_play_pause(),
            ControlAction::Pause if status == PlaybackStatus::Playing => p.toggle_play_pause(),
            ControlAction::Seek => p.seek(Duration::from_millis(seek_ms(c.value))),
            ControlAction::Volume => {
                set_volume(&mut p, volume(c.value));
                Ok(())
            }
            _ => Ok(()),
        };
    }

    fn status(&self) -> CastStatus {
        let current = {
            let mut r = lock(&self.receiving);
            r.as_mut().map(|r| {
                r.last_seen = Instant::now();
                (r.url.clone(), r.loading, r.error.clone(), r.start_ms)
            })
        };
        let mut p = lock(self.ctx.player);
        let volume = platform::system_volume().unwrap_or(p.get_state().volume);
        let Some((url, loading, error, start_ms)) = current else {
            return CastStatus {
                state: CastState::Stopped,
                position_ms: 0,
                volume,
                track_url: None,
                error: None,
            };
        };
        let (state, position_ms) = if error.is_some() {
            (CastState::Error, 0)
        } else if loading {
            (CastState::Loading, start_ms)
        } else {
            p.tick();
            let s = p.get_state();
            let state = match (p.external().is_some(), s.status) {
                (false, _) => CastState::Stopped,
                (true, PlaybackStatus::Playing) => CastState::Playing,
                (true, PlaybackStatus::Paused) => CastState::Paused,
                (true, PlaybackStatus::Stopped) => CastState::Ended,
            };
            (state, s.position.as_millis() as u64)
        };
        CastStatus {
            state,
            position_ms,
            volume,
            track_url: Some(url),
            error,
        }
    }
}

impl Inner {
    fn weak_self(&self) -> Weak<Inner> {
        self.this.clone()
    }

    /// Downloads the track (unless fetched ahead) and plays it.
    fn receive(&self, media: CastMedia, sender: String, generation: u64, file: Option<PathBuf>) {
        let fetched = match file {
            Some(path) => Ok(path),
            None => download(&media.url, &self.cache),
        };
        let path = match fetched {
            Ok(path) => path,
            Err(e) => {
                if let Some(r) = lock(&self.receiving)
                    .as_mut()
                    .filter(|r| r.generation == generation)
                {
                    r.loading = false;
                    r.error = Some(e);
                }
                return;
            }
        };
        let mut track = Track::new(media.title, media.artist, media.album, path.clone());
        if media.duration_ms > 0 {
            track.duration = Some(Duration::from_millis(media.duration_ms));
        }
        let played = {
            let mut p = lock(self.ctx.player);
            // What the sender asked for during the download; from here on its
            // commands wait for the player and act on it directly.
            let wanted = {
                let mut r = lock(&self.receiving);
                r.as_mut().filter(|r| r.generation == generation).map(|r| {
                    r.loading = false;
                    (r.start_ms, r.playing, r.volume)
                })
            };
            // A newer cast came meanwhile: this one is dropped.
            let Some((start_ms, playing, volume)) = wanted else {
                drop(p);
                let _ = fs::remove_file(&path);
                return;
            };
            let played = p.play_external(track, Duration::from_millis(start_ms), playing);
            if let Some(v) = volume {
                set_volume(&mut p, v);
            }
            played
        };
        if let Err(e) = played {
            if let Some(r) = lock(&self.receiving)
                .as_mut()
                .filter(|r| r.generation == generation)
            {
                r.error = Some(e.to_string());
            }
            return;
        }
        self.clean_cache(&[path]);
        self.send(Msg::Receiving(sender));
        if let Some(next) = media.next_url
            && let Ok(file) = download(&next, &self.cache)
        {
            let mut r = lock(&self.receiving);
            match r.as_mut().filter(|r| r.generation == generation) {
                Some(r) => r.next = Some((next, file)),
                None => {
                    let _ = fs::remove_file(file);
                }
            }
        }
    }

    /// Ends what is received: the external track stops, the cache empties.
    pub(super) fn stop_receiving(&self) {
        let had = lock(&self.receiving).take().is_some();
        self.receive_gen.fetch_add(1, Ordering::SeqCst);
        lock(self.ctx.player).end_external();
        self.clean_cache(&[]);
        if had {
            self.send(Msg::ReceivingEnded);
        }
    }

    /// The received track ended and the sender went quiet, or the user played
    /// something else: the cast is over.
    fn sweep(&self) {
        let (generation, last_seen) = match lock(&self.receiving).as_ref() {
            Some(r) if !r.loading && r.error.is_none() => (r.generation, r.last_seen),
            Some(r) if r.error.is_some() && r.last_seen.elapsed() >= self.idle => {
                (r.generation, r.last_seen)
            }
            _ => return,
        };
        let over = {
            let mut p = lock(self.ctx.player);
            p.tick();
            match p.external() {
                None => true,
                // Over or paused, and the sender went quiet; or the sender
                // is gone altogether (it asks for the status every second).
                Some(_)
                    if last_seen.elapsed() >= self.gone
                        || (p.get_state().status != PlaybackStatus::Playing
                            && last_seen.elapsed() >= self.idle) =>
                {
                    p.end_external();
                    true
                }
                Some(_) => false,
            }
        };
        if !over {
            return;
        }
        let ended = {
            let mut r = lock(&self.receiving);
            if r.as_ref().is_some_and(|r| r.generation == generation) {
                *r = None;
                true
            } else {
                false
            }
        };
        if ended {
            self.clean_cache(&[]);
            self.send(Msg::ReceivingEnded);
        }
    }

    /// Removes the downloaded files, except `keep` and the track fetched ahead.
    fn clean_cache(&self, keep: &[PathBuf]) {
        let next = lock(&self.receiving)
            .as_ref()
            .and_then(|r| r.next.as_ref().map(|(_, p)| p.clone()));
        let Ok(entries) = fs::read_dir(&self.cache) else {
            return;
        };
        for e in entries.flatten() {
            let path = e.path();
            if path.is_file() && !keep.contains(&path) && next.as_ref() != Some(&path) {
                let _ = fs::remove_file(path);
            }
        }
    }
}

/// Android: a cast arriving in the background could not start the playback
/// service (the system refuses it then), so only an app already playing, or
/// receiving from this sender, takes one there. On screen: always.
fn cast_refused(foreground: bool, playing: bool, receiving: bool) -> bool {
    !foreground && !playing && !receiving
}

/// `/control` seek value: milliseconds.
fn seek_ms(value: Option<f64>) -> u64 {
    value.unwrap_or(0.0).max(0.0) as u64
}

/// `/control` volume value: 0 to 1.
fn volume(value: Option<f64>) -> f32 {
    value.unwrap_or(1.0).clamp(0.0, 1.0) as f32
}

/// The volume the sender asks for: the system media volume on Android (the
/// player stays at full volume there), else the player's.
fn set_volume(p: &mut PlayerUseCase, v: f32) {
    if !platform::set_system_volume(v) {
        let _ = p.set_volume(v);
    }
}

/// Looks for the end of the received tracks while the hub lives.
pub(super) fn spawn_janitor(hub: Weak<Inner>) {
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(SWEEP_PERIOD);
            match hub.upgrade() {
                Some(inner) => {
                    inner.sweep();
                    inner.sweep_cast();
                }
                None => return,
            }
        }
    });
}

/// Fetches `url` into `dir`; the extension follows the announced type.
fn download(url: &str, dir: &Path) -> Result<PathBuf, String> {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err("adresse du morceau invalide".into());
    }
    let resp = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(5))
        .timeout_read(Duration::from_secs(30))
        .build()
        .get(url)
        .call()
        .map_err(|e| match e {
            // Never the URL: it carries the media's secret token.
            ureq::Error::Status(code, _) => format!("téléchargement impossible (HTTP {code})"),
            ureq::Error::Transport(t) => format!("téléchargement impossible ({:?})", t.kind()),
        })?;
    let ext = match resp.content_type() {
        "audio/mpeg" => "mp3",
        "audio/flac" => "flac",
        "audio/ogg" => "ogg",
        "audio/mp4" => "m4a",
        "audio/wav" | "audio/x-wav" => "wav",
        _ => "bin",
    };
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    static N: AtomicU64 = AtomicU64::new(0);
    let path = dir.join(format!(
        "cast-{}-{}.{ext}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let written = File::create(&path).and_then(|mut f| {
        let n = io::copy(&mut resp.into_reader().take(MAX_DOWNLOAD + 1), &mut f)?;
        if n > MAX_DOWNLOAD {
            return Err(io::Error::other("fichier trop gros"));
        }
        Ok(())
    });
    if let Err(e) = written {
        let _ = fs::remove_file(&path);
        return Err(format!("téléchargement impossible ({:?})", e.kind()));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::cast_refused;

    #[test]
    fn cast_in_the_background_needs_playback_already_running() {
        assert!(!cast_refused(true, false, false), "on screen: always");
        assert!(
            cast_refused(false, false, false),
            "nothing keeps the app up"
        );
        assert!(!cast_refused(false, true, false), "already playing");
        assert!(
            !cast_refused(false, false, true),
            "the next track of a reception"
        );
    }
}
