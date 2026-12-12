//! Cast between listeningUnicorns devices: the hub that ties the server,
//! the discovery, the pairings and the player together.
//!
//! Sender side (here): `cast_to` pairs if needed, then moves playback onto a
//! [`RemoteAudio`] behind the player's [`SwitchableAudio`]; `cast_back` and
//! the remote's failures bring it back to the local output.
//! Receiver side: see [`receiver`].

mod receiver;

use std::collections::HashSet;
use std::fs;
use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard, RwLock, Weak};
use std::thread::JoinHandle;
use std::time::Duration;

use application::cast::{MediaPublisher, RemoteAudio, RemoteEvent, SwitchableAudio, TrackInfo};
use application::ports::audio_port::AudioPort;
use application::ports::cast_port::CastReceiverPort;
use application::usecases::player_usecase::PlayerUseCase;
use domain::entities::cast::{CAST_PROTO, CastDevice, DeviceKind, PairRequest};
use domain::entities::player_state::PlaybackStatus;
use domain::entities::track::{Track, TrackId};
use domain::errors::DomainError;
use domain::repositories::track_repository::TrackRepository;
use infrastructure::cast::client::{self, HttpCastClient};
use infrastructure::cast::discovery::Discovery;
use infrastructure::cast::server::{CastServer, MediaShare};
use infrastructure::persistence::cast_store::{DeviceIdentity, TrustStore, TrustedDevice};

use crate::platform;
use crate::state::{Msg, services};

pub use receiver::PairAsk;

/// Devices allowed to cast to this one.
const TRUSTED_FILE: &str = "cast-trusted.json";
/// Tokens this device holds for the devices it casts to.
const PAIRED_FILE: &str = "cast-paired.json";
/// Downloads of the receiver (emptied when the cast ends).
const CACHE_DIR: &str = "cast-cache";
/// Covers shared with the receivers, inside the cache.
const COVERS_DIR: &str = "covers";

/// The toast shown when a queued title cannot be cast.
pub fn skipped_message(title: &str) -> String {
    format!("{title} n'est pas sur cet appareil : sauté")
}

/// What the hub drives: the player, its output and the library.
pub struct CastContext {
    pub player: &'static Mutex<PlayerUseCase>,
    pub audio: Arc<SwitchableAudio>,
    pub tracks: Arc<RwLock<dyn TrackRepository>>,
    /// The embedded picture of a file, if it has one (shared with the receiver).
    pub cover: CoverSource,
}

/// Looks up the embedded picture of an audio file.
pub type CoverSource = Arc<dyn Fn(&Path) -> Option<Vec<u8>> + Send + Sync>;

pub struct CastOptions {
    /// Announce and browse with mDNS (off in tests).
    pub discovery: bool,
    /// Address the receivers fetch the media from (`None`: this device's LAN
    /// address).
    pub host: Option<String>,
    /// How long the receiver waits, once the track is over, for news of the
    /// sender before it ends the cast.
    pub idle: Duration,
    /// How long the receiver keeps playing without news of the sender, which
    /// asks for the status every second: past it, the sender is gone (app
    /// closed, phone off, out of Wi-Fi) and the reception ends.
    pub gone: Duration,
    /// The name given to `start_with` comes from the system: it replaces
    /// the saved one if it changed. A stand-in only names a new identity.
    pub real_name: bool,
}

impl Default for CastOptions {
    fn default() -> Self {
        CastOptions {
            discovery: true,
            host: None,
            idle: Duration::from_secs(30),
            gone: Duration::from_secs(10),
            real_name: true,
        }
    }
}

/// Cast state of the app; dropping it stops the server and the discovery.
pub struct CastHub {
    inner: Arc<Inner>,
    server: CastServer,
    discovery: Option<Discovery>,
}

/// The cast in progress from this device.
struct Casting {
    id: u64,
    device: CastDevice,
    out: Arc<CastOutput>,
    /// The files shared for this cast only.
    publisher: Arc<SharePublisher>,
}

