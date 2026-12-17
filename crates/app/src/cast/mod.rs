//! Cast to other listeningUnicorns devices and to Chromecasts: the hub that
//! ties the server, the discovery, the pairings and the player together.
//!
//! Sender side (here): `cast_to` pairs if needed (never with a Chromecast),
//! then moves playback onto a [`RemoteAudio`] behind the player's
//! [`SwitchableAudio`]; `cast_back`, the remote's failures, a pause left too
//! long and the app's exit bring it back to the local output.
//! Receiver side: see [`receiver`].

mod receiver;

use std::collections::HashSet;
use std::fs;
use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, RwLock, TryLockError, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use application::cast::{
    MediaPublisher, REFUSED, RemoteAudio, RemoteEvent, SwitchableAudio, TrackInfo, UNSUPPORTED,
    content_type_of,
};
use application::layered_repository::RemoteTracks;
use application::ports::audio_port::AudioPort;
use application::ports::cast_port::{CastClientPort, CastReceiverPort};
use application::usecases::player_usecase::PlayerUseCase;
use domain::entities::cast::{CAST_PROTO, CastDevice, DeviceKind, PairRequest};
use domain::entities::player_state::PlaybackStatus;
use domain::entities::track::{Track, TrackId};
use domain::errors::DomainError;
use domain::repositories::track_repository::TrackRepository;
use infrastructure::cast::chromecast::client::ChromecastClient;
use infrastructure::cast::client::{self, HttpCastClient};
use infrastructure::cast::discovery::Discovery;
use infrastructure::cast::growing::GrowingMedia;
use infrastructure::cast::server::{CastServer, CoverFetch, MediaShare, SharedCover};
use infrastructure::persistence::cast_store::{DeviceIdentity, TrustStore, TrustedDevice};
use infrastructure::remote::stream_cache::cache_key;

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
/// How long a Chromecast has to answer the connection.
const CHROMECAST_CONNECT: Duration = Duration::from_secs(5);

/// The app's hub, for the exit (`stop_on_exit`).
static LIVE: Mutex<Option<Weak<Inner>>> = Mutex::new(None);

/// The app is closing: a cast in progress stops (the remote is told within
/// `budget` at most) and playback comes back here, paused.
pub fn stop_on_exit(budget: Duration) {
    let inner = lock(&LIVE).as_ref().and_then(Weak::upgrade);
    if let Some(inner) = inner {
        inner.stop_now(budget);
    }
}

/// The toast shown when a queued title cannot be cast.
pub fn skipped_message(title: &str) -> String {
    format!("{title} n'est pas sur cet appareil : sauté")
}

/// The toast shown when `device` cannot play a title (format or refusal).
pub fn unsupported_message(title: &str, device: &str) -> String {
    format!("{title} : format non lu par {device} : sauté")
}

/// What the hub drives: the player, its output and the library.
pub struct CastContext {
    pub player: &'static Mutex<PlayerUseCase>,
    pub audio: Arc<SwitchableAudio>,
    pub tracks: Arc<RwLock<dyn TrackRepository>>,
    /// The embedded picture of a file, if it has one (shared with the receiver).
    pub cover: CoverSource,
    /// The streaming cache, whose files the server shares while they still
    /// download (`None`: plain files only).
    pub growing: Option<Arc<dyn GrowingMedia>>,
    /// The server's title a streaming cache file belongs to.
    pub streamed: StreamedLookup,
    /// How to fetch the cover of a server's title when the receiver asks
    /// for it; `None`: no cover known for it.
    pub remote_cover: RemoteCoverSource,
}

/// Looks up the embedded picture of an audio file.
pub type CoverSource = Arc<dyn Fn(&Path) -> Option<Vec<u8>> + Send + Sync>;

/// Finds the server's title whose streaming cache file is `path`.
pub type StreamedLookup = Arc<dyn Fn(&Path) -> Option<Track> + Send + Sync>;

/// How to fetch the cover of a server's title, if one is known for it.
pub type RemoteCoverSource = Arc<dyn Fn(&Track) -> Option<CoverFetch> + Send + Sync>;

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
    /// How long a cast stays paused before it is stopped (the phone keeps
    /// its locks meanwhile).
    pub paused_limit: Duration,
}

