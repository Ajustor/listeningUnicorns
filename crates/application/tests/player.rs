//! Player use case against a fake audio backend and an in-memory library.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use application::ports::audio_port::AudioPort;
use application::usecases::player_usecase::PlayerUseCase;
use domain::entities::playback::SavedPlayback;
use domain::entities::player_state::{PlaybackStatus, RepeatMode};
use domain::entities::track::{Track, TrackId};
use domain::errors::DomainError;
use domain::repositories::track_repository::TrackRepository;

#[derive(Default)]
struct FakeAudio {
    finished: Mutex<bool>,
    heals: Mutex<usize>,
    played: Mutex<Vec<PathBuf>>,
    starts: Mutex<Vec<Duration>>,
    paused: Mutex<bool>,
    calls: Mutex<Vec<String>>,
    volumes: Mutex<Vec<f32>>,
    seeks: Mutex<Vec<Duration>>,
    /// What `received_share` answers.
    share: Mutex<Option<f64>>,
    /// `play` of this path fails, as a decoder on a file cut short would.
    broken: Mutex<Option<PathBuf>>,
    /// `play`, `seek` and `pause`, in the order they came.
    order: Mutex<Vec<&'static str>>,
}

impl AudioPort for FakeAudio {
    fn play(&self, path: &Path, start: Duration) -> Result<(), DomainError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("play {}", path.display()));
        if self.broken.lock().unwrap().as_deref() == Some(path) {
            return Err(DomainError::Audio("flux interrompu".into()));
        }
        self.order.lock().unwrap().push("play");
        self.played.lock().unwrap().push(path.to_path_buf());
        self.starts.lock().unwrap().push(start);
        *self.finished.lock().unwrap() = false;
        *self.paused.lock().unwrap() = false;
        Ok(())
    }
    fn pause(&self) -> Result<(), DomainError> {
        self.order.lock().unwrap().push("pause");
        *self.paused.lock().unwrap() = true;
        Ok(())
    }
    fn resume(&self) -> Result<(), DomainError> {
        Ok(())
    }
    fn stop(&self) -> Result<(), DomainError> {
        Ok(())
    }
    fn seek(&self, to: Duration) -> Result<(), DomainError> {
        self.order.lock().unwrap().push("seek");
        self.seeks.lock().unwrap().push(to);
        Ok(())
    }
    fn received_share(&self) -> Option<f64> {
        *self.share.lock().unwrap()
    }
    fn set_volume(&self, v: f32) -> Result<(), DomainError> {
        self.volumes.lock().unwrap().push(v);
        Ok(())
    }
    fn position(&self) -> Duration {
        Duration::from_secs(1)
    }
    fn is_playing(&self) -> bool {
        true
    }
    fn is_paused(&self) -> bool {
        false
    }
    fn is_finished(&self) -> bool {
        *self.finished.lock().unwrap()
    }
    fn heal(&self) {
        *self.heals.lock().unwrap() += 1;
    }
    fn set_next(&self, next: Option<&Path>) {
        let what = next.map_or("none".to_string(), |p| p.display().to_string());
        self.calls.lock().unwrap().push(format!("next {what}"));
    }
}

#[derive(Default)]
struct Repo(HashMap<TrackId, Track>);

impl TrackRepository for Repo {
    fn find_by_id(&self, id: &TrackId) -> Result<Option<Track>, DomainError> {
        Ok(self.0.get(id).cloned())
    }
    fn find_all(&self) -> Result<Vec<Track>, DomainError> {
        Ok(self.0.values().cloned().collect())
    }
    fn search(&self, _: &str) -> Result<Vec<Track>, DomainError> {
        Ok(vec![])
    }
    fn save(&mut self, t: Track) -> Result<(), DomainError> {
        self.0.insert(t.id.clone(), t);
        Ok(())
    }
    fn save_many(&mut self, ts: Vec<Track>) -> Result<(), DomainError> {
        for t in ts {
            self.save(t)?;
        }
        Ok(())
    }
    fn delete(&mut self, id: &TrackId) -> Result<(), DomainError> {
        self.0.remove(id);
        Ok(())
    }
    fn clear(&mut self) -> Result<(), DomainError> {
        self.0.clear();
        Ok(())
    }
    fn count(&self) -> Result<usize, DomainError> {
        Ok(self.0.len())
    }
}

fn setup(n: usize) -> (PlayerUseCase, Arc<FakeAudio>, Vec<TrackId>) {
    let mut repo = Repo::default();
    let ids = (0..n)
        .map(|i| {
            let t = Track::new(
                format!("t{i}"),
                "a",
                "b",
                PathBuf::from(format!("/m/{i}.mp3")),
            );
            let id = t.id.clone();
            repo.save(t).unwrap();
            id
        })
        .collect();
    let audio = Arc::new(FakeAudio::default());
    let repo: Arc<RwLock<dyn TrackRepository>> = Arc::new(RwLock::new(repo));
    (PlayerUseCase::new(audio.clone(), repo), audio, ids)
}

#[test]
fn play_queue_then_next_and_previous() {
    let (mut p, _, ids) = setup(3);
    p.play_queue(ids.clone(), 1).unwrap();
    assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[1]));
    assert_eq!(p.get_state().status, PlaybackStatus::Playing);
    p.skip_to_next().unwrap();
    assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[2]));
    p.previous().unwrap();
    assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[1]));
}

#[test]
fn end_of_queue_stops_but_keeps_last_track() {
    let (mut p, audio, ids) = setup(2);
    p.play_queue(ids.clone(), 1).unwrap();
    *audio.finished.lock().unwrap() = true;
    p.tick();
    assert_eq!(p.get_state().status, PlaybackStatus::Stopped);
    assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[1]));
    // Play again restarts it.
    p.toggle_play_pause().unwrap();
    assert_eq!(p.get_state().status, PlaybackStatus::Playing);
}

#[test]
fn repeat_all_wraps_and_repeat_one_replays() {
    let (mut p, audio, ids) = setup(2);
    p.cycle_repeat();
    assert_eq!(p.get_state().repeat, RepeatMode::All);
    p.play_queue(ids.clone(), 1).unwrap();
    *audio.finished.lock().unwrap() = true;
    p.tick();
    assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[0]));

    p.cycle_repeat();
    assert_eq!(p.get_state().repeat, RepeatMode::One);
    *audio.finished.lock().unwrap() = true;
    p.tick();
    assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[0]));
}

#[test]
fn shuffle_keeps_current_track_and_visits_all() {
    let (mut p, _, ids) = setup(10);
    p.play_queue(ids.clone(), 4).unwrap();
    p.toggle_shuffle();
    assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[4]));
    let mut seen = vec![ids[4].clone()];
    for _ in 0..9 {
        p.skip_to_next().unwrap();
        seen.push(p.get_state().current_track_id.clone().unwrap());
    }
    seen.sort_by_key(|t| t.0);
    let mut all = ids.clone();
    all.sort_by_key(|t| t.0);
    assert_eq!(seen, all);
}