pub(crate) struct Inner {
    /// This hub, for the threads it starts.
    this: Weak<Inner>,
    me: DeviceIdentity,
    tx: Mutex<Sender<Msg>>,
    ctx: CastContext,
    idle: Duration,
    gone: Duration,
    cache: PathBuf,
    /// The files this device's server shares (each cast its own).
    media: MediaShare,
    /// Address the receivers fetch the media from, if imposed.
    host: Option<String>,
    port: AtomicU16,
    info: Arc<LibraryInfo>,
    trusted: Mutex<TrustStore>,
    paired: Mutex<TrustStore>,
    casting: Mutex<Option<Casting>>,
    next_cast: AtomicU64,
    receiving: Mutex<Option<receiver::Receiving>>,
    receive_gen: AtomicU64,
    /// Bumped by each `cast_to` and `cast_back`: a cast still pairing whose
    /// ticket is no longer the last one is dropped.
    cast_gen: AtomicU64,
    /// The `stop` sent by `cast_back`: a new cast waits for it, so that it
    /// cannot end the new reception.
    stopping: Mutex<Option<JoinHandle<()>>>,
}

fn lock<T: ?Sized>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl CastHub {
    /// The app's hub, on the installed services. `None` when the server
    /// cannot listen.
    pub(crate) fn start(config_dir: &Path, tx: Sender<Msg>) -> Option<CastHub> {
        let s = services();
        let ctx = CastContext {
            player: &s.player,
            audio: s.audio.clone(),
            tracks: s.repository.clone(),
            cover: Arc::new(|path| {
                services()
                    .library
                    .artwork(&TrackId::from_path(path))
                    .ok()
                    .flatten()
                    .map(|a| a.data)
            }),
        };
        // Android: multicast (mDNS) reaches the app only under a lock.
        platform::set_multicast(true);
        let real = platform::real_device_name();
        let name = real.clone().unwrap_or_else(platform::device_name);
        let opts = CastOptions {
            real_name: real.is_some(),
            ..CastOptions::default()
        };
        let hub = Self::start_with(config_dir, &name, tx, ctx, opts);
        if hub.is_none() {
            platform::set_multicast(false);
        }
        hub
    }

    pub(crate) fn start_with(
        config_dir: &Path,
        default_name: &str,
        tx: Sender<Msg>,
        ctx: CastContext,
        opts: CastOptions,
    ) -> Option<CastHub> {
        let _ = fs::create_dir_all(config_dir);
        let me = DeviceIdentity::load_named(config_dir, default_name, opts.real_name);
        let cache = config_dir.join(CACHE_DIR);
        // Downloads left by a crash.
        let _ = fs::remove_dir_all(&cache);
        let media = MediaShare::new();
        let info = Arc::new(LibraryInfo(ctx.tracks.clone()));
        let inner = Arc::new_cyclic(|this| Inner {
            this: this.clone(),
            me,
            tx: Mutex::new(tx),
            idle: opts.idle,
            gone: opts.gone,
            cache,
            media: media.clone(),
            host: opts.host.clone(),
            port: AtomicU16::new(0),
            info,
            trusted: Mutex::new(TrustStore::load(config_dir.join(TRUSTED_FILE))),
            paired: Mutex::new(TrustStore::load(config_dir.join(PAIRED_FILE))),
            casting: Mutex::new(None),
            next_cast: AtomicU64::new(0),
            receiving: Mutex::new(None),
            receive_gen: AtomicU64::new(0),
            cast_gen: AtomicU64::new(0),
            stopping: Mutex::new(None),
            ctx,
        });
        let port_side: Arc<dyn CastReceiverPort> = inner.clone();
        let server = match CastServer::start(port_side, media) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("Diffusion indisponible : {e}");
                return None;
            }
        };
        inner.port.store(server.port(), Ordering::SeqCst);
        let discovery = if opts.discovery {
            match Discovery::start(&inner.me, server.port()) {
                Ok(d) => Some(d),
                Err(e) => {
                    eprintln!("Découverte indisponible : {e}");
                    None
                }
            }
        } else {
            None
        };
        receiver::spawn_janitor(Arc::downgrade(&inner));
        Some(CastHub {
            inner,
            server,
            discovery,
        })
    }

    pub fn id(&self) -> &str {
        &self.inner.me.id
    }

    pub fn name(&self) -> &str {
        &self.inner.me.name
    }

    pub fn port(&self) -> u16 {
        self.server.port()
    }

    /// The devices found on the network (never this one).
    pub fn devices(&self) -> Vec<CastDevice> {
        self.discovery
            .as_ref()
            .map(Discovery::devices)
            .unwrap_or_default()
    }

    /// Moves playback onto `device`, pairing first if needed. Runs on its own
    /// thread; the outcome comes back as `CastStarted` or `CastFailed`.
    pub fn cast_to(&self, device: CastDevice) {
        let ticket = self.inner.cast_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let inner = self.inner.clone();
        std::thread::spawn(move || inner.cast_to(device, ticket));
    }

    /// Brings playback back to this device, where the remote was; a cast
    /// still waiting for its pairing is dropped.
    pub fn cast_back(&self) {
        self.inner.cast_gen.fetch_add(1, Ordering::SeqCst);
        let Some(c) = lock(&self.inner.casting).take() else {
            return;
        };
        let position = c.out.position();
        let paused = c.out.is_paused();
        self.inner.back_to_local(position, paused);
        let stop = std::thread::spawn(move || {
            let _ = c.out.stop();
            c.out.remote.shutdown();
        });
        *lock(&self.inner.stopping) = Some(stop);
    }

    /// The device being cast to, if any.
    pub fn casting_to(&self) -> Option<CastDevice> {
        lock(&self.inner.casting).as_ref().map(|c| c.device.clone())
    }

    /// The devices allowed to cast to this one.
    pub fn trusted(&self) -> Vec<TrustedDevice> {
        lock(&self.inner.trusted).list()
    }

    /// Withdraws a device's permission to cast here.
    pub fn untrust(&self, id: &str) {
        let mut t = lock(&self.inner.trusted);
        t.remove(id);
        if let Err(e) = t.save() {
            eprintln!("Appareils autorisés non enregistrés : {e}");
        }
    }

    /// Stops what is being received (the « Arrêter » of the banner).
    pub fn stop_receiving(&self) {
        self.inner.stop_receiving();
    }
}

