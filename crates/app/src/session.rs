//! Playback that keeps going while the UI sleeps.
//!
//! On Android the UI stops running as soon as the app leaves the screen,
//! so what playback needs while nobody looks runs on its own thread:
//! moving on to the next track, reacting to audio focus (calls,
//! notifications, unplugged headphones) and holding the media service
//! that keeps Android from freezing the app while it plays.

use std::sync::{Mutex, Once};
use std::time::Duration;

use application::usecases::player_usecase::PlayerUseCase;
use domain::entities::player_state::{PlaybackStatus, PlayerState};
use domain::entities::track::Track;
use domain::entities::track::TrackId;
use rune::Waker;

use crate::platform::{self, Focus, MediaCommand};
use crate::state::services;

/// What the player looks like from here.
pub trait Playback {
    fn playing(&self) -> bool;
    fn toggle(&mut self);
    /// The player's own volume (not the system one).
    fn volume(&self) -> f32;
    fn set_volume(&mut self, v: f32);
    fn tick(&mut self);
    fn next(&mut self);
    fn previous(&mut self);
    fn seek(&mut self, to: Duration);
    fn stop(&mut self);
    /// What the media notification shows for the current track (no cover).
    fn now_playing(&self) -> Option<NowPlaying>;
    /// Changes worth waking the UI for.
    fn key(&self) -> (PlaybackStatus, Option<String>);
}

impl Playback for PlayerUseCase {
    fn playing(&self) -> bool {
        self.get_state().status == PlaybackStatus::Playing
    }
    fn toggle(&mut self) {
        let _ = self.toggle_play_pause();
    }
    fn volume(&self) -> f32 {
        self.get_state().volume
    }
    fn set_volume(&mut self, v: f32) {
        let _ = PlayerUseCase::set_volume(self, v);
    }
    fn tick(&mut self) {
        PlayerUseCase::tick(self);
    }
    fn next(&mut self) {
        let _ = self.skip_to_next();
    }
    fn previous(&mut self) {
        let _ = PlayerUseCase::previous(self);
    }
    fn seek(&mut self, to: Duration) {
        let _ = PlayerUseCase::seek(self, to);
    }
    fn stop(&mut self) {
        let _ = PlayerUseCase::stop(self);
    }
    fn now_playing(&self) -> Option<NowPlaying> {
        now_playing_of(self.current_track(), self.get_state())
    }
    fn key(&self) -> (PlaybackStatus, Option<String>) {
        let s = self.get_state();
        (
            s.status,
            s.current_track_id.as_ref().map(|id| id.to_string()),
        )
    }
}

/// What is shown for the player's state. When the current track is gone from
/// the library (file deleted, rescan) but still plays, the notification stays
/// up with empty texts.
fn now_playing_of(track: Option<Track>, s: &PlayerState) -> Option<NowPlaying> {
    now_playing_with(track, s, crate::album_artists::apply_shared)
}

/// `now_playing_of` with the album-artist choice applied by `assign`.
fn now_playing_with(
    track: Option<Track>,
    s: &PlayerState,
    assign: impl FnOnce(&mut Track),
) -> Option<NowPlaying> {
    s.current_track_id.as_ref()?;
    let (title, artist, album, duration) = match track {
        Some(mut t) => {
            assign(&mut t);
            (t.title, t.artist, t.album, t.duration.unwrap_or(s.duration))
        }
        None => (String::new(), String::new(), String::new(), s.duration),
    };
    Some(NowPlaying {
        title,
        artist,
        album,
        duration_ms: duration.as_millis() as u64,
        position_ms: s.position.as_millis() as u64,
        playing: s.status == PlaybackStatus::Playing,
        cover: None,
    })
}

/// What the media notification and the lock screen show.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NowPlaying {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: u64,
    pub position_ms: u64,
    pub playing: bool,
    /// Raw embedded picture; joined by `with_session`, never compared.
    pub cover: Option<Vec<u8>>,
}