#[test]
fn current_track_follows_the_queue() {
    let (mut p, _, ids) = setup(2);
    assert!(p.current_track().is_none());
    p.play_queue(ids.clone(), 0).unwrap();
    assert_eq!(p.current_track().unwrap().title, "t0");
    p.skip_to_next().unwrap();
    assert_eq!(p.current_track().unwrap().title, "t1");
}

#[test]
fn tick_lets_the_output_heal_only_while_playing() {
    let (mut p, audio, ids) = setup(2);
    p.play_queue(ids.clone(), 0).unwrap();
    p.tick();
    assert_eq!(*audio.heals.lock().unwrap(), 1);
    p.toggle_play_pause().unwrap(); // paused
    p.tick();
    assert_eq!(
        *audio.heals.lock().unwrap(),
        1,
        "a paused output is left alone"
    );
}

fn external(title: &str) -> Track {
    Track::new(title, "a", "b", PathBuf::from("/cast/x.mp3"))
}

#[test]
fn external_track_is_current_without_touching_the_queue() {
    let (mut p, audio, ids) = setup(2);
    p.play_queue(ids.clone(), 0).unwrap();
    p.play_external(external("cast"), Duration::from_secs(5), true)
        .unwrap();
    assert_eq!(p.current_track().unwrap().title, "cast");
    assert_eq!(p.external().unwrap().title, "cast");
    assert_eq!(p.get_state().status, PlaybackStatus::Playing);
    assert_eq!(p.queue().current(), Some(&ids[0]));
    assert_eq!(p.queue().len(), 2);
    assert_eq!(
        audio.played.lock().unwrap().last().unwrap(),
        &PathBuf::from("/cast/x.mp3")
    );
    p.play_external(external("paused"), Duration::ZERO, false)
        .unwrap();
    assert_eq!(p.get_state().status, PlaybackStatus::Paused);
}

#[test]
fn external_track_end_stops_without_advancing() {
    let (mut p, audio, ids) = setup(2);
    p.play_queue(ids.clone(), 0).unwrap();
    p.play_external(external("cast"), Duration::ZERO, true)
        .unwrap();
    *audio.finished.lock().unwrap() = true;
    p.tick();
    assert_eq!(p.get_state().status, PlaybackStatus::Stopped);
    assert_eq!(p.queue().current(), Some(&ids[0]));
    assert_eq!(audio.played.lock().unwrap().len(), 2, "queue not advanced");
    assert!(p.external().is_some());
}

#[test]
fn end_external_forgets_it() {
    let (mut p, _, _) = setup(2);
    p.end_external(); // no-op
    p.play_external(external("cast"), Duration::ZERO, true)
        .unwrap();
    p.end_external();
    assert!(p.external().is_none());
    assert_eq!(p.get_state().status, PlaybackStatus::Stopped);
    assert!(p.current_track().is_none());
}

#[test]
fn end_external_gives_back_the_local_track_paused_where_it_was() {
    let (mut p, audio, ids) = setup(2);
    p.play_queue(ids.clone(), 1).unwrap();
    p.seek(Duration::from_secs(40)).unwrap();
    p.play_external(external("cast"), Duration::from_secs(5), true)
        .unwrap();
    p.play_external(external("next"), Duration::ZERO, true)
        .unwrap();
    p.end_external();
    assert!(p.external().is_none());
    assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[1]));
    assert_eq!(p.get_state().status, PlaybackStatus::Paused);
    assert_eq!(p.get_state().position, Duration::from_secs(40));
    assert_eq!(p.queue().current(), Some(&ids[1]));
    // Loaded where it was, paused: play resumes it.
    assert_eq!(
        audio.played.lock().unwrap().last().unwrap(),
        &PathBuf::from("/m/1.mp3")
    );
    assert_eq!(
        audio.starts.lock().unwrap().last(),
        Some(&Duration::from_secs(40))
    );
    assert!(*audio.paused.lock().unwrap());
    p.toggle_play_pause().unwrap();
    assert_eq!(p.get_state().status, PlaybackStatus::Playing);
}

#[test]
fn local_track_played_during_the_cast_is_kept_after_it() {
    let (mut p, _, ids) = setup(2);
    p.play_queue(ids.clone(), 0).unwrap();
    p.play_external(external("cast"), Duration::ZERO, true)
        .unwrap();
    p.play_track(&ids[1]).unwrap();
    p.end_external(); // no cast track any more: nothing to do
    assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[1]));
    assert_eq!(p.get_state().status, PlaybackStatus::Playing);
}

#[test]
fn ended_external_track_is_rewound() {
    let (mut p, audio, _) = setup(1);
    p.play_external(external("cast"), Duration::from_secs(5), true)
        .unwrap();
    *audio.finished.lock().unwrap() = true;
    p.tick();
    assert_eq!(p.get_state().status, PlaybackStatus::Stopped);
    assert_eq!(p.get_state().position, Duration::ZERO);
}

fn calls(a: &FakeAudio) -> Vec<String> {
    a.calls.lock().unwrap().clone()
}

#[test]
fn play_announces_next_before_playing() {
    let (mut p, audio, ids) = setup(3);
    p.play_queue(ids, 0).unwrap();
    assert_eq!(calls(&audio), ["next /m/1.mp3", "play /m/0.mp3"]);
}

#[test]
fn last_track_announces_nothing() {
    let (mut p, audio, ids) = setup(3);
    p.play_queue(ids, 2).unwrap();
    assert_eq!(calls(&audio), ["next none", "play /m/2.mp3"]);
}

#[test]
fn repeat_all_announces_the_first() {
    let (mut p, audio, ids) = setup(3);
    p.cycle_repeat();
    p.play_queue(ids, 2).unwrap();
    assert_eq!(calls(&audio).last().unwrap(), "play /m/2.mp3");
    assert!(calls(&audio).contains(&"next /m/0.mp3".to_string()));
}

#[test]
fn repeat_one_announces_itself() {
    let (mut p, audio, ids) = setup(3);
    p.cycle_repeat();
    p.cycle_repeat();
    p.play_queue(ids, 1).unwrap();
    let c = calls(&audio);
    assert_eq!(&c[c.len() - 2..], ["next /m/1.mp3", "play /m/1.mp3"]);
}

