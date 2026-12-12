//! Player use case against a fake audio backend and an in-memory library.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use application::ports::audio_port::AudioPort;
use application::usecases::player_usecase::PlayerUseCase;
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
}

impl AudioPort for FakeAudio {
    fn play(&self, path: &Path, start: Duration) -> Result<(), DomainError> {
        self.calls.lock().unwrap().push(format!("play {}", path.display()));
        self.played.lock().unwrap().push(path.to_path_buf());
        self.starts.lock().unwrap().push(start);
        *self.finished.lock().unwrap() = false;
        *self.paused.lock().unwrap() = false;
        Ok(())
    }
    fn pause(&self) -> Result<(), DomainError> {
        *self.paused.lock().unwrap() = true;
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