impl Drop for CastHub {
    fn drop(&mut self) {
        if let Some(d) = self.discovery.take() {
            d.stop();
            platform::set_multicast(false);
        }
        if let Some(c) = lock(&self.inner.casting).take() {
            c.out.remote.shutdown();
        }
    }
}

impl Inner {
    fn send(&self, msg: Msg) {
        let _ = lock(&self.tx).send(msg);
        platform::wake();
    }

    fn cast_to(self: &Arc<Self>, device: CastDevice, ticket: u64) {
        let stopping = lock(&self.stopping).take();
        if let Some(stop) = stopping {
            let _ = stop.join();
        }
        if device.kind == DeviceKind::Chromecast {
            // Provisional until the Chromecast path lands.
            self.send(Msg::CastFailed(format!(
                "Diffusion sur {} impossible : bientôt disponible",
                device.name
            )));
            return;
        }
        if device.proto != CAST_PROTO {
            self.send(Msg::CastFailed(format!(
                "{} : mise à jour nécessaire",
                device.name
            )));
            return;
        }
        // A stale token (the receiver withdrew it) gets one new pairing.
        for attempt in 0..2 {
            let token = match self.token_for(&device) {
                Ok(t) => t,
                Err(e) => {
                    self.send(Msg::CastFailed(e));
                    return;
                }
            };
            // « Cet appareil » or another device chosen meanwhile.
            if self.cast_gen.load(Ordering::SeqCst) != ticket {
                return;
            }
            match self.switch_to(&device, token) {
                Ok(()) => {
                    self.send(Msg::CastStarted(device.name.clone()));
                    return;
                }
                Err(e) if attempt == 0 && e.contains("unauthorized") => {
                    let mut p = lock(&self.paired);
                    p.remove(&device.id);
                    let _ = p.save();
                }
                Err(e) => {
                    self.send(Msg::CastFailed(format!(
                        "Diffusion sur {} impossible : {e}",
                        device.name
                    )));
                    return;
                }
            }
        }
    }

    /// The token held for `device`, pairing (and waiting for the answer) if
    /// there is none.
    fn token_for(&self, device: &CastDevice) -> Result<String, String> {
        if let Some(d) = lock(&self.paired).get(&device.id) {
            return Ok(d.token.clone());
        }
        self.send(Msg::CastWaiting {
            id: device.id.clone(),
            name: device.name.clone(),
        });
        let me = PairRequest {
            id: self.me.id.clone(),
            name: self.me.name.clone(),
        };
        let token = client::pair(device, me)?;
        let mut p = lock(&self.paired);
        p.insert(device.id.clone(), device.name.clone(), token.clone());
        if let Err(e) = p.save() {
            eprintln!("Appareils appairés non enregistrés : {e}");
        }
        Ok(token)
    }