#[test]
fn shuffle_announces_the_new_next() {
    let (mut p, audio, ids) = setup(6);
    p.play_queue(ids, 0).unwrap();
    p.toggle_shuffle();
    let next = p.queue().tracks()[1].clone();
    let last = calls(&audio).last().unwrap().clone();
    assert!(last.starts_with("next /m/"));
    let expected = (0..6)
        .map(|i| (TrackId::from_path(&PathBuf::from(format!("/m/{i}.mp3"))), i))
        .find(|(id, _)| *id == next)
        .unwrap()
        .1;
    assert_eq!(last, format!("next /m/{expected}.mp3"));
}

#[test]
fn follow_volume_changes_state_only() {
    let (mut p, audio, _) = setup(1);
    p.follow_volume(0.3);
    assert_eq!(p.get_state().volume, 0.3);
    assert!(audio.volumes.lock().unwrap().is_empty());
}

// --- Remote tracks, loading and enqueue ---

use application::ports::media_resolver_port::{MediaResolver, Resolved};
use domain::entities::source::{RemoteRef, SourceId};

/// Answers scripted by track title (`Pending` by default); records every call.
#[derive(Default)]
struct FakeResolver {
    answers: Mutex<HashMap<String, Resolved>>,
    /// Answers given once each, before `answers`.
    once: Mutex<HashMap<String, Vec<Resolved>>>,
    calls: Mutex<Vec<String>>,
}

impl FakeResolver {
    fn answer(&self, title: &str, r: Resolved) {
        self.answers.lock().unwrap().insert(title.to_string(), r);
    }
    fn answer_once(&self, title: &str, r: Resolved) {
        let mut once = self.once.lock().unwrap();
        once.entry(title.to_string()).or_default().push(r);
    }
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl MediaResolver for FakeResolver {
    fn resolve(&self, track: &Track) -> Resolved {
        self.calls
            .lock()
            .unwrap()
            .push(format!("resolve {}", track.title));
        let first = self
            .once
            .lock()
            .unwrap()
            .get_mut(&track.title)
            .filter(|q| !q.is_empty())
            .map(|q| q.remove(0));
        if let Some(r) = first {
            return r;
        }
        self.answers
            .lock()
            .unwrap()
            .get(&track.title)
            .cloned()
            .unwrap_or(Resolved::Pending)
    }
    fn prefetch(&self, next: Option<&Track>) {
        let what = next.map_or("none", |t| t.title.as_str());
        self.calls.lock().unwrap().push(format!("prefetch {what}"));
    }
}

/// One track per entry: `true` is remote (titled `r<i>`, no local file),
/// `false` local (`t<i>` at `/m/<i>.mp3`).
fn setup_mixed(
    remote: &[bool],
) -> (
    PlayerUseCase,
    Arc<FakeAudio>,
    Arc<FakeResolver>,
    Vec<TrackId>,
) {
    let mut repo = Repo::default();
    let ids = remote
        .iter()
        .enumerate()
        .map(|(i, &r)| {
            let t = if r {
                let mut t = Track::new(format!("r{i}"), "a", "b", PathBuf::new());
                t.id = TrackId::new();
                t.remote = Some(RemoteRef {
                    source: SourceId::new(),
                    item: format!("item{i}"),
                });
                t
            } else {
                Track::new(
                    format!("t{i}"),
                    "a",
                    "b",
                    PathBuf::from(format!("/m/{i}.mp3")),
                )
            };
            let id = t.id.clone();
            repo.save(t).unwrap();
            id
        })
        .collect();
    let audio = Arc::new(FakeAudio::default());
    let resolver = Arc::new(FakeResolver::default());
    let repo: Arc<RwLock<dyn TrackRepository>> = Arc::new(RwLock::new(repo));
    let mut p = PlayerUseCase::new(audio.clone(), repo);
    p.set_resolver(resolver.clone());
    (p, audio, resolver, ids)
}

/// Like `setup_mixed`, with the library kept for the test to change, and
/// every track 200 s long.
#[allow(clippy::type_complexity)]
fn setup_mixed_repo(
    remote: &[bool],
) -> (
    PlayerUseCase,
    Arc<FakeAudio>,
    Arc<FakeResolver>,
    Vec<TrackId>,
    Arc<RwLock<Repo>>,
) {
    let (p, audio, resolver, ids) = setup_mixed(remote);
    drop(p);
    let mut repo = Repo::default();
    for (i, (&r, id)) in remote.iter().zip(&ids).enumerate() {
        let mut t = if r {
            let mut t = Track::new(format!("r{i}"), "a", "b", PathBuf::new());
            t.remote = Some(RemoteRef {
                source: SourceId::new(),
                item: format!("item{i}"),
            });
            t
        } else {
            Track::new(
                format!("t{i}"),
                "a",
                "b",
                PathBuf::from(format!("/m/{i}.mp3")),
            )
        };
        t.id = id.clone();
        t.duration = Some(Duration::from_secs(200));
        repo.save(t).unwrap();
    }
    let repo = Arc::new(RwLock::new(repo));
    let dyn_repo: Arc<RwLock<dyn TrackRepository>> = repo.clone();
    let mut p = PlayerUseCase::new(audio.clone(), dyn_repo);
    p.set_resolver(resolver.clone());
    (p, audio, resolver, ids, repo)
}

fn played(a: &FakeAudio) -> Vec<PathBuf> {
    a.played.lock().unwrap().clone()
}

#[test]
fn remote_track_loads_then_plays_on_tick() {
    let (mut p, audio, resolver, ids) = setup_mixed(&[true]);
    p.play_queue(ids.clone(), 0).unwrap();
    let s = p.get_state();
    assert_eq!(s.current_track_id.as_ref(), Some(&ids[0]));
    assert_eq!(s.status, PlaybackStatus::Playing);
    assert!(s.loading);
    assert_eq!(s.position, Duration::ZERO);
    assert!(played(&audio).is_empty(), "nothing to play yet");

    p.tick();
    assert!(p.get_state().loading);
    assert!(played(&audio).is_empty());

    resolver.answer("r0", Resolved::Ready(PathBuf::from("/cache/r0.mp3")));
    p.tick();
    assert!(!p.get_state().loading);
    assert_eq!(p.get_state().status, PlaybackStatus::Playing);
    assert_eq!(played(&audio), [PathBuf::from("/cache/r0.mp3")]);
    assert_eq!(
        resolver
            .calls()
            .iter()
            .filter(|c| *c == "resolve r0")
            .count(),
        3
    );
}

#[test]
fn ready_remote_track_plays_at_once() {
    let (mut p, audio, resolver, ids) = setup_mixed(&[true]);
    resolver.answer("r0", Resolved::Ready(PathBuf::from("/cache/r0.mp3")));
    p.play_queue(ids, 0).unwrap();
    assert!(!p.get_state().loading);
    assert_eq!(played(&audio), [PathBuf::from("/cache/r0.mp3")]);
}

#[test]
fn failed_remote_track_skips_to_next_and_reports() {
    let (mut p, audio, resolver, ids) = setup_mixed(&[true, true, false]);
    resolver.answer(
        "r0",
        Resolved::Failed("r0 : lecture impossible (réseau)".into()),
    );
    p.play_queue(ids.clone(), 0).unwrap();
    // r0 failed at once: r1 is loading.
    assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[1]));
    assert!(p.get_state().loading);
    assert_eq!(
        p.take_error().as_deref(),
        Some("r0 : lecture impossible (réseau)")
    );
    assert_eq!(p.take_error(), None, "an error is reported once");

    // r1 fails while loading: the local t2 plays.
    resolver.answer(
        "r1",
        Resolved::Failed("r1 : lecture impossible (réseau)".into()),
    );
    p.tick();
    assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[2]));
    assert!(!p.get_state().loading);
    assert_eq!(p.get_state().status, PlaybackStatus::Playing);
    assert_eq!(played(&audio), [PathBuf::from("/m/2.mp3")]);
    assert_eq!(
        p.take_error().as_deref(),
        Some("r1 : lecture impossible (réseau)")
    );
}

