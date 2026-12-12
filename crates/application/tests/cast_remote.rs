use application::cast::{MediaPublisher, RemoteAudio, RemoteEvent, SwitchableAudio, TrackInfo};
use application::ports::audio_port::AudioPort;
use application::ports::cast_port::CastClientPort;
use domain::entities::cast::{CastControl, CastMedia, CastState, CastStatus};
use domain::entities::track::Track;
use domain::errors::DomainError;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct FakeClient {
    casts: Mutex<Vec<CastMedia>>,
    controls: Mutex<Vec<CastControl>>,
    statuses: Mutex<VecDeque<Result<CastStatus, String>>>,
    fail_cast: std::sync::atomic::AtomicBool,
    status_calls: AtomicUsize,
    /// Appelé au milieu de `cast()`.
    cast_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Appelé au milieu de `status()`, après avoir pris la réponse.
    hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}
impl CastClientPort for FakeClient {
    fn cast(&self, m: &CastMedia) -> Result<(), String> {
        let hook = self.cast_hook.lock().unwrap().take();
        if let Some(h) = hook {
            h();
        }
        if self.fail_cast.load(Ordering::SeqCst) {
            return Err("refused".into());
        }
        self.casts.lock().unwrap().push(m.clone());
        Ok(())
    }
    fn control(&self, c: &CastControl) -> Result<(), String> {
        self.controls.lock().unwrap().push(c.clone());
        Ok(())
    }
    fn status(&self) -> Result<CastStatus, String> {
        self.status_calls.fetch_add(1, Ordering::SeqCst);
        let r = self
            .statuses
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Err("down".into()));
        let hook = self.hook.lock().unwrap().take();
        if let Some(h) = hook {
            h();
        }
        r
    }
}

struct FakePublisher(Arc<AtomicUsize>);
impl MediaPublisher for FakePublisher {
    fn publish(&self, _: &Path) -> Option<(String, Option<String>)> {
        Some(("http://a/media/1".into(), Some("http://a/cover/1".into())))
    }
    fn clear(&self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}
struct FakeInfo;
impl TrackInfo for FakeInfo {
    fn info(&self, p: &Path) -> Option<Track> {
        let mut t = Track::new("Titre", "Artiste", "Album", p.to_path_buf());
        t.duration = Some(Duration::from_secs(200));
        Some(t)
    }
}

fn status(state: CastState, ms: u64, url: &str) -> CastStatus {
    CastStatus {
        state,
        position_ms: ms,
        volume: 1.0,
        track_url: Some(url.into()),
        error: None,
    }
}

struct Rig {
    audio: Arc<RemoteAudio>,
    client: Arc<FakeClient>,
    now: Arc<Mutex<Instant>>,
    events: Arc<Mutex<Vec<RemoteEvent>>>,
    clears: Arc<AtomicUsize>,
}
fn rig() -> Rig {
    let client = Arc::new(FakeClient::default());
    let now = Arc::new(Mutex::new(Instant::now()));
    let events = Arc::new(Mutex::new(Vec::new()));
    let clears = Arc::new(AtomicUsize::new(0));
    let (n, e) = (now.clone(), events.clone());
    let audio = RemoteAudio::without_thread(
        client.clone(),
        Arc::new(FakePublisher(clears.clone())),
        Arc::new(FakeInfo),
        Box::new(move |ev| e.lock().unwrap().push(ev)),
        Arc::new(move || *n.lock().unwrap()),
    );
    Rig {
        clears,
        audio,
        client,
        now,
        events,
    }
}
fn advance(r: &Rig, d: Duration) {
    *r.now.lock().unwrap() += d;
}

#[test]
fn play_sends_media_with_track_info() {
    let r = rig();
    r.audio
        .play(&PathBuf::from("/m/a.mp3"), Duration::from_secs(5))
        .unwrap();
    let c = r.client.casts.lock().unwrap();
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].url, "http://a/media/1");
    assert_eq!(c[0].cover_url.as_deref(), Some("http://a/cover/1"));
    assert_eq!(
        (
            c[0].title.as_str(),
            c[0].artist.as_str(),
            c[0].album.as_str()
        ),
        ("Titre", "Artiste", "Album")
    );
    assert_eq!(c[0].position_ms, 5000);
    assert_eq!(c[0].duration_ms, 200_000);
    assert!(c[0].playing);
}