    /// Pauses the current output, starts the track on `device` where it was,
    /// then makes the remote the player's output.
    fn switch_to(self: &Arc<Self>, device: &CastDevice, token: String) -> Result<(), String> {
        let id = self.next_cast.fetch_add(1, Ordering::SeqCst) + 1;
        let publisher = Arc::new(SharePublisher {
            media: self.media.clone(),
            host: self
                .host
                .clone()
                .unwrap_or_else(|| local_ip_towards(&device.host, device.port).to_string()),
            port: self.port.load(Ordering::SeqCst),
            cover: self.ctx.cover.clone(),
            covers: self.cache.join(COVERS_DIR),
            cast_id: id,
            next_file: AtomicU64::new(0),
            shared: Mutex::new(Vec::new()),
        });
        let weak: Weak<Inner> = Arc::downgrade(self);
        let remote = RemoteAudio::new(
            Arc::new(HttpCastClient::new(device, token)),
            publisher.clone(),
            self.info.clone(),
            Box::new(move |e| {
                if let Some(inner) = weak.upgrade() {
                    // Not on the polling thread: going back locks the player.
                    std::thread::spawn(move || inner.on_remote_event(id, e));
                }
            }),
        );
        let weak: Weak<Inner> = Arc::downgrade(self);
        let out = Arc::new(CastOutput {
            remote,
            info: self.info.clone(),
            skipped: AtomicBool::new(false),
            skipped_paths: Mutex::new(HashSet::new()),
            notify: Box::new(move |event| {
                let Some(inner) = weak.upgrade() else { return };
                match event {
                    OutputEvent::Skipped(title) => inner.send(Msg::CastSkipped(title)),
                    // Called under the player's lock: going back locks it.
                    OutputEvent::Stuck => {
                        std::thread::spawn(move || inner.on_stuck(id));
                    }
                }
            }),
        });
        let audio = &self.ctx.audio;
        let (path, position, playing) = {
            let p = lock(self.ctx.player);
            let status = p.get_state().status;
            let path = (status != PlaybackStatus::Stopped)
                .then(|| p.current_track().map(|t| t.path))
                .flatten();
            (path, audio.position(), status == PlaybackStatus::Playing)
        };
        let _ = audio.pause();
        if let Some(path) = &path {
            let started = out
                .play(path, position)
                .and_then(|()| if playing { Ok(()) } else { out.pause() });
            if let Err(e) = started {
                out.remote.shutdown();
                if playing {
                    let _ = audio.resume();
                }
                return Err(e.to_string());
            }
        }
        let previous = {
            let _p = lock(self.ctx.player);
            audio.set_output(out.clone());
            lock(&self.casting).replace(Casting {
                id,
                device: device.clone(),
                out,
                publisher,
            })
        };
        // Casting elsewhere before: that device stops (its files only are
        // no longer shared).
        if let Some(old) = previous {
            let _ = old.out.stop();
            old.out.remote.shutdown();
        }
        Ok(())
    }

    /// The remote is gone, taken, stopped or failed: back here, paused.
    /// Paused or resumed there: the player here shows it.
    fn on_remote_event(&self, id: u64, event: RemoteEvent) {
        if matches!(event, RemoteEvent::Paused | RemoteEvent::Resumed) {
            self.follow_remote(id);
            return;
        }
        if event == RemoteEvent::Volume {
            return;
        }
        let c = {
            let mut g = lock(&self.casting);
            match g.as_ref() {
                Some(c) if c.id == id => g.take(),
                _ => None,
            }
        };
        let Some(c) = c else { return };
        c.out.remote.shutdown();
        c.publisher.clear();
        self.back_to_local(c.out.position(), true);
        let name = c.device.name;
        self.send(match event {
            RemoteEvent::Lost => Msg::CastLost(name),
            RemoteEvent::TakenOver => Msg::CastTakenOver(name),
            RemoteEvent::Stopped => Msg::CastStopped(format!("{name} a arrêté la lecture")),
            RemoteEvent::Failed
            | RemoteEvent::Refused
            | RemoteEvent::Paused
            | RemoteEvent::Resumed
            | RemoteEvent::Volume => Msg::CastStopped(format!("{name} n'a pas pu lire le morceau")),
        });
    }

    /// The player here follows a pause or a resume made on the remote
    /// (the notification and the widget with it).
    fn follow_remote(&self, id: u64) {
        {
            let mut p = lock(self.ctx.player);
            if lock(&self.casting).as_ref().is_some_and(|c| c.id == id) {
                p.follow_output();
            }
        }
        platform::wake();
    }