#[test]
fn unplayable_ready_file_reports_the_resolver_verdict() {
    let (mut p, audio, resolver, ids) = setup_mixed(&[true, false]);
    let cached = PathBuf::from("/cache/r0.mp3");
    *audio.broken.lock().unwrap() = Some(cached.clone());
    resolver.answer_once("r0", Resolved::Ready(cached.clone()));
    resolver.answer("r0", Resolved::Failed("r0 : écoute indisponible".into()));
    p.play_queue(ids.clone(), 0).unwrap();
    assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[1]));
    assert_eq!(p.take_error().as_deref(), Some("r0 : écoute indisponible"));

    // Nothing more said by the resolver: the network is blamed, as before.
    let (mut p, audio, resolver, ids) = setup_mixed(&[true, false]);
    *audio.broken.lock().unwrap() = Some(cached.clone());
    resolver.answer("r0", Resolved::Ready(cached));
    p.play_queue(ids, 0).unwrap();
    assert_eq!(
        p.take_error().as_deref(),
        Some("r0 : lecture impossible (réseau)")
    );
}

#[test]
fn nothing_playable_stops_instead_of_looping() {
    let (mut p, audio, resolver, ids) = setup_mixed(&[true, true]);
    resolver.answer("r0", Resolved::Failed("r0 ko".into()));
    resolver.answer("r1", Resolved::Failed("r1 ko".into()));
    p.cycle_repeat(); // All
    p.play_queue(ids.clone(), 0).unwrap();
    assert_eq!(p.get_state().status, PlaybackStatus::Stopped);
    assert!(!p.get_state().loading);
    assert!(played(&audio).is_empty());
    assert!(p.take_error().is_some());

    p.cycle_repeat(); // One
    p.play_queue(ids, 0).unwrap();
    assert_eq!(p.get_state().status, PlaybackStatus::Stopped);
}

#[test]
fn pause_while_loading_waits() {
    let (mut p, audio, resolver, ids) = setup_mixed(&[true]);
    p.play_queue(ids, 0).unwrap();
    p.toggle_play_pause().unwrap();
    assert_eq!(p.get_state().status, PlaybackStatus::Paused);
    assert!(p.get_state().loading);

    resolver.answer("r0", Resolved::Ready(PathBuf::from("/cache/r0.mp3")));
    let asked = resolver.calls().len();
    p.tick();
    assert_eq!(resolver.calls().len(), asked, "paused: not asked again");
    assert!(played(&audio).is_empty(), "paused: nothing plays");

    p.toggle_play_pause().unwrap();
    assert_eq!(p.get_state().status, PlaybackStatus::Playing);
    assert!(played(&audio).is_empty(), "plays on the next tick");
    p.tick();
    assert_eq!(played(&audio), [PathBuf::from("/cache/r0.mp3")]);
    assert!(!p.get_state().loading);
}

#[test]
fn prefetch_is_told_the_next_remote_track() {
    let (mut p, audio, resolver, ids) = setup_mixed(&[false, true]);
    p.play_queue(ids, 0).unwrap();
    assert!(resolver.calls().contains(&"prefetch r1".to_string()));
    // A remote track has no local file to chain.
    assert_eq!(calls(&audio), ["next none", "play /m/0.mp3"]);
}

#[test]
fn enqueue_appends_without_interrupting() {
    let (mut p, audio, ids) = setup(4);
    p.play_queue(ids[..2].to_vec(), 1).unwrap();
    p.enqueue(ids[2..].to_vec()).unwrap();
    assert_eq!(p.queue().tracks(), &ids[..]);
    assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[1]));
    assert_eq!(p.get_state().status, PlaybackStatus::Playing);
    assert_eq!(played(&audio), [PathBuf::from("/m/1.mp3")]);
    // What now follows is chained.
    assert_eq!(calls(&audio).last().unwrap(), "next /m/2.mp3");
}

#[test]
fn enqueue_starts_when_stopped() {
    let (mut p, audio, ids) = setup(3);
    p.enqueue(ids[1..].to_vec()).unwrap();
    assert_eq!(p.queue().tracks(), &ids[1..]);
    assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[1]));
    assert_eq!(p.get_state().status, PlaybackStatus::Playing);
    assert_eq!(played(&audio), [PathBuf::from("/m/1.mp3")]);
}

#[test]
fn enqueue_in_shuffle_goes_after_current() {
    let (mut p, audio, ids) = setup(10);
    p.play_queue(ids[..6].to_vec(), 2).unwrap();
    p.toggle_shuffle();
    let at = p.queue().current_index().unwrap();
    p.enqueue(ids[6..9].to_vec()).unwrap();
    assert_eq!(p.queue().len(), 9);
    assert_eq!(&p.queue().tracks()[at + 1..at + 4], &ids[6..9]);
    assert_eq!(p.queue().current(), Some(&ids[2]));
    assert_eq!(played(&audio).len(), 1, "playback not cut");
    // Unshuffled, they come last.
    p.toggle_shuffle();
    assert_eq!(p.queue().tracks(), &ids[..9]);
}

#[test]
fn local_tracks_never_touch_the_resolver() {
    let (mut p, audio, resolver, ids) = setup_mixed(&[false, false, false]);
    p.play_queue(ids[..2].to_vec(), 0).unwrap();
    p.tick();
    p.skip_to_next().unwrap();
    p.enqueue(ids[2..].to_vec()).unwrap();
    p.toggle_shuffle();
    p.cycle_repeat();
    *audio.finished.lock().unwrap() = true;
    p.tick();
    assert!(resolver.calls().is_empty(), "{:?}", resolver.calls());
    assert_eq!(calls(&audio)[..2], ["next /m/1.mp3", "play /m/0.mp3"]);
}

