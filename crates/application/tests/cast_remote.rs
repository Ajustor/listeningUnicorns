use application::cast::{
    content_type_of, MediaPublisher, RemoteAudio, RemoteEvent, SwitchableAudio, TrackInfo, REFUSED,
    UNSUPPORTED,
};
use application::ports::audio_port::AudioPort;
use application::ports::cast_port::{CastClientPort, DEVICE_REFUSAL};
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
    /// `cast()` answered by the device with a refusal (LOAD_FAILED).
    refuse_cast: std::sync::atomic::AtomicBool,
    status_calls: AtomicUsize,
    /// Appelé au milieu de `cast()`.
    cast_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Appelé au milieu de `status()`, après avoir pris la réponse.
    hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// URL de chaque suivant annoncé (`None` : plus de suivant).
    nexts: Mutex<Vec<Option<String>>>,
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
        if self.refuse_cast.load(Ordering::SeqCst) {
            return Err(format!("{DEVICE_REFUSAL} (LOAD_FAILED)"));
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
    fn set_next(&self, next: Option<&CastMedia>) -> Result<(), String> {
        self.nexts.lock().unwrap().push(next.map(|m| m.url.clone()));
        Err("ignored".into())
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

/// Publisher façon Chromecast : une URL par fichier, formats de la table seulement.
struct PathPublisher;
impl MediaPublisher for PathPublisher {
    fn publish(&self, p: &Path) -> Option<(String, Option<String>)> {
        Some((url_of(p.to_str().unwrap()), None))
    }
    fn clear(&self) {}
    fn content_type(&self, p: &Path) -> Option<String> {
        content_type_of(p).map(Into::into)
    }
}
fn url_of(p: &str) -> String {
    format!("http://a/media{p}")
}

fn chained(refusals: bool) -> Rig {
    let client = Arc::new(FakeClient::default());
    let now = Arc::new(Mutex::new(Instant::now()));
    let events = Arc::new(Mutex::new(Vec::new()));
    let (n, e) = (now.clone(), events.clone());
    let audio = RemoteAudio::without_thread(
        client.clone(),
        Arc::new(PathPublisher),
        Arc::new(FakeInfo),
        Box::new(move |ev| e.lock().unwrap().push(ev)),
        Arc::new(move || *n.lock().unwrap()),
    );
    audio.set_refusals(refusals);
    Rig {
        clears: Arc::new(AtomicUsize::new(0)),
        audio,
        client,
        now,
        events,
    }
}
fn push(r: &Rig, state: CastState, path: &str) {
    r.client
        .statuses
        .lock()
        .unwrap()
        .push_back(Ok(status(state, 1_000, &url_of(path))));
}
fn events(r: &Rig) -> Vec<RemoteEvent> {
    r.events.lock().unwrap().clone()
}

#[test]
fn content_types_follow_the_table() {
    for (f, t) in [
        ("a.MP3", Some("audio/mpeg")),
        ("a.m4a", Some("audio/mp4")),
        ("a.aac", Some("audio/mp4")),
        ("a.flac", Some("audio/flac")),
        ("a.ogg", Some("audio/ogg")),
        ("a.oga", Some("audio/ogg")),
        ("a.Opus", Some("audio/ogg")),
        ("a.wav", Some("audio/wav")),
        ("a.wma", None),
        ("a", None),
    ] {
        assert_eq!(content_type_of(Path::new(f)), t, "{f}");
    }
}

#[test]
fn play_sends_the_known_next() {
    let r = chained(false);
    r.audio.set_next(Some(Path::new("/m/b.flac")));
    r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    let c = r.client.casts.lock().unwrap();
    assert_eq!(c[0].url, url_of("/m/a.mp3"));
    assert_eq!(c[0].content_type.as_deref(), Some("audio/mpeg"));
    assert_eq!(c[0].next_url, Some(url_of("/m/b.flac")));
    assert_eq!(c[0].next_content_type.as_deref(), Some("audio/flac"));
}

#[test]
fn listening_unicorns_publisher_accepts_everything() {
    let r = rig();
    r.audio.set_next(Some(Path::new("/m/b.wma")));
    r.audio.play(Path::new("/m/a.xyz"), Duration::ZERO).unwrap();
    let c = r.client.casts.lock().unwrap();
    assert_eq!(c[0].content_type.as_deref(), Some("audio/mpeg"));
    assert_eq!(c[0].next_content_type.as_deref(), Some("audio/mpeg"));
}

#[test]
fn set_next_forwards_to_the_client() {
    let r = chained(false);
    // Rien de chargé : gardé pour la LOAD, pas transmis.
    r.audio.set_next(Some(Path::new("/m/b.mp3")));
    assert!(r.client.nexts.lock().unwrap().is_empty());
    r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    r.audio.set_next(Some(Path::new("/m/c.mp3")));
    r.audio.set_next(Some(Path::new("/m/x.wma")));
    r.audio.set_next(None);
    assert_eq!(
        *r.client.nexts.lock().unwrap(),
        vec![Some(url_of("/m/c.mp3")), None, None]
    );
}

#[test]
fn device_advancing_to_next_is_not_a_takeover() {
    let r = chained(false);
    r.audio.set_next(Some(Path::new("/m/b.mp3")));
    r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    push(&r, CastState::Playing, "/m/a.mp3");
    r.audio.poll_once();
    push(&r, CastState::Playing, "/m/b.mp3");
    r.audio.poll_once();
    push(&r, CastState::Playing, "/m/b.mp3");
    r.audio.poll_once();
    assert!(events(&r).is_empty());
    assert!(r.audio.is_finished());
}

#[test]
fn play_of_that_next_is_adopted_without_sending() {
    let r = chained(false);
    r.audio.set_next(Some(Path::new("/m/b.mp3")));
    r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    push(&r, CastState::Playing, "/m/b.mp3");
    r.audio.poll_once();
    // Le lecteur annonce le suivant du suivant, puis joue le suivant.
    r.audio.set_next(Some(Path::new("/m/c.mp3")));
    r.audio.play(Path::new("/m/b.mp3"), Duration::ZERO).unwrap();
    assert_eq!(r.client.casts.lock().unwrap().len(), 1, "no LOAD");
    assert_eq!(
        *r.client.nexts.lock().unwrap(),
        vec![Some(url_of("/m/c.mp3"))]
    );
    assert!(r.audio.is_playing() && !r.audio.is_finished());
    push(&r, CastState::Playing, "/m/b.mp3");
    r.audio.poll_once();
    assert!(events(&r).is_empty());
    // Et b enchaîne à son tour sur c.
    push(&r, CastState::Playing, "/m/c.mp3");
    r.audio.poll_once();
    assert!(events(&r).is_empty());
    assert!(r.audio.is_finished());
}

#[test]
fn skipping_while_next_is_queued_loads_the_chosen_track() {
    let r = chained(false);
    r.audio.set_next(Some(Path::new("/m/b.mp3")));
    r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    r.audio.set_next(Some(Path::new("/m/e.mp3")));
    r.audio.play(Path::new("/m/d.mp3"), Duration::ZERO).unwrap();
    {
        let c = r.client.casts.lock().unwrap();
        assert_eq!(c.len(), 2);
        assert_eq!(c[1].url, url_of("/m/d.mp3"));
        assert_eq!(c[1].next_url, Some(url_of("/m/e.mp3")));
    }
    // Le récepteur est passé à e tout seul, puis on choisit f : LOAD de f.
    push(&r, CastState::Playing, "/m/e.mp3");
    r.audio.poll_once();
    r.audio.set_next(None);
    r.audio.play(Path::new("/m/f.mp3"), Duration::ZERO).unwrap();
    let c = r.client.casts.lock().unwrap();
    assert_eq!(c.len(), 3);
    assert_eq!(c[2].url, url_of("/m/f.mp3"));
    assert_eq!(c[2].next_url, None);
    drop(c);
    // e n'est plus « déjà joué là-bas » : le revoir est une prise.
    push(&r, CastState::Playing, "/m/e.mp3");
    r.audio.poll_once();
    assert_eq!(events(&r), vec![RemoteEvent::TakenOver]);
}

#[test]
fn unsupported_format_fails_before_sending() {
    let r = chained(false);
    match r.audio.play(Path::new("/m/a.wma"), Duration::ZERO) {
        Err(DomainError::Audio(m)) => assert_eq!(m, UNSUPPORTED),
        other => panic!("{other:?}"),
    }
    assert!(r.client.casts.lock().unwrap().is_empty());
    // Un suivant non diffusable n'est pas annoncé.
    r.audio.set_next(Some(Path::new("/m/b.wma")));
    r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    let c = r.client.casts.lock().unwrap();
    assert_eq!(c[0].next_url, None);
    assert_eq!(c[0].next_content_type, None);
}

#[test]
fn taken_over_state_is_a_takeover() {
    let r = chained(false);
    r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    push(&r, CastState::TakenOver, "/m/a.mp3");
    r.audio.poll_once();
    r.audio.poll_once();
    assert_eq!(events(&r), vec![RemoteEvent::TakenOver]);
    assert!(r.audio.pause().is_err());
}

#[test]
fn refusal_skips_then_three_stop() {
    let r = chained(true);
    for (i, p) in ["/m/a.mp3", "/m/b.mp3"].into_iter().enumerate() {
        r.audio.play(Path::new(p), Duration::ZERO).unwrap();
        push(&r, CastState::Error, p);
        r.audio.poll_once();
        // Le récepteur redit l'erreur : un seul refus par morceau.
        push(&r, CastState::Error, p);
        r.audio.poll_once();
        assert_eq!(events(&r), vec![RemoteEvent::Refused; i + 1]);
        assert!(r.audio.is_finished());
    }
    r.audio.play(Path::new("/m/c.mp3"), Duration::ZERO).unwrap();
    push(&r, CastState::Error, "/m/c.mp3");
    r.audio.poll_once();
    assert_eq!(
        events(&r),
        vec![
            RemoteEvent::Refused,
            RemoteEvent::Refused,
            RemoteEvent::Failed
        ]
    );
    assert!(!r.audio.is_finished());
    assert!(r.audio.pause().is_err());
}

#[test]
fn playing_resets_the_refusal_count() {
    let r = chained(true);
    let refuse = |p: &str| {
        r.audio.play(Path::new(p), Duration::ZERO).unwrap();
        push(&r, CastState::Error, p);
        r.audio.poll_once();
    };
    refuse("/m/a.mp3");
    refuse("/m/b.mp3");
    r.audio.play(Path::new("/m/c.mp3"), Duration::ZERO).unwrap();
    push(&r, CastState::Playing, "/m/c.mp3");
    r.audio.poll_once();
    refuse("/m/d.mp3");
    refuse("/m/e.mp3");
    assert_eq!(events(&r), vec![RemoteEvent::Refused; 4]);
}

#[test]
fn loading_too_long_is_a_refusal() {
    let r = chained(true);
    r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    advance(&r, Duration::from_secs(20));
    push(&r, CastState::Loading, "/m/a.mp3");
    r.audio.poll_once();
    assert!(events(&r).is_empty());
    advance(&r, Duration::from_secs(11));
    push(&r, CastState::Loading, "/m/a.mp3");
    r.audio.poll_once();
    assert_eq!(events(&r), vec![RemoteEvent::Refused]);
    assert!(r.audio.is_finished());
}

#[test]
fn loading_is_not_bounded_without_refusals() {
    // Un listeningUnicorns rapporte `Loading` tant qu'il télécharge.
    let r = chained(false);
    r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    advance(&r, Duration::from_secs(120));
    push(&r, CastState::Loading, "/m/a.mp3");
    r.audio.poll_once();
    assert!(events(&r).is_empty());
    assert!(r.audio.is_playing());
}

#[test]
fn buffering_after_playing_is_not_bounded() {
    let r = chained(true);
    r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    push(&r, CastState::Playing, "/m/a.mp3");
    r.audio.poll_once();
    advance(&r, Duration::from_secs(60));
    push(&r, CastState::Loading, "/m/a.mp3");
    r.audio.poll_once();
    assert!(events(&r).is_empty());
}

#[test]
fn reported_volume_follows_status() {
    let r = chained(false);
    assert_eq!(r.audio.reported_volume(), None);
    r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    for v in [0.5, 0.505, 0.8] {
        let mut s = status(CastState::Playing, 1_000, &url_of("/m/a.mp3"));
        s.volume = v;
        r.client.statuses.lock().unwrap().push_back(Ok(s));
        r.audio.poll_once();
        assert_eq!(r.audio.reported_volume(), Some(v));
    }
    // Le premier relevé sert de base ; 0,005 est sous le seuil.
    assert_eq!(events(&r), vec![RemoteEvent::Volume]);
}

/// Publisher qui donne un jeton neuf à chaque publication, comme le hub.
struct TokenPublisher(AtomicUsize);
impl MediaPublisher for TokenPublisher {
    fn publish(&self, p: &Path) -> Option<(String, Option<String>)> {
        let n = self.0.fetch_add(1, Ordering::SeqCst);
        Some((format!("{}?t={n}", url_of(p.to_str().unwrap())), None))
    }
    fn clear(&self) {}
}

#[test]
fn next_replaced_while_device_advances_is_still_ours() {
    let r = chained(false);
    r.audio.set_next(Some(Path::new("/m/b.mp3")));
    r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    // b est parti dans la LOAD ; le lecteur change le suivant (aléatoire)…
    r.audio.set_next(Some(Path::new("/m/x.mp3")));
    // …mais le récepteur était déjà passé à b.
    push(&r, CastState::Playing, "/m/b.mp3");
    r.audio.poll_once();
    assert!(events(&r).is_empty(), "no false TakenOver");
    assert!(r.audio.is_finished());
    r.audio.set_next(Some(Path::new("/m/c.mp3")));
    r.audio.play(Path::new("/m/b.mp3"), Duration::ZERO).unwrap();
    assert_eq!(r.client.casts.lock().unwrap().len(), 1, "b adopted");
    assert!(r.audio.is_playing());
}

#[test]
fn playing_the_announced_next_reuses_its_url() {
    let client = Arc::new(FakeClient::default());
    let audio = RemoteAudio::without_thread(
        client.clone(),
        Arc::new(TokenPublisher(AtomicUsize::new(0))),
        Arc::new(FakeInfo),
        Box::new(|_| {}),
        Arc::new(Instant::now),
    );
    audio.set_next(Some(Path::new("/m/b.mp3")));
    audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    audio.set_next(Some(Path::new("/m/c.mp3")));
    audio.play(Path::new("/m/b.mp3"), Duration::ZERO).unwrap();
    let c = client.casts.lock().unwrap();
    assert_eq!(c.len(), 2);
    assert_eq!(
        Some(c[1].url.clone()),
        c[0].next_url,
        "same token: prefetch used"
    );
    assert_ne!(c[1].next_url, Some(c[1].url.clone()));
}

#[test]
fn repeat_one_next_gets_its_own_url() {
    let client = Arc::new(FakeClient::default());
    let audio = RemoteAudio::without_thread(
        client.clone(),
        Arc::new(TokenPublisher(AtomicUsize::new(0))),
        Arc::new(FakeInfo),
        Box::new(|_| {}),
        Arc::new(Instant::now),
    );
    audio.set_next(Some(Path::new("/m/a.mp3")));
    audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    let c = client.casts.lock().unwrap();
    assert!(c[0].next_url.is_some());
    assert_ne!(c[0].next_url, Some(c[0].url.clone()));
}

#[test]
fn unsupported_play_keeps_the_chained_track() {
    let r = chained(false);
    r.audio.set_next(Some(Path::new("/m/b.mp3")));
    r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    push(&r, CastState::Playing, "/m/b.mp3");
    r.audio.poll_once();
    assert!(r.audio.play(Path::new("/m/z.wma"), Duration::ZERO).is_err());
    push(&r, CastState::Playing, "/m/b.mp3");
    r.audio.poll_once();
    assert!(events(&r).is_empty(), "no false TakenOver");
}

/// A device whose queue requests take a while (a Chromecast: several round
/// trips); it always plays the last media loaded.
#[derive(Default)]
struct SlowQueueClient {
    casts: Mutex<Vec<CastMedia>>,
    nexts: Mutex<Vec<Option<String>>>,
}
impl CastClientPort for SlowQueueClient {
    fn cast(&self, m: &CastMedia) -> Result<(), String> {
        self.casts.lock().unwrap().push(m.clone());
        Ok(())
    }
    fn control(&self, _: &CastControl) -> Result<(), String> {
        Ok(())
    }
    fn status(&self) -> Result<CastStatus, String> {
        let url = self.casts.lock().unwrap().last().map(|m| m.url.clone());
        Ok(CastStatus {
            state: CastState::Playing,
            position_ms: 0,
            volume: 1.0,
            track_url: url,
            error: None,
        })
    }
    fn set_next(&self, next: Option<&CastMedia>) -> Result<(), String> {
        std::thread::sleep(Duration::from_millis(300));
        self.nexts.lock().unwrap().push(next.map(|m| m.url.clone()));
        Ok(())
    }
}

fn slow_rig() -> (Arc<RemoteAudio>, Arc<SlowQueueClient>) {
    let client = Arc::new(SlowQueueClient::default());
    let audio = RemoteAudio::new(
        client.clone(),
        Arc::new(TokenPublisher(AtomicUsize::new(0))),
        Arc::new(FakeInfo),
        Box::new(|_| {}),
    );
    (audio, client)
}

fn wait_for(what: &str, done: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn set_next_does_not_wait_for_the_device_and_the_last_wins() {
    let (audio, client) = slow_rig();
    audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    let t = Instant::now();
    audio.set_next(Some(Path::new("/m/b.mp3")));
    audio.set_next(Some(Path::new("/m/c.mp3")));
    audio.set_next(Some(Path::new("/m/d.mp3")));
    assert!(
        t.elapsed() < Duration::from_millis(200),
        "{:?}",
        t.elapsed()
    );
    wait_for("the last next", || {
        let nexts = client.nexts.lock().unwrap();
        nexts
            .last()
            .is_some_and(|u| u.as_deref().is_some_and(|u| u.contains("d.mp3")))
    });
    std::thread::sleep(Duration::from_millis(400));
    let nexts = client.nexts.lock().unwrap().clone();
    // The one on its way when the others came (b, or c if the worker
    // started late) may have left; never both; d is the last.
    assert!(nexts.len() <= 2, "{nexts:?}");
    assert!(nexts.last().unwrap().as_deref().unwrap().contains("d.mp3"));
}

#[test]
fn next_requested_before_a_load_leaves_with_it() {
    let (audio, client) = slow_rig();
    audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    audio.set_next(Some(Path::new("/m/b.mp3")));
    // b on its way, c waiting: the LOAD of x carries c, which is not sent alone.
    std::thread::sleep(Duration::from_millis(50));
    audio.set_next(Some(Path::new("/m/c.mp3")));
    audio.play(Path::new("/m/x.mp3"), Duration::ZERO).unwrap();
    std::thread::sleep(Duration::from_millis(700));
    let nexts = client.nexts.lock().unwrap().clone();
    assert_eq!(nexts.len(), 1, "{nexts:?}");
    let casts = client.casts.lock().unwrap();
    assert_eq!(casts.len(), 2);
    let c_url = casts[1].next_url.clone().expect("c goes with the LOAD");
    assert!(c_url.contains("c.mp3"), "{c_url}");
}

#[test]
fn next_said_before_a_play_leaves_with_its_load() {
    let r = chained(false);
    r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    // Skipping to d: the player says d's next, then plays d.
    r.audio.set_next_before_play(Some(Path::new("/m/e.mp3")));
    r.audio.play(Path::new("/m/d.mp3"), Duration::ZERO).unwrap();
    assert!(
        r.client.nexts.lock().unwrap().is_empty(),
        "no queue edit before the LOAD"
    );
    let c = r.client.casts.lock().unwrap();
    assert_eq!(c[1].url, url_of("/m/d.mp3"));
    assert_eq!(c[1].next_url, Some(url_of("/m/e.mp3")));
}

#[test]
fn play_after_a_next_said_before_it_does_not_wait_for_the_queue() {
    let (audio, client) = slow_rig();
    audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    let t = Instant::now();
    audio.set_next_before_play(Some(Path::new("/m/e.mp3")));
    audio.play(Path::new("/m/d.mp3"), Duration::ZERO).unwrap();
    assert!(
        t.elapsed() < Duration::from_millis(200),
        "{:?}",
        t.elapsed()
    );
    std::thread::sleep(Duration::from_millis(500));
    assert!(client.nexts.lock().unwrap().is_empty());
    assert_eq!(client.casts.lock().unwrap().len(), 2);
}

#[test]
fn next_said_before_an_adopted_play_is_forwarded() {
    let r = chained(false);
    r.audio.set_next(Some(Path::new("/m/b.mp3")));
    r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    push(&r, CastState::Playing, "/m/b.mp3");
    r.audio.poll_once();
    r.audio.set_next_before_play(Some(Path::new("/m/c.mp3")));
    assert!(r.client.nexts.lock().unwrap().is_empty());
    r.audio.play(Path::new("/m/b.mp3"), Duration::ZERO).unwrap();
    assert_eq!(r.client.casts.lock().unwrap().len(), 1, "b adopted");
    assert_eq!(
        *r.client.nexts.lock().unwrap(),
        vec![Some(url_of("/m/c.mp3"))]
    );
}

/// Publisher that runs a hook while publishing (the window between the
/// adoption check and the LOAD).
struct HookPublisher(Mutex<Option<Box<dyn FnOnce() + Send>>>);
impl MediaPublisher for HookPublisher {
    fn publish(&self, p: &Path) -> Option<(String, Option<String>)> {
        let hook = self.0.lock().unwrap().take();
        if let Some(h) = hook {
            h();
        }
        Some((url_of(p.to_str().unwrap()), None))
    }
    fn clear(&self) {}
    fn content_type(&self, p: &Path) -> Option<String> {
        content_type_of(p).map(Into::into)
    }
}

#[test]
fn chaining_seen_during_a_load_is_not_adopted_later() {
    let client = Arc::new(FakeClient::default());
    let publisher = Arc::new(HookPublisher(Mutex::new(None)));
    let audio = RemoteAudio::without_thread(
        client.clone(),
        publisher.clone(),
        Arc::new(FakeInfo),
        Box::new(|_| {}),
        Arc::new(Instant::now),
    );
    audio.set_next(Some(Path::new("/m/b.mp3")));
    audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    // The user picks d; while it is being sent, the device moves on to b.
    let weak = Arc::downgrade(&audio);
    let c = client.clone();
    *publisher.0.lock().unwrap() = Some(Box::new(move || {
        c.statuses.lock().unwrap().push_back(Ok(status(
            CastState::Playing,
            0,
            &url_of("/m/b.mp3"),
        )));
        weak.upgrade().unwrap().poll_once();
    }));
    audio.set_next_before_play(None);
    audio.play(Path::new("/m/d.mp3"), Duration::ZERO).unwrap();
    client
        .statuses
        .lock()
        .unwrap()
        .push_back(Ok(status(CastState::Ended, 0, &url_of("/m/d.mp3"))));
    audio.poll_once();
    // b next, later: the LOAD replaced the device's queue, b is sent.
    audio.play(Path::new("/m/b.mp3"), Duration::ZERO).unwrap();
    let casts = client.casts.lock().unwrap();
    assert_eq!(casts.len(), 3, "b is loaded, not adopted");
    assert_eq!(casts[2].url, url_of("/m/b.mp3"));
}

#[test]
fn load_refused_is_a_refusal_then_three_stop() {
    let r = chained(true);
    r.client.refuse_cast.store(true, Ordering::SeqCst);
    for p in ["/m/a.mp3", "/m/b.mp3"] {
        match r.audio.play(Path::new(p), Duration::ZERO) {
            Err(DomainError::Audio(m)) => assert_eq!(m, REFUSED),
            other => panic!("{other:?}"),
        }
        assert!(r.audio.is_finished());
    }
    assert!(events(&r).is_empty());
    match r.audio.play(Path::new("/m/c.mp3"), Duration::ZERO) {
        Err(DomainError::Audio(m)) => assert_ne!(m, REFUSED),
        other => panic!("{other:?}"),
    }
    assert_eq!(events(&r), vec![RemoteEvent::Failed]);
    assert!(r.audio.pause().is_err());
}

#[test]
fn load_refused_counts_with_refusals_while_playing() {
    let r = chained(true);
    r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    push(&r, CastState::Error, "/m/a.mp3");
    r.audio.poll_once();
    r.client.refuse_cast.store(true, Ordering::SeqCst);
    let _ = r.audio.play(Path::new("/m/b.mp3"), Duration::ZERO);
    let _ = r.audio.play(Path::new("/m/c.mp3"), Duration::ZERO);
    assert_eq!(events(&r), vec![RemoteEvent::Refused, RemoteEvent::Failed]);
}

#[test]
fn load_refused_without_refusals_or_transport_error_is_a_plain_error() {
    let r = chained(false);
    r.client.refuse_cast.store(true, Ordering::SeqCst);
    match r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO) {
        Err(DomainError::Audio(m)) => assert!(m.starts_with(DEVICE_REFUSAL), "{m}"),
        other => panic!("{other:?}"),
    }
    let r = chained(true);
    r.client.fail_cast.store(true, Ordering::SeqCst);
    for _ in 0..4 {
        match r.audio.play(Path::new("/m/a.mp3"), Duration::ZERO) {
            Err(DomainError::Audio(m)) => assert_eq!(m, "refused"),
            other => panic!("{other:?}"),
        }
    }
    assert!(events(&r).is_empty(), "transport errors are not refusals");
}

struct ShareOf;
impl MediaPublisher for ShareOf {
    fn publish(&self, _: &Path) -> Option<(String, Option<String>)> {
        Some(("http://a/media/1".into(), None))
    }
    fn clear(&self) {}
    fn received_share(&self, path: &Path) -> Option<f64> {
        (path == Path::new("a.mp3")).then_some(0.25)
    }
}

#[test]
fn received_share_follows_the_published_file() {
    let a = RemoteAudio::without_thread(
        Arc::new(FakeClient::default()),
        Arc::new(ShareOf),
        Arc::new(FakeInfo),
        Box::new(|_| {}),
        Arc::new(Instant::now),
    );
    assert_eq!(a.received_share(), None);
    a.play(Path::new("a.mp3"), Duration::ZERO).unwrap();
    assert_eq!(a.received_share(), Some(0.25));
    a.play(Path::new("b.mp3"), Duration::ZERO).unwrap();
    assert_eq!(a.received_share(), None);
    a.play(Path::new("a.mp3"), Duration::ZERO).unwrap();
    assert_eq!(a.received_share(), Some(0.25));
    a.stop().unwrap();
    assert_eq!(a.received_share(), None);
}

struct SharePerPath;
impl MediaPublisher for SharePerPath {
    fn publish(&self, p: &Path) -> Option<(String, Option<String>)> {
        Some((url_of(&p.display().to_string()), None))
    }
    fn clear(&self) {}
    fn received_share(&self, path: &Path) -> Option<f64> {
        match path.to_str() {
            Some("/m/a.mp3") => Some(0.25),
            Some("/m/b.mp3") => Some(0.5),
            _ => None,
        }
    }
}

#[test]
fn received_share_follows_the_chained_next_before_its_play() {
    let client = Arc::new(FakeClient::default());
    let a = RemoteAudio::without_thread(
        client.clone(),
        Arc::new(SharePerPath),
        Arc::new(FakeInfo),
        Box::new(|_| {}),
        Arc::new(Instant::now),
    );
    a.set_next(Some(Path::new("/m/b.mp3")));
    a.play(Path::new("/m/a.mp3"), Duration::ZERO).unwrap();
    assert_eq!(a.received_share(), Some(0.25));
    client
        .statuses
        .lock()
        .unwrap()
        .push_back(Ok(status(CastState::Playing, 1_000, &url_of("/m/b.mp3"))));
    a.poll_once();
    assert_eq!(a.received_share(), Some(0.5));
    a.play(Path::new("/m/b.mp3"), Duration::ZERO).unwrap();
    assert_eq!(a.received_share(), Some(0.5));
}