#[test]
fn publish_failure_is_not_found() {
    struct No;
    impl MediaPublisher for No {
        fn publish(&self, _: &Path) -> Option<(String, Option<String>)> {
            None
        }
        fn clear(&self) {}
    }
    let a = RemoteAudio::without_thread(
        Arc::new(FakeClient::default()),
        Arc::new(No),
        Arc::new(FakeInfo),
        Box::new(|_| {}),
        Arc::new(Instant::now),
    );
    assert!(matches!(
        a.play(Path::new("/x"), Duration::ZERO),
        Err(DomainError::NotFound(_))
    ));
}

#[test]
fn position_extrapolates_while_playing_not_while_paused() {
    let r = rig();
    r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    r.client.statuses.lock().unwrap().push_back(Ok(status(
        CastState::Playing,
        10_000,
        "http://a/media/1",
    )));
    r.audio.poll_once();
    advance(&r, Duration::from_millis(2500));
    assert_eq!(r.audio.position(), Duration::from_millis(12_500));
    r.client.statuses.lock().unwrap().push_back(Ok(status(
        CastState::Paused,
        12_000,
        "http://a/media/1",
    )));
    r.audio.poll_once();
    assert!(r.audio.is_paused() && !r.audio.is_playing());
    advance(&r, Duration::from_secs(5));
    assert_eq!(r.audio.position(), Duration::from_millis(12_000));
}

#[test]
fn ended_status_finishes_the_track() {
    let r = rig();
    r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    assert!(!r.audio.is_finished());
    r.client.statuses.lock().unwrap().push_back(Ok(status(
        CastState::Ended,
        200_000,
        "http://a/media/1",
    )));
    r.audio.poll_once();
    assert!(r.audio.is_finished());
}

#[test]
fn three_failed_polls_emit_lost_once() {
    let r = rig();
    r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    for _ in 0..6 {
        r.audio.poll_once();
    }
    assert_eq!(*r.events.lock().unwrap(), vec![RemoteEvent::Lost]);
    assert!(r.audio.pause().is_err());
    assert!(!r.audio.is_finished());
}

#[test]
fn two_failures_then_success_do_not_emit() {
    let r = rig();
    r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    r.audio.poll_once();
    r.audio.poll_once();
    r.client.statuses.lock().unwrap().push_back(Ok(status(
        CastState::Playing,
        1,
        "http://a/media/1",
    )));
    r.audio.poll_once();
    r.audio.poll_once();
    r.audio.poll_once();
    assert!(r.events.lock().unwrap().is_empty());
}

#[test]
fn foreign_track_url_emits_taken_over() {
    let r = rig();
    r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    r.client.statuses.lock().unwrap().push_back(Ok(status(
        CastState::Playing,
        0,
        "http://other/media/9",
    )));
    r.audio.poll_once();
    r.audio.poll_once();
    assert_eq!(*r.events.lock().unwrap(), vec![RemoteEvent::TakenOver]);
}

#[test]
fn shutdown_is_idempotent_and_leaves_manual_polls_working() {
    let r = rig();
    r.audio.shutdown();
    r.audio.shutdown();
    r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    r.client.statuses.lock().unwrap().push_back(Ok(status(
        CastState::Ended,
        0,
        "http://a/media/1",
    )));
    r.audio.poll_once();
    assert!(r.audio.is_finished());
}

/// Rig dont le publisher donne une URL différente à chaque `publish`.
struct SeqPublisher(AtomicUsize);
impl MediaPublisher for SeqPublisher {
    fn publish(&self, _: &Path) -> Option<(String, Option<String>)> {
        let n = self.0.fetch_add(1, Ordering::SeqCst) + 1;
        Some((format!("http://a/media/{n}"), None))
    }
    fn clear(&self) {}
}