#[test]
fn remote_track_is_resolved_before_its_next_is_prefetched() {
    let (mut p, _, resolver, ids) = setup_mixed(&[true, true, true]);
    p.play_queue(ids, 0).unwrap();
    p.skip_to_next().unwrap();
    let c = resolver.calls();
    let at = |s: &str| c.iter().position(|x| x == s).unwrap();
    // The cache must know the new current track before hearing of its next,
    // or it cancels the download of the track being moved to.
    assert!(at("resolve r0") < at("prefetch r1"), "{c:?}");
    assert!(at("resolve r1") < at("prefetch r2"), "{c:?}");
}

#[test]
fn enqueue_starts_after_the_queue_ended() {
    let (mut p, audio, ids) = setup(3);
    p.play_queue(ids[..1].to_vec(), 0).unwrap();
    *audio.finished.lock().unwrap() = true;
    p.tick();
    assert_eq!(p.get_state().status, PlaybackStatus::Stopped);
    assert!(p.get_state().current_track_id.is_some());
    p.enqueue(ids[1..].to_vec()).unwrap();
    assert_eq!(p.get_state().status, PlaybackStatus::Playing);
    assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[1]));
    assert_eq!(played(&audio).last().unwrap(), &PathBuf::from("/m/1.mp3"));
}

#[test]
fn enqueue_in_shuffle_keeps_batch_order() {
    let (mut p, _, ids) = setup(10);
    p.play_queue(ids[..4].to_vec(), 0).unwrap();
    p.toggle_shuffle();
    p.enqueue(ids[4..6].to_vec()).unwrap();
    p.enqueue(ids[6..8].to_vec()).unwrap();
    let mut order = vec![];
    for _ in 0..4 {
        p.skip_to_next().unwrap();
        order.push(p.get_state().current_track_id.clone().unwrap());
    }
    assert_eq!(order, &ids[4..8]);
}

#[test]
fn removing_the_playing_track_moves_to_the_next_kept() {
    let (mut p, audio, ids) = setup(4);
    p.play_queue(ids.clone(), 1).unwrap();
    let gone = [ids[1].clone(), ids[2].clone()];
    p.remove_tracks(&|id| gone.contains(id)).unwrap();
    assert_eq!(p.queue().tracks(), &[ids[0].clone(), ids[3].clone()]);
    assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[3]));
    assert_eq!(p.get_state().status, PlaybackStatus::Playing);
    assert_eq!(played(&audio).last().unwrap(), &PathBuf::from("/m/3.mp3"));
}

#[test]
fn removing_the_playing_track_with_nothing_after_stops() {
    let (mut p, _, ids) = setup(3);
    p.play_queue(ids.clone(), 2).unwrap();
    p.remove_tracks(&|id| *id == ids[2]).unwrap();
    assert_eq!(p.get_state().status, PlaybackStatus::Stopped);
    assert_eq!(p.get_state().current_track_id, None);
    assert_eq!(p.queue().tracks(), &ids[..2]);
}

#[test]
fn removing_other_tracks_keeps_playing() {
    let (mut p, audio, ids) = setup(4);
    p.play_queue(ids.clone(), 1).unwrap();
    let plays = played(&audio).len();
    p.remove_tracks(&|id| *id == ids[2]).unwrap();
    assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[1]));
    assert_eq!(p.queue().current(), Some(&ids[1]));
    assert_eq!(
        p.queue().tracks(),
        &[ids[0].clone(), ids[1].clone(), ids[3].clone()]
    );
    assert_eq!(played(&audio).len(), plays, "playback is not cut");
    p.skip_to_next().unwrap();
    assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[3]));
}

// --- Seeking in a file still downloading ---

use application::usecases::player_usecase::seek_target;

#[test]
fn seek_target_stays_within_what_is_received() {
    let s = Duration::from_secs;
    // Whole file there: anywhere.
    assert_eq!(seek_target(s(150), s(200), None, s(10)), s(150));
    // Half received: up to 100 s, less the margin.
    assert_eq!(seek_target(s(150), s(200), Some(0.5), s(10)), s(95));
    assert_eq!(seek_target(s(50), s(200), Some(0.5), s(10)), s(50));
    // Back is always fine.
    assert_eq!(seek_target(s(2), s(200), Some(0.01), s(30)), s(2));
    // Size or duration unknown: never forward of the position.
    assert_eq!(seek_target(s(100), s(200), Some(0.0), s(30)), s(30));
    assert_eq!(seek_target(s(100), Duration::ZERO, Some(0.9), s(30)), s(30));
}

#[test]
fn seek_in_a_downloading_file_is_clamped() {
    let (mut p, audio, resolver, ids, _) = setup_mixed_repo(&[true]);
    resolver.answer("r0", Resolved::Ready(PathBuf::from("/cache/r0.mp3")));
    p.play_queue(ids, 0).unwrap();
    *audio.share.lock().unwrap() = Some(0.5);
    p.seek(Duration::from_secs(180)).unwrap();
    assert_eq!(*audio.seeks.lock().unwrap(), [Duration::from_secs(95)]);
    assert_eq!(p.get_state().position, Duration::from_secs(95));

    *audio.share.lock().unwrap() = None;
    p.seek(Duration::from_secs(180)).unwrap();
    assert_eq!(audio.seeks.lock().unwrap()[1], Duration::from_secs(180));
}

#[test]
fn loading_track_gone_from_the_library_stops() {
    let (mut p, _, _, ids, repo) = setup_mixed_repo(&[true]);
    p.play_queue(ids.clone(), 0).unwrap();
    assert!(p.get_state().loading);
    repo.write().unwrap().delete(&ids[0]).unwrap();
    p.tick();
    assert!(!p.get_state().loading);
    assert_eq!(p.get_state().status, PlaybackStatus::Stopped);
}

#[test]
fn end_external_seeks_a_downloading_remote_track_within_what_is_received() {
    let (mut p, audio, resolver, ids, _) = setup_mixed_repo(&[true]);
    resolver.answer("r0", Resolved::Ready(PathBuf::from("/cache/r0.mp3")));
    p.play_queue(ids.clone(), 0).unwrap();
    p.seek(Duration::from_secs(150)).unwrap();
    p.play_external(external("cast"), Duration::ZERO, true)
        .unwrap();
    // The cast ends while the file is half received.
    *audio.share.lock().unwrap() = Some(0.5);
    p.end_external();
    assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[0]));
    assert_eq!(p.get_state().status, PlaybackStatus::Paused);
    assert_eq!(
        audio.played.lock().unwrap().last().unwrap(),
        &PathBuf::from("/cache/r0.mp3")
    );
    // Opened at the start, then sought through the clamp (never inline).
    assert_eq!(audio.starts.lock().unwrap().last(), Some(&Duration::ZERO));
    assert_eq!(
        audio.seeks.lock().unwrap().last(),
        Some(&Duration::from_secs(95))
    );
    assert_eq!(p.get_state().position, Duration::from_secs(95));
}