impl NowPlaying {
    /// Same display, whatever the position and the cover.
    fn same_display(&self, other: &NowPlaying) -> bool {
        self.title == other.title
            && self.artist == other.artist
            && self.album == other.album
            && self.duration_ms == other.duration_ms
            && self.playing == other.playing
    }
}

/// Side effects on the platform, applied by the caller.
#[derive(Debug, PartialEq)]
pub enum Effect {
    RequestFocus,
    AbandonFocus,
    /// Shows (or updates) the media notification and its service.
    Show(NowPlaying),
    Hide,
}

#[derive(Default)]
pub struct Session {
    /// Audio focus held (other apps' players are paused).
    focus: bool,
    /// Paused by a call or another short interruption: resume when it ends.
    resume_on_gain: bool,
    /// The player's volume before a notification lowered it.
    ducked: Option<f32>,
    /// What the media notification shows, when it is up.
    shown: Option<NowPlaying>,
    /// A seek happened: publish the new position even if nothing else changed.
    republish: bool,
}

impl Session {
    /// Reacts to other apps taking or giving back the audio output.
    pub fn on_focus(&mut self, p: &mut impl Playback, change: Focus) {
        let playing = p.playing();
        match change {
            Focus::Gain => {
                if let Some(v) = self.ducked.take() {
                    p.set_volume(v);
                }
                if std::mem::take(&mut self.resume_on_gain) && !playing {
                    p.toggle();
                }
            }
            Focus::LossTransient => {
                if playing {
                    self.resume_on_gain = true;
                    p.toggle();
                }
            }
            Focus::Duck => {
                if playing && self.ducked.is_none() {
                    let v = p.volume();
                    self.ducked = Some(v);
                    p.set_volume(v * 0.25);
                }
            }
            Focus::Loss | Focus::Noisy => {
                self.resume_on_gain = false;
                if change == Focus::Loss {
                    // Android already gave the output to another app.
                    self.focus = false;
                }
                if playing {
                    p.toggle();
                }
            }
        }
    }

    /// A media button, the lock screen or the notification asked for something.
    pub fn on_command(&mut self, p: &mut impl Playback, cmd: MediaCommand) {
        let Some(now) = p.now_playing() else { return };
        self.user_acted();
        match cmd {
            MediaCommand::Play => {
                if !p.playing() {
                    p.toggle();
                }
            }
            MediaCommand::Pause => {
                if p.playing() {
                    p.toggle();
                }
            }
            MediaCommand::Toggle => p.toggle(),
            MediaCommand::Next => p.next(),
            MediaCommand::Previous => p.previous(),
            MediaCommand::SeekTo(to) => {
                let to = if now.duration_ms > 0 {
                    to.min(Duration::from_millis(now.duration_ms))
                } else {
                    to
                };
                p.seek(to);
                self.republish = true;
            }
            MediaCommand::Stop => p.stop(),
        }
    }

    /// The user acted: an earlier interruption no longer resumes playback.
    pub fn user_acted(&mut self) {
        self.resume_on_gain = false;
    }

    /// Holds audio focus exactly while playing (or paused by an interruption
    /// that will resume); keeps the media notification up while a track is
    /// current, playing or paused.
    pub fn sync(&mut self, p: &impl Playback) -> Vec<Effect> {
        let mut fx = Vec::new();
        let active = p.playing() || self.resume_on_gain;
        if active && !self.focus {
            self.focus = true;
            fx.push(Effect::RequestFocus);
        } else if !active && self.focus {
            self.focus = false;
            fx.push(Effect::AbandonFocus);
        }
        let republish = std::mem::take(&mut self.republish);
        match p.now_playing() {
            Some(now) => {
                let changed = self
                    .shown
                    .as_ref()
                    .is_none_or(|old| !old.same_display(&now));
                if changed || republish {
                    fx.push(Effect::Show(now.clone()));
                }
                // The position is only kept for the next comparison's sake.
                if changed {
                    self.shown = Some(now);
                }
            }
            None => {
                if self.shown.take().is_some() {
                    fx.push(Effect::Hide);
                }
            }
        }
        fx
    }
}