#[test]
fn stale_status_in_flight_during_play_is_ignored() {
    let client = Arc::new(FakeClient::default());
    let events = Arc::new(Mutex::new(Vec::new()));
    let e = events.clone();
    let audio = RemoteAudio::without_thread(
        client.clone(),
        Arc::new(SeqPublisher(AtomicUsize::new(0))),
        Arc::new(FakeInfo),
        Box::new(move |ev| e.lock().unwrap().push(ev)),
        Arc::new(Instant::now),
    );
    audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    // Le statut de A (terminé) est en vol quand B est lancé.
    client.statuses.lock().unwrap().push_back(Ok(status(
        CastState::Ended,
        200_000,
        "http://a/media/1",
    )));
    let a2 = audio.clone();
    *client.hook.lock().unwrap() = Some(Box::new(move || {
        a2.play(Path::new("/m/b.mp3"), Duration::ZERO).unwrap();
    }));
    audio.poll_once();
    assert!(events.lock().unwrap().is_empty(), "no false TakenOver");
    assert!(!audio.is_finished(), "no stale Ended");
    assert!(audio.is_playing());
}

#[test]
fn stale_status_in_flight_during_seek_is_ignored() {
    let r = rig();
    r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    r.client.statuses.lock().unwrap().push_back(Ok(status(
        CastState::Playing,
        1_000,
        "http://a/media/1",
    )));
    let a2 = r.audio.clone();
    *r.client.hook.lock().unwrap() = Some(Box::new(move || {
        a2.seek(Duration::from_secs(90)).unwrap();
    }));
    r.audio.poll_once();
    assert_eq!(r.audio.position(), Duration::from_secs(90));
}

#[test]
fn stop_clears_publisher_and_controls_carry_units() {
    let r = rig();
    r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    r.audio.seek(Duration::from_millis(12_345)).unwrap();
    r.audio.set_volume(0.5).unwrap();
    let before = r.clears.load(Ordering::SeqCst);
    r.audio.stop().unwrap();
    assert!(r.clears.load(Ordering::SeqCst) > before);
    let c = r.client.controls.lock().unwrap();
    assert_eq!(c[0].value, Some(12_345.0));
    assert_eq!(c[1].value, Some(0.5));
}

#[test]
fn failed_cast_clears_publisher() {
    let r = rig();
    r.client.fail_cast.store(true, Ordering::SeqCst);
    let before = r.clears.load(Ordering::SeqCst);
    assert!(r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO).is_err());
    assert!(r.clears.load(Ordering::SeqCst) > before);
}

#[test]
fn position_is_capped_at_duration() {
    let r = rig();
    r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap(); // 200 s
    advance(&r, Duration::from_secs(500));
    assert_eq!(r.audio.position(), Duration::from_secs(200));
}