// --- Current file and resuming here (back from a cast) ---

#[test]
fn current_file_of_a_ready_remote_track_is_its_cache_file() {
    let (mut p, _, resolver, ids, _) = setup_mixed_repo(&[true]);
    resolver.answer("r0", Resolved::Ready(PathBuf::from("/cache/r0.mp3")));
    p.play_queue(ids, 0).unwrap();
    assert_eq!(p.current_file(), Some(PathBuf::from("/cache/r0.mp3")));
}

#[test]
fn current_file_of_a_loading_remote_track_is_none() {
    let (mut p, _, _, ids, _) = setup_mixed_repo(&[true]);
    p.play_queue(ids, 0).unwrap();
    assert!(p.get_state().loading);
    assert_eq!(p.current_file(), None);
}

#[test]
fn current_file_of_a_local_track_is_its_path() {
    let (mut p, _, ids) = setup(2);
    assert_eq!(p.current_file(), None, "nothing current");
    p.play_queue(ids, 1).unwrap();
    assert_eq!(p.current_file(), Some(PathBuf::from("/m/1.mp3")));
    p.stop().unwrap();
    assert_eq!(p.current_file(), None, "stopped");
}

#[test]
fn resume_here_replays_a_local_track_at_position_paused() {
    let (mut p, audio, ids) = setup(2);
    p.play_queue(ids, 0).unwrap();
    p.resume_here(Duration::from_secs(42), true).unwrap();
    assert_eq!(played(&audio).last(), Some(&PathBuf::from("/m/0.mp3")));
    assert_eq!(
        audio.starts.lock().unwrap().last(),
        Some(&Duration::from_secs(42))
    );
    assert!(*audio.paused.lock().unwrap(), "paused after the play");
    assert_eq!(p.get_state().status, PlaybackStatus::Paused);
    assert_eq!(p.get_state().position, Duration::from_secs(42));
}

#[test]
fn resume_here_on_a_ready_remote_track_seeks_within_received() {
    let (mut p, audio, resolver, ids, _) = setup_mixed_repo(&[true]);
    resolver.answer("r0", Resolved::Ready(PathBuf::from("/cache/r0.mp3")));
    p.play_queue(ids, 0).unwrap();
    *audio.share.lock().unwrap() = Some(0.5);
    p.resume_here(Duration::from_secs(150), false).unwrap();
    assert_eq!(played(&audio).last(), Some(&PathBuf::from("/cache/r0.mp3")));
    assert_eq!(audio.starts.lock().unwrap().last(), Some(&Duration::ZERO));
    let s = Duration::from_secs;
    let clamped = seek_target(s(150), s(200), Some(0.5), Duration::ZERO);
    assert_eq!(audio.seeks.lock().unwrap().last(), Some(&clamped));
    assert_eq!(p.get_state().position, clamped);
    assert_eq!(p.get_state().status, PlaybackStatus::Playing);
    assert!(!*audio.paused.lock().unwrap());
}

#[test]
fn resume_here_on_a_loading_remote_track_seeks_once_ready() {
    let (mut p, audio, resolver, ids, _) = setup_mixed_repo(&[true]);
    p.play_queue(ids, 0).unwrap();
    p.resume_here(Duration::from_secs(30), false).unwrap();
    assert!(p.get_state().loading);
    assert_eq!(p.get_state().status, PlaybackStatus::Playing);
    assert!(played(&audio).is_empty());

    resolver.answer("r0", Resolved::Ready(PathBuf::from("/cache/r0.mp3")));
    p.tick();
    assert!(!p.get_state().loading);
    assert_eq!(played(&audio), [PathBuf::from("/cache/r0.mp3")]);
    assert_eq!(audio.starts.lock().unwrap().last(), Some(&Duration::ZERO));
    assert_eq!(*audio.seeks.lock().unwrap(), [Duration::from_secs(30)]);
    assert_eq!(p.get_state().position, Duration::from_secs(30));

    // Applied once: a later load of the track starts at 0.
    p.play_queue_at(0).unwrap();
    assert_eq!(audio.seeks.lock().unwrap().len(), 1);
}

#[test]
fn resume_here_paused_while_loading_waits_for_play() {
    let (mut p, audio, resolver, ids, _) = setup_mixed_repo(&[true]);
    p.play_queue(ids, 0).unwrap();
    p.resume_here(Duration::from_secs(30), true).unwrap();
    assert!(p.get_state().loading);
    assert_eq!(p.get_state().status, PlaybackStatus::Paused);

    resolver.answer("r0", Resolved::Ready(PathBuf::from("/cache/r0.mp3")));
    p.tick();
    assert!(
        played(&audio).is_empty(),
        "paused: the tick does not start it"
    );

    p.toggle_play_pause().unwrap();
    p.tick();
    assert_eq!(p.get_state().status, PlaybackStatus::Playing);
    assert_eq!(played(&audio), [PathBuf::from("/cache/r0.mp3")]);
    assert_eq!(*audio.seeks.lock().unwrap(), [Duration::from_secs(30)]);
    assert_eq!(p.get_state().position, Duration::from_secs(30));
}

#[test]
fn resume_at_is_forgotten_when_another_track_becomes_current() {
    let (mut p, audio, resolver, ids, _) = setup_mixed_repo(&[true, true]);
    p.play_queue(ids, 0).unwrap();
    p.resume_here(Duration::from_secs(30), false).unwrap();
    p.skip_to_next().unwrap();
    resolver.answer("r1", Resolved::Ready(PathBuf::from("/cache/r1.mp3")));
    p.tick();
    assert_eq!(played(&audio), [PathBuf::from("/cache/r1.mp3")]);
    assert!(audio.seeks.lock().unwrap().is_empty());
    assert_eq!(p.get_state().position, Duration::ZERO);
}

#[test]
fn resume_here_paused_on_a_ready_remote_track_plays_seeks_then_pauses() {
    let (mut p, audio, resolver, ids, _) = setup_mixed_repo(&[true]);
    resolver.answer("r0", Resolved::Ready(PathBuf::from("/cache/r0.mp3")));
    p.play_queue(ids, 0).unwrap();
    audio.order.lock().unwrap().clear();
    p.resume_here(Duration::from_secs(30), true).unwrap();
    assert_eq!(*audio.order.lock().unwrap(), ["play", "seek", "pause"]);
    assert_eq!(*audio.seeks.lock().unwrap(), [Duration::from_secs(30)]);
    assert_eq!(p.get_state().position, Duration::from_secs(30));
    assert!(!p.get_state().loading);
    assert_eq!(p.get_state().status, PlaybackStatus::Paused);
}

