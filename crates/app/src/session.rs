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
use domain::entities::player_state::PlaybackStatus;
use rune::Waker;

use crate::platform::{self, Focus};
use crate::state::services;

/// What the player looks like from here.
pub trait Playback {
    fn playing(&self) -> bool;
    fn toggle(&mut self);
    /// The player's own volume (not the system one).
    fn volume(&self) -> f32;
    fn set_volume(&mut self, v: f32);
    fn tick(&mut self);
    /// What the media notification shows for the current track.
    fn title(&self) -> Option<String>;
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
    fn title(&self) -> Option<String> {
        self.current_track().map(|t| format!("{} · {}", t.title, t.artist))
    }
    fn key(&self) -> (PlaybackStatus, Option<String>) {
        let s = self.get_state();
        (s.status, s.current_track_id.as_ref().map(|id| id.to_string()))
    }
}

/// Side effects on the platform, applied by the caller.
#[derive(Debug, PartialEq)]
pub enum Effect {
    RequestFocus,
    AbandonFocus,
    /// Shows (or updates) the media notification and its service.
    Show(String),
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
    shown: Option<String>,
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

    /// The user acted: an earlier interruption no longer resumes playback.
    pub fn user_acted(&mut self) {
        self.resume_on_gain = false;
    }

    /// Holds audio focus and the media notification exactly while playing
    /// (or paused by an interruption that will resume).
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
        let shown = if active { Some(p.title().unwrap_or_default()) } else { None };
        if shown != self.shown {
            fx.push(match &shown {
                Some(t) => Effect::Show(t.clone()),
                None => Effect::Hide,
            });
            self.shown = shown;
        }
        fx
    }
}

static SESSION: Mutex<Option<Session>> = Mutex::new(None);
static STARTED: Once = Once::new();

/// Runs `f` on the session, then applies the effects it asks for. Locks the
/// session, then the player: never call it while holding the player.
fn with_session<R>(f: impl FnOnce(&mut Session, &mut PlayerUseCase) -> R) -> R {
    let mut guard = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    let session = guard.get_or_insert_with(Session::default);
    let mut player = services().player.lock().unwrap_or_else(|e| e.into_inner());
    let out = f(session, &mut player);
    let fx = session.sync(&*player);
    drop(player);
    drop(guard);
    for e in fx {
        match e {
            Effect::RequestFocus => platform::request_audio_focus(),
            Effect::AbandonFocus => platform::abandon_audio_focus(),
            Effect::Show(title) => platform::show_playback(&title),
            Effect::Hide => platform::hide_playback(),
        }
    }
    out
}

/// The user played, paused, skipped…: follow the new state right away.
pub fn user_acted() {
    with_session(|s, _| s.user_acted());
}

/// Volume of the player before a notification lowered it, if it did.
pub fn ducked() -> Option<f32> {
    SESSION.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|s| s.ducked)
}

/// The user set the volume: a lowered volume is no longer restored.
pub fn clear_duck() {
    if let Some(s) = SESSION.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        s.ducked = None;
    }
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
                        for change in platform::take_focus_events() {
                            s.on_focus(p, change);
                        }
                        Playback::tick(p);
                        p.key() != before
                    });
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

    #[derive(Default)]
    struct Fake {
        playing: bool,
        volume: f32,
        title: Option<String>,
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
        fn title(&self) -> Option<String> {
            self.title.clone()
        }
        fn key(&self) -> (PlaybackStatus, Option<String>) {
            let status = if self.playing { PlaybackStatus::Playing } else { PlaybackStatus::Paused };
            (status, self.title.clone())
        }
    }

    fn playing(title: &str) -> Fake {
        Fake { playing: true, volume: 1.0, title: Some(title.into()) }
    }

    #[test]
    fn playing_holds_focus_and_notification_until_paused() {
        let mut s = Session::default();
        let mut p = playing("Sel · Nova");
        assert_eq!(s.sync(&p), [Effect::RequestFocus, Effect::Show("Sel · Nova".into())]);
        assert_eq!(s.sync(&p), []);
        p.title = Some("Phare · Nova".into());
        assert_eq!(s.sync(&p), [Effect::Show("Phare · Nova".into())], "next track updates it");
        p.playing = false;
        assert_eq!(s.sync(&p), [Effect::AbandonFocus, Effect::Hide]);
    }

    #[test]
    fn a_call_pauses_then_resumes_and_keeps_the_notification() {
        let mut s = Session::default();
        let mut p = playing("Sel");
        s.sync(&p);
        s.on_focus(&mut p, Focus::LossTransient);
        assert!(!p.playing);
        assert_eq!(s.sync(&p), [], "still ours while the call lasts");
        s.on_focus(&mut p, Focus::Gain);
        assert!(p.playing);
    }

    #[test]
    fn user_pause_during_a_call_cancels_the_resume() {
        let mut s = Session::default();
        let mut p = playing("Sel");
        s.sync(&p);
        s.on_focus(&mut p, Focus::LossTransient);
        s.user_acted();
        assert_eq!(s.sync(&p), [Effect::AbandonFocus, Effect::Hide]);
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
        assert_eq!(s.sync(&p), [Effect::Hide]);
    }
}