    /// Only missing files are left to cast: the remote stops, and this device
    /// takes over, paused (the current file is not here to play).
    fn on_stuck(&self, id: u64) {
        let c = {
            let mut g = lock(&self.casting);
            match g.as_ref() {
                Some(c) if c.id == id => g.take(),
                _ => None,
            }
        };
        let Some(c) = c else { return };
        let _ = c.out.stop();
        c.out.remote.shutdown();
        {
            let audio = &self.ctx.audio;
            let mut p = lock(self.ctx.player);
            audio.set_output(audio.local());
            restore_local_volume(&mut p);
            if p.get_state().status == PlaybackStatus::Playing {
                let _ = p.toggle_play_pause();
            }
        }
        self.send(Msg::CastStopped(format!(
            "Diffusion sur {} arrêtée : les titres à suivre ne sont pas sur cet appareil",
            c.device.name
        )));
    }

    /// Makes the local output the player's again and plays the current track
    /// from `position`, paused if asked or if the player was.
    fn back_to_local(&self, position: Duration, paused: bool) {
        let audio = &self.ctx.audio;
        let local = audio.local();
        let mut p = lock(self.ctx.player);
        audio.set_output(local.clone());
        restore_local_volume(&mut p);
        let status = p.get_state().status;
        if status == PlaybackStatus::Stopped {
            return;
        }
        let Some(track) = p.current_track() else {
            return;
        };
        if let Err(e) = local.play(&track.path, position) {
            eprintln!("Reprise locale impossible : {e}");
            return;
        }
        if paused && status == PlaybackStatus::Playing {
            let _ = p.toggle_play_pause();
        } else if paused || status == PlaybackStatus::Paused {
            let _ = local.pause();
        }
        p.tick();
    }
}

// ── Sender helpers ───────────────────────────────────────────────────────────

/// The local output's gain once back here: full on Android (the system
/// volume attenuates there), else the player's volume, maybe changed on
/// the remote meanwhile.
fn restore_local_volume(p: &mut PlayerUseCase) {
    let v = if cfg!(target_os = "android") {
        1.0
    } else {
        p.get_state().volume
    };
    let _ = p.set_volume(v);
}

/// The remote output as the player sees it: a title whose file is missing
/// here is skipped (with a message) instead of stopping playback.
struct CastOutput {
    remote: Arc<RemoteAudio>,
    info: Arc<LibraryInfo>,
    /// The last `play` was skipped: the track counts as finished, so the
    /// player's next tick moves on.
    skipped: AtomicBool,
    /// Files skipped since the last track that played: one asked again
    /// means the queue loops over missing files only.
    skipped_paths: Mutex<HashSet<PathBuf>>,
    notify: Box<dyn Fn(OutputEvent) + Send + Sync>,
}

enum OutputEvent {
    /// This title is not on this device: skipped.
    Skipped(String),
    /// Only missing files are left to play: the cast cannot go on.
    Stuck,
}

impl AudioPort for CastOutput {
    fn play(&self, path: &Path, start: Duration) -> Result<(), DomainError> {
        match self.remote.play(path, start) {
            Err(DomainError::NotFound(e)) => {
                if !lock(&self.skipped_paths).insert(path.to_path_buf()) {
                    // Skipped already (repeat one, or a loop of missing
                    // files): stop here instead of skipping forever.
                    self.skipped.store(false, Ordering::SeqCst);
                    (self.notify)(OutputEvent::Stuck);
                    return Err(DomainError::NotFound(e));
                }
                self.skipped.store(true, Ordering::SeqCst);
                let title = self
                    .info
                    .info(path)
                    .map(|t| t.title)
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| file_stem(path));
                (self.notify)(OutputEvent::Skipped(title));
                Ok(())
            }
            other => {
                self.skipped.store(false, Ordering::SeqCst);
                if other.is_ok() {
                    lock(&self.skipped_paths).clear();
                }
                other
            }
        }
    }
    fn pause(&self) -> Result<(), DomainError> {
        self.remote.pause()
    }
    fn resume(&self) -> Result<(), DomainError> {
        self.remote.resume()
    }
    fn stop(&self) -> Result<(), DomainError> {
        self.skipped.store(false, Ordering::SeqCst);
        self.remote.stop()
    }
    fn seek(&self, position: Duration) -> Result<(), DomainError> {
        self.remote.seek(position)
    }
    fn set_volume(&self, volume: f32) -> Result<(), DomainError> {
        self.remote.set_volume(volume)
    }
    fn position(&self) -> Duration {
        if self.skipped.load(Ordering::SeqCst) {
            return Duration::ZERO;
        }
        self.remote.position()
    }
    fn is_playing(&self) -> bool {
        self.remote.is_playing()
    }
    fn is_paused(&self) -> bool {
        self.remote.is_paused()
    }
    fn is_finished(&self) -> bool {
        self.skipped.load(Ordering::SeqCst) || self.remote.is_finished()
    }
}

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Shares the files of one cast through this device's server. Clearing
/// withdraws this cast's files only: the next cast's stay shared.
pub(crate) struct SharePublisher {
    media: MediaShare,
    /// This device's address as the receiver reaches it.
    host: String,
    port: u16,
    cover: CoverSource,
    /// Where the cover files are written.
    covers: PathBuf,
    /// Tells the cover files of this cast from those of the others.
    cast_id: u64,
    next_file: AtomicU64,
    /// What was shared for this cast: the token and the cover file, if any.
    shared: Mutex<Vec<(String, Option<PathBuf>)>>,
}