#[test]
fn resume_here_paused_on_a_failed_track_stays_paused() {
    let failed = || Resolved::Failed("r0 : lecture impossible (réseau)".into());
    // The next one is a file here: loaded, not playing aloud.
    let (mut p, audio, resolver, ids, _) = setup_mixed_repo(&[true, false]);
    resolver.answer("r0", Resolved::Ready(PathBuf::from("/cache/r0.mp3")));
    p.play_queue(ids.clone(), 0).unwrap();
    resolver.answer("r0", failed());
    p.resume_here(Duration::from_secs(30), true).unwrap();
    assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[1]));
    assert_eq!(played(&audio).last(), Some(&PathBuf::from("/m/1.mp3")));
    assert!(*audio.paused.lock().unwrap(), "the next one is paused");
    assert_eq!(p.get_state().status, PlaybackStatus::Paused);
    assert_eq!(
        p.take_error().as_deref(),
        Some("r0 : lecture impossible (réseau)")
    );

    // The next one is a server's title: it loads, paused.
    let (mut p, audio, resolver, ids, _) = setup_mixed_repo(&[true, true]);
    resolver.answer("r0", Resolved::Ready(PathBuf::from("/cache/r0.mp3")));
    p.play_queue(ids.clone(), 0).unwrap();
    resolver.answer("r0", failed());
    p.resume_here(Duration::from_secs(30), true).unwrap();
    assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[1]));
    assert!(p.get_state().loading);
    assert_eq!(p.get_state().status, PlaybackStatus::Paused);
    resolver.answer("r1", Resolved::Ready(PathBuf::from("/cache/r1.mp3")));
    p.tick();
    assert_eq!(
        played(&audio),
        [PathBuf::from("/cache/r0.mp3")],
        "paused: the tick does not start it"
    );
}

// --- The source failing a track the output was playing ---

#[test]
fn current_file_settles_a_failed_download() {
    let (mut p, audio, resolver, ids, _) = setup_mixed_repo(&[true, false]);
    resolver.answer("r0", Resolved::Ready(PathBuf::from("/cache/r0.mp3")));
    p.play_queue(ids.clone(), 0).unwrap();
    resolver.answer(
        "r0",
        Resolved::Failed("r0 : lecture impossible (réseau)".into()),
    );
    // Skipped with its message: the file handed over is the next one's.
    assert_eq!(p.current_file(), Some(PathBuf::from("/m/1.mp3")));
    assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[1]));
    assert_eq!(p.get_state().status, PlaybackStatus::Playing);
    assert_eq!(played(&audio).last(), Some(&PathBuf::from("/m/1.mp3")));
    assert_eq!(
        p.take_error().as_deref(),
        Some("r0 : lecture impossible (réseau)")
    );

    // Nothing after it: stopped, nothing to hand over.
    let (mut p, _, resolver, ids, _) = setup_mixed_repo(&[true]);
    resolver.answer("r0", Resolved::Ready(PathBuf::from("/cache/r0.mp3")));
    p.play_queue(ids, 0).unwrap();
    resolver.answer("r0", Resolved::Failed("r0 : écoute indisponible".into()));
    assert_eq!(p.current_file(), None);
    assert_eq!(p.get_state().status, PlaybackStatus::Stopped);
    assert_eq!(p.take_error().as_deref(), Some("r0 : écoute indisponible"));
}

#[test]
fn remote_track_ended_by_a_failed_download_is_skipped_with_its_message() {
    let (mut p, audio, resolver, ids, _) = setup_mixed_repo(&[true, false]);
    resolver.answer("r0", Resolved::Ready(PathBuf::from("/cache/r0.mp3")));
    p.play_queue(ids.clone(), 0).unwrap();
    // The output ends the track early: its download failed.
    resolver.answer(
        "r0",
        Resolved::Failed("r0 : lecture impossible (réseau)".into()),
    );
    *audio.finished.lock().unwrap() = true;
    p.tick();
    assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[1]));
    assert_eq!(p.get_state().status, PlaybackStatus::Playing);
    assert_eq!(
        p.take_error().as_deref(),
        Some("r0 : lecture impossible (réseau)")
    );

    // Downloaded whole: it simply ends, nothing to report.
    let (mut p, audio, resolver, ids, _) = setup_mixed_repo(&[true, false]);
    resolver.answer("r0", Resolved::Ready(PathBuf::from("/cache/r0.mp3")));
    p.play_queue(ids.clone(), 0).unwrap();
    *audio.finished.lock().unwrap() = true;
    p.tick();
    assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[1]));
    assert_eq!(p.take_error(), None);
}

#[test]
fn output_failure_of_a_remote_track_asks_its_source() {
    // The source failed it: skipped with the source's message.
    let (mut p, _, resolver, ids, _) = setup_mixed_repo(&[true, false]);
    resolver.answer("r0", Resolved::Ready(PathBuf::from("/cache/r0.mp3")));
    p.play_queue(ids.clone(), 0).unwrap();
    resolver.answer(
        "r0",
        Resolved::Failed("r0 : lecture impossible (réseau)".into()),
    );
    assert!(p.output_failed(&ids[0]));
    assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[1]));
    assert_eq!(
        p.take_error().as_deref(),
        Some("r0 : lecture impossible (réseau)")
    );
    // Asked again (skipped already): still the source's doing.
    assert!(p.output_failed(&ids[0]));

    // The file is whole: the output's own failure, nothing moves.
    let (mut p, _, resolver, ids, _) = setup_mixed_repo(&[true, false]);
    resolver.answer("r0", Resolved::Ready(PathBuf::from("/cache/r0.mp3")));
    p.play_queue(ids.clone(), 0).unwrap();
    assert!(!p.output_failed(&ids[0]));
    assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[0]));
    assert_eq!(p.take_error(), None);

    // A file here: never the source's.
    let (mut p, _, resolver, ids, _) = setup_mixed_repo(&[false, false]);
    p.play_queue(ids.clone(), 0).unwrap();
    assert!(!p.output_failed(&ids[0]));
    assert!(resolver.calls().is_empty());
}

// ── Reprise au retour dans l'app ─────────────────────────────────────────────

fn saved(ids: &[TrackId], index: usize, secs: f64) -> SavedPlayback {
    SavedPlayback {
        tracks: ids.to_vec(),
        original: ids.to_vec(),
        index: Some(index),
        shuffle: false,
        repeat: RepeatMode::All,
        position_secs: secs,
        explored: Vec::new(),
    }
}