#[derive(Default)]
struct Counting(AtomicUsize);
impl AudioPort for Counting {
    fn play(&self, _: &Path, _: Duration) -> Result<(), DomainError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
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
    fn seek(&self, _: Duration) -> Result<(), DomainError> {
        Ok(())
    }
    fn set_volume(&self, _: f32) -> Result<(), DomainError> {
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

#[test]
fn switchable_delegates_to_current_output() {
    let local = Arc::new(Counting::default());
    let remote = Arc::new(Counting::default());
    let sw = SwitchableAudio::new(local.clone());
    assert!(!sw.is_remote());
    sw.play(Path::new("/a"), Duration::ZERO).unwrap();
    sw.set_output(remote.clone());
    assert!(sw.is_remote());
    sw.play(Path::new("/b"), Duration::ZERO).unwrap();
    assert_eq!(local.0.load(Ordering::SeqCst), 1);
    assert_eq!(remote.0.load(Ordering::SeqCst), 1);
    sw.set_output(sw.local());
    assert!(!sw.is_remote());
}

#[test]
fn poll_during_cast_of_next_track_does_not_emit_taken_over() {
    let client = Arc::new(FakeClient::default());
    let events = Arc::new(Mutex::new(Vec::new()));
    let e = events.clone();
    let audio = RemoteAudio::without_thread(
        client.clone(),
        Arc::new(SeqPublisher(AtomicUsize::new(0))),
        Arc::new(FakeInfo),
        Box::new(move |ev| e.lock().unwrap().push(ev)),
        Arc::new(Instant::now),
    );
    audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    // Pendant l'envoi de B, le récepteur répond encore avec A.
    client.statuses.lock().unwrap().push_back(Ok(status(
        CastState::Playing,
        5_000,
        "http://a/media/1",
    )));
    let a2 = audio.clone();
    *client.cast_hook.lock().unwrap() = Some(Box::new(move || a2.poll_once()));
    audio.play(Path::new("/m/b.mp3"), Duration::ZERO).unwrap();
    assert!(events.lock().unwrap().is_empty(), "no false TakenOver");
    assert!(audio.is_playing());
}

#[test]
fn volume_and_pause_do_not_suppress_lost_detection() {
    let r = rig();
    r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    for _ in 0..3 {
        let a2 = r.audio.clone();
        *r.client.hook.lock().unwrap() = Some(Box::new(move || {
            a2.set_volume(0.3).unwrap();
            a2.pause().unwrap();
            a2.resume().unwrap();
        }));
        r.audio.poll_once();
    }
    assert_eq!(*r.events.lock().unwrap(), vec![RemoteEvent::Lost]);
}

fn stopped_status() -> CastStatus {
    CastStatus {
        state: CastState::Stopped,
        position_ms: 0,
        volume: 1.0,
        track_url: None,
        error: None,
    }
}

#[test]
fn receiver_stopping_emits_stopped_once_and_keeps_position() {
    let r = rig();
    r.audio
        .play(Path::new("/m/a.mp3"), Duration::from_secs(30))
        .unwrap();
    r.client
        .statuses
        .lock()
        .unwrap()
        .push_back(Ok(stopped_status()));
    r.audio.poll_once();
    r.audio.poll_once();
    assert_eq!(*r.events.lock().unwrap(), vec![RemoteEvent::Stopped]);
    assert_eq!(r.audio.position(), Duration::from_secs(30));
}

#[test]
fn our_track_dropped_by_the_receiver_is_stopped() {
    let r = rig();
    r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    r.client.statuses.lock().unwrap().push_back(Ok(status(
        CastState::Stopped,
        0,
        "http://a/media/1",
    )));
    r.audio.poll_once();
    assert_eq!(*r.events.lock().unwrap(), vec![RemoteEvent::Stopped]);
}

#[test]
fn receiver_error_emits_failed() {
    let r = rig();
    r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    let mut s = status(CastState::Error, 0, "http://a/media/1");
    s.error = Some("téléchargement impossible".into());
    r.client.statuses.lock().unwrap().push_back(Ok(s));
    r.audio.poll_once();
    assert_eq!(*r.events.lock().unwrap(), vec![RemoteEvent::Failed]);
}

#[test]
fn nothing_cast_and_receiver_idle_is_no_event() {
    let r = rig();
    r.client
        .statuses
        .lock()
        .unwrap()
        .push_back(Ok(stopped_status()));
    r.audio.poll_once();
    assert!(r.events.lock().unwrap().is_empty());
}

#[test]
fn pause_and_resume_on_the_receiver_are_reported() {
    let r = rig();
    r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    for st in [CastState::Playing, CastState::Paused, CastState::Playing] {
        r.client
            .statuses
            .lock()
            .unwrap()
            .push_back(Ok(status(st, 1_000, "http://a/media/1")));
        r.audio.poll_once();
    }
    assert_eq!(
        *r.events.lock().unwrap(),
        vec![RemoteEvent::Paused, RemoteEvent::Resumed]
    );
}

#[test]
fn status_in_flight_during_our_pause_is_not_reported() {
    let r = rig();
    r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    // Demandé avant la pause : le récepteur jouait encore.
    r.client.statuses.lock().unwrap().push_back(Ok(status(
        CastState::Playing,
        1_000,
        "http://a/media/1",
    )));
    let a2 = r.audio.clone();
    *r.client.hook.lock().unwrap() = Some(Box::new(move || a2.pause().unwrap()));
    r.audio.poll_once();
    assert!(r.events.lock().unwrap().is_empty());
    assert!(r.audio.is_paused(), "our pause stands");
}