impl SharePublisher {
    #[cfg(test)]
    pub(crate) fn new(
        media: MediaShare,
        host: String,
        port: u16,
        cover: CoverSource,
        covers: PathBuf,
    ) -> Self {
        SharePublisher {
            media,
            host,
            port,
            cover,
            covers,
            cast_id: 0,
            next_file: AtomicU64::new(0),
            shared: Mutex::new(Vec::new()),
        }
    }

    fn base(&self) -> String {
        let port = self.port;
        if self.host.contains(':') {
            format!("http://[{}]:{port}", self.host)
        } else {
            format!("http://{}:{port}", self.host)
        }
    }

    /// Writes the picture of `path` to a file of its own, if it has one.
    fn write_cover(&self, path: &Path) -> Option<PathBuf> {
        let data = (self.cover)(path)?;
        // The extension tells the server the Content-Type; unknown bytes: no cover.
        let ext = image_extension(&data)?;
        fs::create_dir_all(&self.covers).ok()?;
        let n = self.next_file.fetch_add(1, Ordering::SeqCst);
        let file = self.covers.join(format!("{}-{n}.{ext}", self.cast_id));
        fs::write(&file, data).ok()?;
        Some(file)
    }
}

impl MediaPublisher for SharePublisher {
    fn publish(&self, path: &Path) -> Option<(String, Option<String>)> {
        if !path.is_file() {
            return None;
        }
        let cover = self.write_cover(path);
        let token = self.media.share(path.to_path_buf(), cover.clone());
        let base = self.base();
        let url = format!("{base}/media/{token}");
        let cover_url = cover.is_some().then(|| format!("{base}/cover/{token}"));
        lock(&self.shared).push((token, cover));
        Some((url, cover_url))
    }

    fn clear(&self) {
        for (token, cover) in lock(&self.shared).drain(..) {
            self.media.remove(&token);
            if let Some(file) = cover {
                let _ = fs::remove_file(file);
            }
        }
    }
}

/// The file extension of an image, from its first bytes.
fn image_extension(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(&[0xFF, 0xD8]) {
        Some("jpg")
    } else if data.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
        Some("png")
    } else if data.len() >= 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        Some("webp")
    } else {
        None
    }
}

/// Title, artist… of a file, from the library.
struct LibraryInfo(Arc<RwLock<dyn TrackRepository>>);

impl TrackInfo for LibraryInfo {
    fn info(&self, path: &Path) -> Option<Track> {
        self.0
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .find_by_id(&TrackId::from_path(path))
            .ok()
            .flatten()
    }
}

/// This device's address as `host` reaches it: the source address of the
/// route to it (no packet is sent), right under a VPN or on a Wi-Fi without
/// internet; loopback when there is none.
fn local_ip_towards(host: &str, port: u16) -> IpAddr {
    let v6 = host.parse::<IpAddr>().is_ok_and(|ip| ip.is_ipv6());
    let any = if v6 { "[::]:0" } else { "0.0.0.0:0" };
    UdpSocket::bind(any)
        .and_then(|s| {
            s.connect((host, port))?;
            s.local_addr()
        })
        .map(|a| a.ip())
        .ok()
        .filter(|ip| !ip.is_unspecified())
        .unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_host_is_the_address_the_receiver_is_reached_from() {
        assert_eq!(
            local_ip_towards("127.0.0.1", 4242),
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        );
        // IPv6 where the machine has it.
        if UdpSocket::bind("[::1]:0").is_ok() {
            assert_eq!(
                local_ip_towards("::1", 4242),
                "::1".parse::<IpAddr>().unwrap()
            );
        }
    }
}