impl Default for CastOptions {
    fn default() -> Self {
        CastOptions {
            discovery: true,
            host: None,
            idle: Duration::from_secs(30),
            gone: Duration::from_secs(10),
            real_name: true,
            paused_limit: Duration::from_secs(15 * 60),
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
    /// Since when the remote is paused.
    paused_since: Option<Instant>,
    /// The remote's first volume reading was followed.
    volume_known: bool,
}

pub(crate) struct Inner {
    /// This hub, for the threads it starts.
    this: Weak<Inner>,
    me: DeviceIdentity,
    tx: Mutex<Sender<Msg>>,
    ctx: CastContext,
    idle: Duration,
    gone: Duration,
    paused_limit: Duration,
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
            growing: Some(s.stream_cache.clone()),
            streamed: Arc::new(streamed_track),
            remote_cover: Arc::new(remote_cover),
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
        match &hub {
            Some(h) => *lock(&LIVE) = Some(Arc::downgrade(&h.inner)),
            None => platform::set_multicast(false),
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
        let media = match &ctx.growing {
            Some(g) => MediaShare::with_growing(g.clone()),
            None => MediaShare::new(),
        };
        let info = Arc::new(LibraryInfo {
            tracks: ctx.tracks.clone(),
            streamed: ctx.streamed.clone(),
        });
        let inner = Arc::new_cyclic(|this| Inner {
            this: this.clone(),
            me,
            tx: Mutex::new(tx),
            idle: opts.idle,
            gone: opts.gone,
            paused_limit: opts.paused_limit,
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
        let Some(c) = self.inner.take_casting(|_| true) else {
            return;
        };
        let position = c.out.position();
        let paused = c.out.is_paused();
        self.inner.back_to_local(position, paused);
        self.inner.stop_remote(c);
    }

    /// Ends the cast at once (the app is closing): back here, paused; the
    /// remote's `stop` is waited for `budget` at most.
    pub fn stop_now(&self, budget: Duration) {
        self.inner.stop_now(budget);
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
        if let Some(c) = self.inner.take_casting(|_| true) {
            c.out.remote.shutdown();
        }
    }
}

impl Inner {
    /// Takes the cast in progress if `which` says so; the platform is told
    /// it ended under the same lock that started it, so that the two are
    /// never told in the wrong order.
    fn take_casting(&self, which: impl FnOnce(&Casting) -> bool) -> Option<Casting> {
        let mut g = lock(&self.casting);
        let c = g.take_if(|c| which(c))?;
        platform::set_casting(false);
        Some(c)
    }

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
            self.cast_to_chromecast(device, ticket);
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
            let client = Arc::new(HttpCastClient::new(&device, token));
            match self.switch_to(&device, client, false, ticket) {
                Ok(started) => {
                    if started {
                        self.send(Msg::CastStarted(device.name.clone()));
                    }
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

    /// A Chromecast: no pairing, nothing saved; its formats only.
    fn cast_to_chromecast(self: &Arc<Self>, device: CastDevice, ticket: u64) {
        let failed =
            |e: String| Msg::CastFailed(format!("Diffusion sur {} impossible : {e}", device.name));
        let client = match ChromecastClient::connect(&device, CHROMECAST_CONNECT) {
            Ok(c) => c,
            Err(e) => {
                self.send(failed(e));
                return;
            }
        };
        // « Cet appareil » or another device chosen meanwhile.
        if self.cast_gen.load(Ordering::SeqCst) != ticket {
            client.close();
            return;
        }
        match self.switch_to(&device, client.clone(), true, ticket) {
            Ok(true) => self.send(Msg::CastStarted(device.name.clone())),
            Ok(false) => client.close(),
            Err(e) => {
                client.close();
                self.send(failed(e));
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
    /// then makes the remote the player's output. `chromecast`: only its
    /// formats are sent, and a refused track is skipped. `Ok(false)`: the
    /// cast was called off meanwhile (`ticket` no longer the last one: back
    /// here, the app closing…); the remote stops, the player is paused here.
    fn switch_to(
        self: &Arc<Self>,
        device: &CastDevice,
        client: Arc<dyn CastClientPort>,
        chromecast: bool,
        ticket: u64,
    ) -> Result<bool, String> {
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
            strict: chromecast,
            streamed: self.ctx.streamed.clone(),
            remote_cover: self.ctx.remote_cover.clone(),
        });
        let weak: Weak<Inner> = Arc::downgrade(self);
        let remote = RemoteAudio::new(
            client,
            publisher.clone(),
            self.info.clone(),
            Box::new(move |e| {
                if let Some(inner) = weak.upgrade() {
                    // Not on the polling thread: going back locks the player.
                    std::thread::spawn(move || inner.on_remote_event(id, e));
                }
            }),
        );
        remote.set_refusals(chromecast);
        let weak: Weak<Inner> = Arc::downgrade(self);
        let name = device.name.clone();
        let out = Arc::new(CastOutput {
            remote,
            info: self.info.clone(),
            skipped: AtomicBool::new(false),
            skipped_paths: Mutex::new(HashSet::new()),
            skipped_unplayable: AtomicBool::new(false),
            current: Mutex::new(None),
            notify: Box::new(move |event| {
                let Some(inner) = weak.upgrade() else { return };
                match event {
                    OutputEvent::Skipped(title) => inner.send(Msg::CastSkipped(title)),
                    OutputEvent::Unsupported(title) => {
                        inner.send(Msg::CastToast(unsupported_message(&title, &name)));
                    }
                    // Called under the player's lock: going back locks it.
                    OutputEvent::Stuck { unplayable } => {
                        std::thread::spawn(move || inner.on_stuck(id, unplayable));
                    }
                }
            }),
        });
        let audio = &self.ctx.audio;
        // A cast already on: whoever ends it puts the player right.
        let had_cast = lock(&self.casting).is_some();
        let (path, position, playing) = {
            let mut p = lock(self.ctx.player);
            // A server's title still loading has no file yet: once the
            // remote is the output, the player's tick starts it there. One
            // its source failed is skipped first.
            let path = p.current_file();
            let status = p.get_state().status;
            // Restored at launch and not played yet: nothing is on the
            // output, the position is the player's.
            let position = if p.is_cold() {
                p.get_state().position
            } else {
                audio.position()
            };
            (path, position, status == PlaybackStatus::Playing)
        };
        let _ = audio.pause();
        if let Some(path) = &path {
            // A skipped track has nothing there to pause.
            let started = out.play(path, position).and_then(|()| {
                if playing || out.skipped.load(Ordering::SeqCst) {
                    Ok(())
                } else {
                    out.pause()
                }
            });
            if let Err(e) = started {
                out.remote.shutdown();
                if playing {
                    let _ = audio.resume();
                }
                return Err(e.to_string());
            }
        }
        let previous = {
            let mut p = lock(self.ctx.player);
            let mut casting = lock(&self.casting);
            // Checked under the lock `cast_back` and `stop_now` take the
            // cast with, after bumping the generation.
            if self.cast_gen.load(Ordering::SeqCst) != ticket {
                // Another cast or a way back that took over sees to the
                // player; else its output here was paused above.
                let taken = audio.is_remote() || had_cast || casting.is_some();
                drop(casting);
                if !taken && p.get_state().status == PlaybackStatus::Playing {
                    let _ = p.toggle_play_pause();
                }
                drop(p);
                // A Chromecast's receiver session is shared: a newer cast to
                // it may have joined, which a STOP would end too. Its client
                // is only closed (by the caller).
                if !chromecast {
                    let _ = out.stop();
                }
                out.remote.shutdown();
                return Ok(false);
            }
            audio.set_output(out.clone());
            // Under the lock: a stop that follows cannot be told before.
            platform::set_casting(true);
            casting.replace(Casting {
                id,
                device: device.clone(),
                out,
                publisher,
                paused_since: None,
                volume_known: false,
            })
        };
        // Casting elsewhere before: that device stops (its files only are
        // no longer shared).
        if let Some(old) = previous {
            let _ = old.out.stop();
            old.out.remote.shutdown();
        }
        Ok(true)
    }

    /// Tells the remote of a cast taken off to stop, on its own thread; a new
    /// cast waits for it, so that it cannot end the new one.
    fn stop_remote(&self, c: Casting) -> mpsc::Receiver<()> {
        let (done, wait) = mpsc::channel();
        let stop = std::thread::spawn(move || {
            let _ = c.out.stop();
            c.out.remote.shutdown();
            let _ = done.send(());
        });
        *lock(&self.stopping) = Some(stop);
        wait
    }

    /// See [`CastHub::stop_now`]. The remote is told first; nothing waits
    /// past `budget`, not even for the player's lock (another thread may
    /// hold it over a request to the remote).
    fn stop_now(&self, budget: Duration) {
        let end = Instant::now() + budget;
        self.cast_gen.fetch_add(1, Ordering::SeqCst);
        let Some(c) = self.take_casting(|_| true) else {
            return;
        };
        let stopped = self.stop_remote(c);
        self.local_paused_until(end);
        let _ = stopped.recv_timeout(end.saturating_duration_since(Instant::now()));
    }

    /// The app is closing: the local output is the player's again, paused,
    /// without playing anything there. Given up if the player stays busy
    /// until `end`.
    fn local_paused_until(&self, end: Instant) {
        let mut p = loop {
            match self.ctx.player.try_lock() {
                Ok(p) => break p,
                Err(TryLockError::Poisoned(e)) => break e.into_inner(),
                Err(TryLockError::WouldBlock) if Instant::now() >= end => return,
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(10)),
            }
        };
        let audio = &self.ctx.audio;
        audio.set_output(audio.local());
        restore_local_volume(&mut p);
        if p.get_state().status == PlaybackStatus::Playing {
            let _ = p.toggle_play_pause();
        }
    }

    /// The janitor's look at the cast: the remote's first volume reading is
    /// followed, and a cast paused for `paused_limit` stops (back here,
    /// paused).
    pub(super) fn sweep_cast(&self) {
        let (first_volume, expired) = {
            let mut g = lock(&self.casting);
            let Some(c) = g.as_mut() else { return };
            let mut first = None;
            if !c.volume_known && c.out.remote.reported_volume().is_some() {
                c.volume_known = true;
                first = Some(c.id);
            }
            let over = if c.out.is_paused() {
                let since = *c.paused_since.get_or_insert_with(Instant::now);
                since.elapsed() >= self.paused_limit
            } else {
                c.paused_since = None;
                false
            };
            let expired = if over { g.take() } else { None };
            if expired.is_some() {
                platform::set_casting(false);
            }
            (first, expired)
        };
        if let Some(id) = first_volume {
            self.follow_volume(id);
        }
        let Some(c) = expired else { return };
        self.back_to_local(c.out.position(), true);
        self.stop_remote(c);
        self.send(Msg::CastStopped(
            "Diffusion arrêtée après 15 minutes de pause".into(),
        ));
    }

    /// The remote is gone, taken, stopped or failed: back here, paused.
    /// Paused or resumed there: the player here shows it.
    /// A track refused there is skipped (with a message); its volume
    /// changed there: followed here.
    fn on_remote_event(&self, id: u64, event: RemoteEvent) {
        match event {
            RemoteEvent::Paused | RemoteEvent::Resumed => return self.follow_remote(id),
            RemoteEvent::Volume => return self.follow_volume(id),
            RemoteEvent::Refused => return self.on_refused(id),
            RemoteEvent::Lost
            | RemoteEvent::TakenOver
            | RemoteEvent::Stopped
            | RemoteEvent::Failed => {}
        }
        let Some(c) = self.take_casting(|c| c.id == id) else {
            return;
        };
        c.out.remote.shutdown();
        c.publisher.clear();
        let current = self.back_to_local(c.out.position(), true);
        // A server's title its source failed (download cut): skipped here
        // with the source's message, as in a playback here.
        let source_failed = event == RemoteEvent::Failed
            && current.is_some_and(|t| lock(self.ctx.player).output_failed(&t));
        let chromecast = c.device.kind == DeviceKind::Chromecast;
        let name = c.device.name;
        self.send(match event {
            RemoteEvent::Failed if source_failed => {
                Msg::CastStopped(format!("Diffusion sur {name} arrêtée"))
            }
            RemoteEvent::Lost => Msg::CastLost(name),
            RemoteEvent::TakenOver => Msg::CastTakenOver(name),
            RemoteEvent::Stopped => Msg::CastStopped(format!("{name} a arrêté la lecture")),
            RemoteEvent::Failed if chromecast => Msg::CastStopped(format!(
                "Diffusion sur {name} arrêtée : trois morceaux refusés"
            )),
            RemoteEvent::Failed
            | RemoteEvent::Refused
            | RemoteEvent::Paused
            | RemoteEvent::Resumed
            | RemoteEvent::Volume => Msg::CastStopped(format!("{name} n'a pas pu lire le morceau")),
        });
    }

    /// The remote refused its track: the player moves on (the output tells
    /// it the track is over), the user is told which one was skipped. A
    /// server's title its source failed (download cut) is skipped as in a
    /// playback here, with the source's message.
    fn on_refused(&self, id: u64) {
        let refused = lock(&self.casting)
            .as_ref()
            .filter(|c| c.id == id)
            .and_then(|c| Some((c.out.current_file()?, c.device.name.clone())));
        let Some((path, name)) = refused else { return };
        let track = self.info.info(&path);
        if let Some(t) = track.as_ref().filter(|t| t.remote.is_some())
            && lock(self.ctx.player).output_failed(&t.id)
        {
            platform::wake();
            return;
        }
        let title = track
            .map(|t| t.title)
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| file_stem(&path));
        self.send(Msg::CastToast(unsupported_message(&title, &name)));
    }

    /// The player here shows the remote's volume, and so does the system
    /// (Android's remote volume, moved by the volume keys).
    fn follow_volume(&self, id: u64) {
        let volume = {
            let mut p = lock(self.ctx.player);
            let v = lock(&self.casting)
                .as_ref()
                .filter(|c| c.id == id)
                .and_then(|c| c.out.remote.reported_volume());
            if let Some(v) = v {
                p.follow_volume(v);
            }
            v
        };
        if let Some(v) = volume {
            platform::remote_volume(v);
            platform::wake();
        }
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

    /// Only files that cannot be cast are left: the remote stops, and this
    /// device takes over, paused (the current file may not be here to play).
    /// `unplayable`: some are refused there rather than missing here.
    fn on_stuck(&self, id: u64, unplayable: bool) {
        let Some(c) = self.take_casting(|c| c.id == id) else {
            return;
        };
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
        let why = if unplayable {
            "ne sont pas lisibles par cet appareil"
        } else {
            "ne sont pas sur cet appareil"
        };
        self.send(Msg::CastStopped(format!(
            "Diffusion sur {} arrêtée : les titres à suivre {why}",
            c.device.name
        )));
    }

    /// Makes the local output the player's again and plays the current track
    /// from `position`, paused if asked or if the player was. Gives the track
    /// that was current.
    fn back_to_local(&self, position: Duration, paused: bool) -> Option<TrackId> {
        let audio = &self.ctx.audio;
        let mut p = lock(self.ctx.player);
        audio.set_output(audio.local());
        restore_local_volume(&mut p);
        let status = p.get_state().status;
        let current = p.get_state().current_track_id.clone();
        if let Err(e) = p.resume_here(position, paused || status == PlaybackStatus::Paused) {
            eprintln!("Reprise locale impossible : {e}");
        }
        current
    }
}

// ── Sender helpers ───────────────────────────────────────────────────────────

/// The server's title whose streaming cache file is `path` (named after its
/// `cache_key`).
fn streamed_track(path: &Path) -> Option<Track> {
    let s = services();
    streamed_in(s.stream_cache.dir(), path, &s.remote_tracks)
}

/// The title of `tracks` whose file in the streaming cache `dir` is `path`.
/// Any other file is not looked for: no scan of the titles (asked while
/// the player is locked, for each file published).
fn streamed_in(dir: &Path, path: &Path, tracks: &RemoteTracks) -> Option<Track> {
    if !path.starts_with(dir) {
        return None;
    }
    let stem = path.file_stem()?.to_str()?;
    tracks
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .values()
        .find(|t| t.remote.as_ref().is_some_and(|r| cache_key(r) == stem))
        .cloned()
}

/// The cover of a server's title, if one is known: the one the session
/// already holds for it, else asked of its server when fetched. The client's
/// errors are dropped: they may carry the URL, which holds the credentials.
fn remote_cover(track: &Track) -> Option<CoverFetch> {
    if let Some(Some(cover)) = crate::session::cached_cover(&track.id) {
        return Some(Arc::new(move || Some(cover.clone())));
    }
    let (source, cover) = services()
        .remote_covers
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(&track.id)
        .cloned()?;
    Some(Arc::new(move || {
        let client = services().stream_cache.client(&source)?;
        client.cover(&cover, 320).ok()
    }))
}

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
    /// means the queue loops over files that cannot be cast only.
    skipped_paths: Mutex<HashSet<PathBuf>>,
    /// One of those was skipped for its format or refused there (not
    /// missing here).
    skipped_unplayable: AtomicBool,
    /// The file last sent (or adopted) there.
    current: Mutex<Option<PathBuf>>,
    notify: Box<dyn Fn(OutputEvent) + Send + Sync>,
}

impl CastOutput {
    /// The title of `path`, else its file name.
    fn title(&self, path: &Path) -> String {
        self.info
            .info(path)
            .map(|t| t.title)
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| file_stem(path))
    }

    /// The file last sent there.
    fn current_file(&self) -> Option<PathBuf> {
        lock(&self.current).clone()
    }
}

enum OutputEvent {
    /// This title is not on this device: skipped.
    Skipped(String),
    /// The remote does not play this title's format (or refused it): skipped.
    Unsupported(String),
    /// Only files that cannot be cast are left to play: the cast cannot go
    /// on. `unplayable`: some of them are not missing here, the remote does
    /// not play them.
    Stuck { unplayable: bool },
}

impl AudioPort for CastOutput {
    fn play(&self, path: &Path, start: Duration) -> Result<(), DomainError> {
        let result = self.remote.play(path, start);
        let unsupported = matches!(
            &result,
            Err(DomainError::Audio(e)) if e == UNSUPPORTED || e == REFUSED
        );
        let missing = matches!(&result, Err(DomainError::NotFound(_)));
        if !unsupported && !missing {
            self.skipped.store(false, Ordering::SeqCst);
            if result.is_ok() {
                lock(&self.skipped_paths).clear();
                self.skipped_unplayable.store(false, Ordering::SeqCst);
                *lock(&self.current) = Some(path.to_path_buf());
            }
            return result;
        }
        if unsupported {
            self.skipped_unplayable.store(true, Ordering::SeqCst);
        }
        if !lock(&self.skipped_paths).insert(path.to_path_buf()) {
            // Skipped already (repeat one, or a loop of files that cannot
            // be cast): stop here instead of skipping forever.
            self.skipped.store(false, Ordering::SeqCst);
            (self.notify)(OutputEvent::Stuck {
                unplayable: self.skipped_unplayable.load(Ordering::SeqCst),
            });
            return result;
        }
        self.skipped.store(true, Ordering::SeqCst);
        let title = self.title(path);
        (self.notify)(if unsupported {
            OutputEvent::Unsupported(title)
        } else {
            OutputEvent::Skipped(title)
        });
        Ok(())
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
    fn received_share(&self) -> Option<f64> {
        self.remote.received_share()
    }
    fn set_next(&self, next: Option<&Path>) {
        self.remote.set_next(next)
    }
    fn set_next_before_play(&self, next: Option<&Path>) {
        self.remote.set_next_before_play(next)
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
    /// Only the formats a Chromecast plays are sent.
    strict: bool,
    /// The server's title of a streaming cache file.
    streamed: StreamedLookup,
    /// Its cover, fetched when the receiver asks for it.
    remote_cover: RemoteCoverSource,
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
            strict: false,
            streamed: Arc::new(|_| None),
            remote_cover: Arc::new(|_| None),
        }
    }

    /// Shares the streaming cache's files of the servers' titles found by
    /// `streamed`, with the cover `remote_cover` gives.
    #[cfg(test)]
    pub(crate) fn streaming(
        mut self,
        streamed: StreamedLookup,
        remote_cover: RemoteCoverSource,
    ) -> Self {
        self.streamed = streamed;
        self.remote_cover = remote_cover;
        self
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
        // A server's title: its cover, if one is known, comes from the
        // server only if the receiver asks for it (nothing is written).
        let (shared, cover) = match (self.streamed)(path) {
            Some(track) => ((self.remote_cover)(&track).map(SharedCover::Fetch), None),
            None => {
                let cover = self.write_cover(path);
                (cover.clone().map(SharedCover::File), cover)
            }
        };
        let has_cover = shared.is_some();
        let token = self.media.share(path.to_path_buf(), shared);
        let base = self.base();
        let url = format!("{base}/media/{token}");
        let cover_url = has_cover.then(|| format!("{base}/cover/{token}"));
        lock(&self.shared).push((token, cover));
        Some((url, cover_url))
    }

    fn received_share(&self, path: &Path) -> Option<f64> {
        self.media.received_share(path)
    }

    fn content_type(&self, path: &Path) -> Option<String> {
        match content_type_of(path) {
            Some(t) => Some(t.into()),
            None if self.strict => None,
            None => Some("audio/mpeg".into()),
        }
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

/// Title, artist… of a file, from the library, else of the server's title
/// whose streaming cache file it is.
struct LibraryInfo {
    tracks: Arc<RwLock<dyn TrackRepository>>,
    streamed: StreamedLookup,
}

impl TrackInfo for LibraryInfo {
    fn info(&self, path: &Path) -> Option<Track> {
        self.tracks
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .find_by_id(&TrackId::from_path(path))
            .ok()
            .flatten()
            .or_else(|| (self.streamed)(path))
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
    fn library_info_finds_a_streamed_track_by_its_cache_file() {
        use infrastructure::persistence::in_memory_repository::InMemoryTrackRepository;

        let sel = Track::new("Sel", "Nova Lune", "Marées", PathBuf::from("/m/sel.wav"));
        let repo: Arc<RwLock<dyn TrackRepository>> =
            Arc::new(RwLock::new(InMemoryTrackRepository::new()));
        repo.write().unwrap().save_many(vec![sel]).unwrap();
        let houle = Track::new("Houle", "Nova Lune", "Marées", PathBuf::from("/s/houle"));
        let cached = PathBuf::from("/cache/0123456789abcdef.mp3");
        let streamed: StreamedLookup = {
            let (houle, cached) = (houle.clone(), cached.clone());
            // Answers for every path: the library comes first.
            Arc::new(move |p| (p == cached || p == Path::new("/m/sel.wav")).then(|| houle.clone()))
        };
        let info = LibraryInfo {
            tracks: repo,
            streamed,
        };
        assert_eq!(info.info(&cached).map(|t| t.title), Some("Houle".into()));
        assert_eq!(
            info.info(Path::new("/m/sel.wav")).map(|t| t.title),
            Some("Sel".into())
        );
        assert!(info.info(Path::new("/m/rien.wav")).is_none());
    }

    #[test]
    fn streamed_lookup_looks_only_at_files_of_the_stream_cache() {
        use domain::entities::source::{RemoteRef, SourceId};

        let mut houle = Track::new("Houle", "Nova Lune", "Marées", PathBuf::from("/s/houle"));
        let remote = RemoteRef {
            source: SourceId::new(),
            item: "houle".into(),
        };
        let key = cache_key(&remote);
        houle.remote = Some(remote);
        let tracks: RemoteTracks = Arc::default();
        tracks.write().unwrap().insert(houle.id.clone(), houle);
        let dir = Path::new("/cache/stream");
        let found = streamed_in(dir, &dir.join(format!("{key}.mp3")), &tracks);
        assert_eq!(found.map(|t| t.title), Some("Houle".into()));
        // Same name elsewhere: a file of the library, not looked for.
        let elsewhere = PathBuf::from(format!("/musique/{key}.mp3"));
        assert!(streamed_in(dir, &elsewhere, &tracks).is_none());
    }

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