static SESSION: Mutex<Option<Session>> = Mutex::new(None);
/// Serializes the application of effects (see `with_session`).
static PUBLISH: Mutex<()> = Mutex::new(());
static STARTED: Once = Once::new();

/// Runs `f` on the session, then applies the effects it asks for. Locks the
/// session, then the player: never call it while holding the player.
fn with_session<R>(f: impl FnOnce(&mut Session, &mut PlayerUseCase) -> R) -> R {
    let mut guard = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    let session = guard.get_or_insert_with(Session::default);
    let mut player = services().player.lock().unwrap_or_else(|e| e.into_inner());
    let out = f(session, &mut player);
    let fx = session.sync(&*player);
    let track = player.get_state().current_track_id.clone();
    let remote = player.current_track().is_some_and(|t| t.remote.is_some());
    drop(player);
    // Taken before the session is released so two threads publish in the order
    // their effects were computed. Order: SESSION, then PUBLISH.
    let _publish = PUBLISH.lock().unwrap_or_else(|e| e.into_inner());
    drop(guard);
    for e in fx {
        match e {
            Effect::RequestFocus => platform::request_audio_focus(),
            Effect::AbandonFocus => platform::abandon_audio_focus(),
            Effect::Show(mut now) => {
                now.cover = cover_of(track.as_ref(), remote);
                platform::show_playback(&now);
            }
            Effect::Hide => platform::hide_playback(),
        }
    }
    out
}

/// The track whose picture is cached, and that picture.
static COVER: Mutex<Option<(TrackId, Option<Vec<u8>>)>> = Mutex::new(None);

/// Whether the media notification shows a cover: only on Android, elsewhere
/// `show_playback` does nothing.
pub const SHOWS_COVER: bool = cfg!(target_os = "android");

/// The picture shown for the track (see `lookup_cover`).
fn cover_of(track: Option<&TrackId>, remote: bool) -> Option<Vec<u8>> {
    if !SHOWS_COVER {
        return None;
    }
    lookup_cover(track, remote)
}

/// The embedded picture of the track, looked up only when the track changes.
/// A server's title has no file: its cover is fetched from the server on a
/// thread of its own, which runs while the UI sleeps, and is shown through
/// `set_cover`; nothing is kept for it until then. Called with no lock held.
pub(crate) fn lookup_cover(track: Option<&TrackId>, remote: bool) -> Option<Vec<u8>> {
    let id = track?;
    if let Some((cached, cover)) = COVER.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        && cached == id
    {
        return cover.clone();
    }
    if remote {
        fetch_remote_cover(id.clone());
        return None;
    }
    let cover = services()
        .library
        .artwork(id)
        .ok()
        .flatten()
        .map(|a| a.data);
    *COVER.lock().unwrap_or_else(|e| e.into_inner()) = Some((id.clone(), cover.clone()));
    cover
}

/// The server's title whose cover is being fetched.
static FETCHING: Mutex<Option<TrackId>> = Mutex::new(None);