#[test]
fn restore_is_paused_at_position_without_touching_audio() {
    let (mut p, audio, ids) = setup(3);
    p.restore(&saved(&ids, 1, 42.0), &|_| true);
    let s = p.get_state();
    assert_eq!(s.status, PlaybackStatus::Paused);
    assert_eq!(s.current_track_id.as_ref(), Some(&ids[1]));
    assert_eq!(s.position, Duration::from_secs(42));
    assert_eq!(s.repeat, RepeatMode::All);
    assert_eq!(p.queue().tracks(), &ids[..]);
    assert_eq!(p.queue().current_index(), Some(1));
    // A tick while restored does nothing either.
    p.tick();
    assert!(audio.calls.lock().unwrap().is_empty());
    assert!(audio.order.lock().unwrap().is_empty());
}

#[test]
fn play_after_restore_loads_the_track_at_the_saved_position() {
    let (mut p, audio, ids) = setup(3);
    p.restore(&saved(&ids, 1, 42.0), &|_| true);
    p.toggle_play_pause().unwrap();
    assert_eq!(p.get_state().status, PlaybackStatus::Playing);
    assert_eq!(*audio.played.lock().unwrap(), vec![PathBuf::from("/m/1.mp3")]);
    assert_eq!(*audio.starts.lock().unwrap(), vec![Duration::from_secs(42)]);
    assert!(!*audio.paused.lock().unwrap());
    // Paused again then played: a plain resume, no second load.
    p.toggle_play_pause().unwrap();
    p.toggle_play_pause().unwrap();
    assert_eq!(audio.played.lock().unwrap().len(), 1);
}

#[test]
fn seek_after_restore_only_moves_the_position() {
    let (mut p, audio, ids) = setup(3);
    p.restore(&saved(&ids, 1, 42.0), &|_| true);
    p.seek(Duration::from_secs(10)).unwrap();
    assert_eq!(p.get_state().position, Duration::from_secs(10));
    assert!(audio.order.lock().unwrap().is_empty());
    p.toggle_play_pause().unwrap();
    assert_eq!(*audio.starts.lock().unwrap(), vec![Duration::from_secs(10)]);
}

#[test]
fn next_after_restore_plays_the_next_track_normally() {
    let (mut p, audio, ids) = setup(3);
    p.restore(&saved(&ids, 1, 42.0), &|_| true);
    p.skip_to_next().unwrap();
    assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[2]));
    assert_eq!(p.get_state().status, PlaybackStatus::Playing);
    assert_eq!(*audio.starts.lock().unwrap(), vec![Duration::ZERO]);
    // Pause then play: resumes, does not reload at the restored position.
    p.toggle_play_pause().unwrap();
    p.toggle_play_pause().unwrap();
    assert_eq!(audio.played.lock().unwrap().len(), 1);
}

#[test]
fn resume_here_after_restore_loads_the_track_paused() {
    let (mut p, audio, ids) = setup(3);
    p.restore(&saved(&ids, 1, 42.0), &|_| true);
    p.resume_here(Duration::from_secs(42), true).unwrap();
    assert_eq!(*audio.starts.lock().unwrap(), vec![Duration::from_secs(42)]);
    assert_eq!(p.get_state().status, PlaybackStatus::Paused);
    // Loaded now: play is a plain resume.
    p.toggle_play_pause().unwrap();
    assert_eq!(audio.played.lock().unwrap().len(), 1);
}

#[test]
fn restore_moves_on_to_the_next_track_when_the_current_is_gone() {
    let (mut p, audio, ids) = setup(3);
    let gone = ids[1].clone();
    p.restore(&saved(&ids, 1, 42.0), &|id| *id != gone);
    assert_eq!(p.queue().tracks(), &[ids[0].clone(), ids[2].clone()][..]);
    assert_eq!(p.queue().current_index(), Some(1));
    assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[2]));
    assert_eq!(p.get_state().status, PlaybackStatus::Paused);
    // Not where the gone one was: the next one from its start.
    assert_eq!(p.get_state().position, Duration::ZERO);
    assert!(audio.played.lock().unwrap().is_empty());
    p.toggle_play_pause().unwrap();
    assert_eq!(*audio.played.lock().unwrap(), vec![PathBuf::from("/m/2.mp3")]);
    assert_eq!(*audio.starts.lock().unwrap(), vec![Duration::ZERO]);
}

#[test]
fn restore_falls_back_to_the_previous_track_when_the_last_is_gone() {
    let (mut p, _, ids) = setup(3);
    let gone = ids[2].clone();
    p.restore(&saved(&ids, 2, 42.0), &|id| *id != gone);
    assert_eq!(p.queue().current_index(), Some(1));
    assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[1]));
    assert_eq!(p.get_state().position, Duration::ZERO);
}

#[test]
fn restore_with_nothing_left_is_stopped() {
    let (mut p, audio, ids) = setup(2);
    p.restore(&saved(&ids, 1, 42.0), &|_| false);
    assert!(p.queue().is_empty());
    assert_eq!(p.get_state().current_track_id, None);
    assert_eq!(p.get_state().status, PlaybackStatus::Stopped);
    p.toggle_play_pause().unwrap();
    assert!(audio.played.lock().unwrap().is_empty());
}

#[test]
fn output_playing_after_restore_ends_the_cold_state() {
    // A cast device started from its own remote: the output plays.
    let (mut p, audio, ids) = setup(3);
    p.restore(&saved(&ids, 1, 42.0), &|_| true);
    assert!(p.is_cold());
    p.follow_output();
    assert_eq!(p.get_state().status, PlaybackStatus::Playing);
    assert!(!p.is_cold());
    p.seek(Duration::from_secs(10)).unwrap();
    assert_eq!(*audio.seeks.lock().unwrap(), vec![Duration::from_secs(10)]);
}

#[test]
fn restore_keeps_the_current_when_an_earlier_track_is_gone() {
    let (mut p, _, ids) = setup(3);
    let gone = ids[0].clone();
    p.restore(&saved(&ids, 2, 5.0), &|id| *id != gone);
    assert_eq!(p.queue().current_index(), Some(1));
    assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[2]));
}

#[test]
fn snapshot_round_trips_through_restore() {
    let (mut p, _, ids) = setup(5);
    p.play_queue(ids.clone(), 2).unwrap();
    p.toggle_shuffle();
    p.cycle_repeat();
    p.seek(Duration::from_secs(7)).unwrap();
    let snap = p.snapshot();
    assert!(snap.shuffle);
    assert_eq!(snap.original, ids);
    assert_eq!(snap.position_secs, 7.0);

    let (mut q, _, _) = setup(0);
    // Same repository content is not needed for the queue itself.
    q.restore(&snap, &|_| true);
    let again = q.snapshot();
    assert_eq!(again.tracks, snap.tracks);
    assert_eq!(again.original, snap.original);
    assert_eq!(again.index, snap.index);
    assert_eq!(again.shuffle, snap.shuffle);
    assert_eq!(again.repeat, snap.repeat);
    assert_eq!(again.position_secs, snap.position_secs);
}