/// Asks the server for the cover of its title `id`, once at a time, then
/// hands it to `set_cover`. The client's errors are dropped: they may carry
/// the URL, which holds the credentials.
fn fetch_remote_cover(id: TrackId) {
    {
        let mut fetching = FETCHING.lock().unwrap_or_else(|e| e.into_inner());
        if fetching.as_ref() == Some(&id) {
            return;
        }
        *fetching = Some(id.clone());
    }
    let done = |id: &TrackId| {
        let mut fetching = FETCHING.lock().unwrap_or_else(|e| e.into_inner());
        if fetching.as_ref() == Some(id) {
            *fetching = None;
        }
    };
    let found = services()
        .remote_covers
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(&id)
        .cloned();
    let client = found
        .as_ref()
        .and_then(|(source, _)| services().stream_cache.client(source));
    let (Some((_, cover)), Some(client)) = (found, client) else {
        done(&id);
        return;
    };
    let spawned = std::thread::Builder::new()
        .name("session-cover".into())
        .spawn(move || {
            let art = client.cover(&cover, 320).ok();
            set_cover(id.clone(), art);
            done(&id);
        });
    if spawned.is_err() {
        // Nothing runs: a later lookup tries again.
        *FETCHING.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// The cover of a server's title: kept for the track and shown again if it
/// is still the current one.
pub fn set_cover(id: TrackId, cover: Option<Vec<u8>>) {
    *COVER.lock().unwrap_or_else(|e| e.into_inner()) = Some((id.clone(), cover));
    with_session(|s, p| {
        if p.get_state().current_track_id.as_ref() == Some(&id) {
            s.republish = true;
        }
    });
}

/// What is kept for `id`: `Some(cover)` once looked up.
pub fn cached_cover(id: &TrackId) -> Option<Option<Vec<u8>>> {
    match COVER.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        Some((cached, cover)) if cached == id => Some(cover.clone()),
        _ => None,
    }
}

/// The user played, paused, skipped…: follow the new state right away.
pub fn user_acted() {
    with_session(|s, _| s.user_acted());
}

/// Volume of the player before a notification lowered it, if it did.
pub fn ducked() -> Option<f32> {
    SESSION
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|s| s.ducked)
}

/// The user set the volume: a lowered volume is no longer restored.
pub fn clear_duck() {
    if let Some(s) = SESSION.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        s.ducked = None;
    }
}

/// What the player could not play while the playback thread ticked it, for
/// the UI to show (oldest first).
static ERRORS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The playback errors not shown yet.
pub fn take_errors() -> Vec<String> {
    std::mem::take(&mut *ERRORS.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Starts the playback thread (once). It wakes the UI when something it
/// shows changes; while the UI sleeps the wake-up just waits for it.
pub fn start(waker: Waker) {
    STARTED.call_once(|| {
        std::thread::Builder::new()
            .name("playback".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_millis(250));
                    let changed = with_session(|s, p| {
                        let before = p.key();
                        for cmd in platform::take_media_commands() {
                            s.on_command(p, cmd);
                        }
                        for change in platform::take_focus_events() {
                            s.on_focus(p, change);
                        }
                        Playback::tick(p);
                        let error = p.take_error();
                        let failed = error.is_some();
                        if let Some(e) = error {
                            ERRORS.lock().unwrap_or_else(|e| e.into_inner()).push(e);
                        }
                        failed || p.key() != before
                    });
                    // The queue is kept even while the UI sleeps (Android, in
                    // the background), where `poll` does not run.
                    crate::resume::save_in_background();
                    if changed {
                        waker();
                    }
                }
            })
            .expect("playback thread");
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::album_artists::AlbumArtists;
    use crate::platform::MediaCommand;

    #[derive(Default)]
    struct Fake {
        playing: bool,
        volume: f32,
        title: Option<String>,
        position_ms: u64,
        duration_ms: u64,
        upcoming: Vec<String>,
        seeked: Option<Duration>,
    }

    impl Playback for Fake {
        fn playing(&self) -> bool {
            self.playing
        }
        fn toggle(&mut self) {
            self.playing = !self.playing;
        }
        fn volume(&self) -> f32 {
            self.volume
        }
        fn set_volume(&mut self, v: f32) {
            self.volume = v;
        }
        fn tick(&mut self) {}
        fn next(&mut self) {
            if self.upcoming.is_empty() {
                self.stop();
            } else {
                self.title = Some(self.upcoming.remove(0));
                self.position_ms = 0;
            }
        }
        fn previous(&mut self) {
            self.position_ms = 0;
        }
        fn seek(&mut self, to: Duration) {
            self.seeked = Some(to);
            self.position_ms = to.as_millis() as u64;
        }
        fn stop(&mut self) {
            self.title = None;
            self.playing = false;
        }
        fn now_playing(&self) -> Option<NowPlaying> {
            self.title.clone().map(|title| NowPlaying {
                title,
                artist: "Nova".into(),
                album: "Aube".into(),
                duration_ms: self.duration_ms,
                position_ms: self.position_ms,
                playing: self.playing,
                cover: None,
            })
        }
        fn key(&self) -> (PlaybackStatus, Option<String>) {
            let status = if self.playing {
                PlaybackStatus::Playing
            } else {
                PlaybackStatus::Paused
            };
            (status, self.title.clone())
        }
    }

    fn playing(title: &str) -> Fake {
        Fake {
            playing: true,
            volume: 1.0,
            title: Some(title.into()),
            ..Fake::default()
        }
    }

    fn show_of(fx: &[Effect]) -> &NowPlaying {
        fx.iter()
            .find_map(|e| {
                if let Effect::Show(n) = e {
                    Some(n)
                } else {
                    None
                }
            })
            .expect("a Show effect")
    }

    #[test]
    fn playing_holds_focus_and_notification_until_the_track_ends() {
        let mut s = Session::default();
        let mut p = playing("Sel");
        let fx = s.sync(&p);
        assert_eq!(fx[0], Effect::RequestFocus);
        assert_eq!(show_of(&fx).title, "Sel");
        assert_eq!(s.sync(&p), []);
        p.title = Some("Phare".into());
        let fx = s.sync(&p);
        assert_eq!(show_of(&fx).title, "Phare", "next track updates it");
        p.playing = false;
        let fx = s.sync(&p);
        assert_eq!(fx[0], Effect::AbandonFocus);
        assert!(!show_of(&fx).playing, "paused keeps the notification");
        p.title = None;
        assert_eq!(s.sync(&p), [Effect::Hide], "no current track: gone");
    }

    #[test]
    fn a_call_pauses_then_resumes_and_keeps_the_notification() {
        let mut s = Session::default();
        let mut p = playing("Sel");
        s.sync(&p);
        s.on_focus(&mut p, Focus::LossTransient);
        assert!(!p.playing);
        let fx = s.sync(&p);
        assert_eq!(fx.len(), 1, "focus kept while the call lasts");
        assert!(!show_of(&fx).playing);
        s.on_focus(&mut p, Focus::Gain);
        assert!(p.playing);
    }

    #[test]
    fn user_pause_during_a_call_cancels_the_resume() {
        let mut s = Session::default();
        let mut p = playing("Sel");
        s.sync(&p);
        s.on_focus(&mut p, Focus::LossTransient);
        s.sync(&p);
        s.user_acted();
        assert_eq!(s.sync(&p), [Effect::AbandonFocus]);
        s.on_focus(&mut p, Focus::Gain);
        assert!(!p.playing);
    }

    #[test]
    fn unplugged_headphones_pause_and_duck_restores_volume() {
        let mut s = Session::default();
        let mut p = playing("Sel");
        s.on_focus(&mut p, Focus::Duck);
        assert_eq!(p.volume, 0.25);
        s.on_focus(&mut p, Focus::Gain);
        assert_eq!(p.volume, 1.0);
        s.on_focus(&mut p, Focus::Noisy);
        assert!(!p.playing);
        s.on_focus(&mut p, Focus::Gain);
        assert!(!p.playing, "no resume after headphones were unplugged");
    }

    #[test]
    fn focus_lost_for_good_is_not_abandoned_again() {
        let mut s = Session::default();
        let mut p = playing("Sel");
        s.sync(&p);
        s.on_focus(&mut p, Focus::Loss);
        let fx = s.sync(&p);
        assert_eq!(fx.len(), 1);
        assert!(!show_of(&fx).playing);
    }

    #[test]
    fn track_missing_from_library_keeps_the_notification() {
        let state = PlayerState {
            status: PlaybackStatus::Playing,
            current_track_id: Some(TrackId::new()),
            duration: Duration::from_secs(90),
            ..PlayerState::default()
        };
        let now = now_playing_of(None, &state).expect("still shown");
        assert!(now.playing && now.title.is_empty());
        assert_eq!(now.duration_ms, 90_000);
        let mut s = Session::default();
        let mut p = playing("");
        p.title = Some(String::new());
        s.sync(&p);
        assert!(!s.sync(&p).contains(&Effect::Hide));
        let idle = PlayerState::default();
        assert_eq!(now_playing_of(None, &idle), None);
    }

    #[test]
    fn notification_shows_the_album_artist_chosen_by_the_user() {
        let state = PlayerState {
            status: PlaybackStatus::Playing,
            current_track_id: Some(TrackId::new()),
            ..PlayerState::default()
        };
        let mut table = AlbumArtists::default();
        table.set("/music/a".into(), "Best Of".into(), "Les Phares".into());
        let apply = |t: &mut Track| {
            table.apply(std::slice::from_mut(t));
        };
        let track = |artist: &str| {
            Track::new(
                "titre",
                artist,
                "Best Of",
                std::path::PathBuf::from("/music/a/01.mp3"),
            )
        };
        let now = now_playing_with(Some(track("Unknown Artist")), &state, apply).unwrap();
        assert_eq!(now.artist, "Les Phares");
        let now = now_playing_with(Some(track("Nova")), &state, apply).unwrap();
        assert_eq!(now.artist, "Nova");
    }

    #[test]
    fn media_command_codes_map_to_commands() {
        assert_eq!(
            MediaCommand::from_code(5, -40),
            Some(MediaCommand::SeekTo(Duration::ZERO))
        );
        assert_eq!(
            MediaCommand::from_code(5, 1500),
            Some(MediaCommand::SeekTo(Duration::from_millis(1500)))
        );
        assert_eq!(MediaCommand::from_code(3, 0), Some(MediaCommand::Next));
        assert_eq!(MediaCommand::from_code(9, 0), None);
    }

    #[test]
    fn media_command_without_track_is_ignored() {
        let mut s = Session::default();
        let mut p = Fake::default();
        s.on_command(&mut p, MediaCommand::Toggle);
        assert_eq!(s.sync(&p), []);
    }

    #[test]
    fn next_from_media_button_updates_now_playing() {
        let mut s = Session::default();
        let mut p = playing("Sel");
        p.upcoming = vec!["Phare".into()];
        s.sync(&p);
        s.on_command(&mut p, MediaCommand::Next);
        let fx = s.sync(&p);
        assert_eq!(fx.len(), 1);
        let n = show_of(&fx);
        assert_eq!(n.title, "Phare");
        assert!(n.playing);
    }

    #[test]
    fn seek_command_is_clamped() {
        let mut s = Session::default();
        let mut p = playing("Sel");
        p.duration_ms = 180_000;
        s.sync(&p);
        s.on_command(&mut p, MediaCommand::SeekTo(Duration::from_secs(600)));
        assert_eq!(p.seeked, Some(Duration::from_secs(180)));
        let fx = s.sync(&p);
        assert_eq!(
            show_of(&fx).position_ms,
            180_000,
            "a seek republishes the position"
        );
    }

    #[test]
    fn user_pause_keeps_the_notification_paused() {
        let mut s = Session::default();
        let mut p = playing("Sel");
        s.sync(&p);
        s.on_command(&mut p, MediaCommand::Pause);
        let fx = s.sync(&p);
        assert_eq!(fx.len(), 2);
        assert_eq!(fx[0], Effect::AbandonFocus);
        assert!(!show_of(&fx).playing);
        assert!(!fx.contains(&Effect::Hide));
    }

    #[test]
    fn stop_hides_the_notification() {
        let mut s = Session::default();
        let mut p = playing("Sel");
        s.sync(&p);
        s.on_command(&mut p, MediaCommand::Stop);
        assert!(s.sync(&p).contains(&Effect::Hide));
    }

    #[test]
    fn position_alone_does_not_republish() {
        let mut s = Session::default();
        let mut p = playing("Sel");
        s.sync(&p);
        p.position_ms = 42_000;
        assert_eq!(s.sync(&p), []);
    }
}
