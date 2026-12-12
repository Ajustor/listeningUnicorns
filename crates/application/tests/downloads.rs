use application::offline_path::{sanitize, track_path};
use application::ports::music_source_port::MusicSourcePort;
use application::usecases::download_usecase::{DownloadEvent, DownloadUseCase};
use domain::entities::source::{
    RemoteAlbum, RemoteArtist, RemoteRef, RemoteTrack, SearchResults, SourceId,
};
use domain::errors::SourceError;
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct FakeSource {
    total: u64,
    chunk: u64,
    fail_after: Option<u64>,
    delay: Duration,
    panics: bool,
}

impl FakeSource {
    fn new(total: u64) -> Self {
        Self {
            total,
            chunk: 100,
            fail_after: None,
            delay: Duration::ZERO,
            panics: false,
        }
    }
}

impl MusicSourcePort for FakeSource {
    fn ping(&self) -> Result<(), SourceError> {
        Ok(())
    }
    fn artists(&self) -> Result<Vec<RemoteArtist>, SourceError> {
        Ok(vec![])
    }
    fn artist_albums(&self, _: &RemoteRef) -> Result<Vec<RemoteAlbum>, SourceError> {
        Ok(vec![])
    }
    fn album_tracks(&self, _: &RemoteRef) -> Result<Vec<RemoteTrack>, SourceError> {
        Ok(vec![])
    }
    fn search(&self, _: &str) -> Result<SearchResults, SourceError> {
        Ok(SearchResults {
            artists: vec![],
            albums: vec![],
            tracks: vec![],
        })
    }
    fn cover(&self, _: &str, _: u32) -> Result<Vec<u8>, SourceError> {
        Ok(vec![])
    }
    fn download(
        &self,
        _track: &RemoteRef,
        out: &mut dyn Write,
        progress: &mut dyn FnMut(u64, Option<u64>) -> bool,
    ) -> Result<(), SourceError> {
        if self.panics {
            panic!("panique simulée");
        }
        let mut done = 0u64;
        while done < self.total {
            if let Some(k) = self.fail_after {
                if done >= k {
                    return Err(SourceError::Server("coupure".into()));
                }
            }
            let n = self.chunk.min(self.total - done);
            out.write_all(&vec![7u8; n as usize])
                .map_err(|e| SourceError::Io(e.to_string()))?;
            done += n;
            if !progress(done, Some(self.total)) {
                return Err(SourceError::Cancelled);
            }
            if !self.delay.is_zero() {
                std::thread::sleep(self.delay);
            }
        }
        Ok(())
    }
}

fn track(source: &SourceId, item: &str, n: Option<u32>) -> RemoteTrack {
    RemoteTrack {
        r#ref: RemoteRef {
            source: source.clone(),
            item: item.into(),
        },
        title: "Back in Black".into(),
        artist: "AC/DC".into(),
        album: "Back in Black".into(),
        track_number: n,
        duration: None,
        size: None,
        suffix: "mp3".into(),
        cover: None,
    }
}

type Events = Arc<Mutex<Vec<DownloadEvent>>>;

fn usecase() -> (DownloadUseCase, Events) {
    let events: Events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let uc = DownloadUseCase::new(Arc::new(move |e| sink.lock().unwrap().push(e)));
    (uc, events)
}

fn wait_for(events: &Events, cond: impl Fn(&[DownloadEvent]) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if cond(&events.lock().unwrap()) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "délai dépassé : {:?}",
            events.lock().unwrap()
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn sanitize_replaces_forbidden_chars() {
    assert_eq!(sanitize("AC/DC: Live?"), "AC_DC_ Live_");
    assert_eq!(sanitize("a\\b*c\"d<e>f|g\u{7}h"), "a_b_c_d_e_f_g_h");
}

#[test]
fn sanitize_trims_dots_and_spaces() {
    assert_eq!(sanitize("  ..Nom.. "), "Nom");
}

#[test]
fn sanitize_empty_is_sans_titre() {
    assert_eq!(sanitize(""), "Sans titre");
    assert_eq!(sanitize(" . "), "Sans titre");
}

#[test]
fn sanitize_truncates_to_100_chars_on_char_boundary() {
    let s = "é".repeat(150);
    let out = sanitize(&s);
    assert_eq!(out.chars().count(), 100);
    assert!(out.chars().all(|c| c == 'é'));
}

#[test]
fn track_path_layout() {
    let id = SourceId::new();
    let t = track(&id, "1", Some(3));
    let p = track_path(Path::new("/root"), &t, &|_| false);
    assert_eq!(
        p,
        PathBuf::from(format!(
            "/root/Serveurs/{id}/AC_DC/Back in Black/03 - Back in Black.mp3"
        ))
    );
}

#[test]
fn track_path_without_number_has_no_prefix() {
    let id = SourceId::new();
    let t = track(&id, "1", None);
    let p = track_path(Path::new("/root"), &t, &|_| false);
    assert_eq!(p.file_name().unwrap(), "Back in Black.mp3");
}

#[test]
fn colliding_names_get_suffix() {
    let id = SourceId::new();
    let t = track(&id, "1", Some(1));
    let first = track_path(Path::new("/r"), &t, &|_| false);
    let second = track_path(Path::new("/r"), &t, &|p| p == first);
    assert_eq!(second.file_name().unwrap(), "01 - Back in Black (2).mp3");
    let third = track_path(Path::new("/r"), &t, &|p| p == first || p == second);
    assert_eq!(third.file_name().unwrap(), "01 - Back in Black (3).mp3");
}

#[test]
fn success_renames_part_and_emits_finished() {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("a/b/x.mp3");
    let id = SourceId::new();
    let (uc, events) = usecase();
    let job = uc.enqueue(
        Arc::new(FakeSource::new(1000)),
        track(&id, "1", None),
        dest.clone(),
    );
    wait_for(&events, |e| {
        e.iter().any(|x| matches!(x, DownloadEvent::Idle))
    });
    assert_eq!(std::fs::metadata(&dest).unwrap().len(), 1000);
    assert!(!dir.path().join("a/b/x.mp3.part").exists());
    let ev = events.lock().unwrap();
    assert!(matches!(&ev[0], DownloadEvent::Queued { id, .. } if *id == job));
    assert!(ev.iter().any(
        |e| matches!(e, DownloadEvent::Progress { id, done: 1000, total: Some(1000) } if *id == job)
    ));
    assert!(ev.iter().any(|e| matches!(e, DownloadEvent::Finished { id, path, r#ref } if *id == job && *path == dest && r#ref.item == "1")));
}

#[test]
fn failure_removes_part_and_emits_failed() {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("x.mp3");
    let id = SourceId::new();
    let (uc, events) = usecase();
    let mut src = FakeSource::new(1000);
    src.fail_after = Some(300);
    uc.enqueue(Arc::new(src), track(&id, "1", None), dest.clone());
    wait_for(&events, |e| {
        e.iter().any(|x| matches!(x, DownloadEvent::Idle))
    });
    assert!(!dest.exists());
    assert!(!dir.path().join("x.mp3.part").exists());
    let ev = events.lock().unwrap();
    assert!(ev
        .iter()
        .any(|e| matches!(e, DownloadEvent::Failed { error, .. } if error.contains("coupure"))));
    assert!(!ev
        .iter()
        .any(|e| matches!(e, DownloadEvent::Finished { .. })));
}

#[test]
fn cancel_stops_and_removes_part() {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("x.mp3");
    let id = SourceId::new();
    let (uc, events) = usecase();
    let mut src = FakeSource::new(1_000_000);
    src.delay = Duration::from_millis(2);
    let job = uc.enqueue(Arc::new(src), track(&id, "1", None), dest.clone());
    wait_for(&events, |e| {
        e.iter()
            .any(|x| matches!(x, DownloadEvent::Progress { .. }))
    });
    uc.cancel(job);
    wait_for(&events, |e| {
        e.iter().any(|x| matches!(x, DownloadEvent::Idle))
    });
    assert!(!dest.exists());
    assert!(!dir.path().join("x.mp3.part").exists());
    let ev = events.lock().unwrap();
    assert!(ev
        .iter()
        .any(|e| matches!(e, DownloadEvent::Cancelled { id } if *id == job)));
    assert!(!ev.iter().any(|e| matches!(e, DownloadEvent::Failed { .. })));
}

#[test]
fn cancel_all_cancels_queued_jobs_without_calling_source() {
    let dir = tempfile::tempdir().unwrap();
    let id = SourceId::new();
    let (uc, events) = usecase();
    let mut slow = FakeSource::new(1_000_000);
    slow.delay = Duration::from_millis(2);
    let a = uc.enqueue(
        Arc::new(slow),
        track(&id, "1", None),
        dir.path().join("a.mp3"),
    );
    let b = uc.enqueue(
        Arc::new(FakeSource::new(10)),
        track(&id, "2", None),
        dir.path().join("b.mp3"),
    );
    assert_eq!(uc.pending(), 2);
    wait_for(&events, |e| {
        e.iter()
            .any(|x| matches!(x, DownloadEvent::Progress { .. }))
    });
    uc.cancel_all();
    wait_for(&events, |e| {
        e.iter().any(|x| matches!(x, DownloadEvent::Idle))
    });
    let ev = events.lock().unwrap();
    assert!(ev
        .iter()
        .any(|e| matches!(e, DownloadEvent::Cancelled { id } if *id == a)));
    assert!(ev
        .iter()
        .any(|e| matches!(e, DownloadEvent::Cancelled { id } if *id == b)));
    assert!(!dir.path().join("b.mp3").exists());
    assert_eq!(uc.pending(), 0);
}

#[test]
fn idle_emitted_when_queue_drains() {
    let dir = tempfile::tempdir().unwrap();
    let id = SourceId::new();
    let (uc, events) = usecase();
    let src: Arc<dyn MusicSourcePort> = Arc::new(FakeSource::new(500));
    uc.enqueue(src.clone(), track(&id, "1", None), dir.path().join("1.mp3"));
    uc.enqueue(src, track(&id, "2", None), dir.path().join("2.mp3"));
    // Le thread peut vider la file entre les deux mises en file : au moins un Idle, en dernier.
    wait_for(&events, |e| {
        e.iter()
            .filter(|x| matches!(x, DownloadEvent::Finished { .. }))
            .count()
            == 2
            && matches!(e.last(), Some(DownloadEvent::Idle))
    });
    assert_eq!(uc.pending(), 0);
}

#[test]
fn queued_precedes_other_events_of_same_job() {
    let dir = tempfile::tempdir().unwrap();
    let id = SourceId::new();
    let events: Events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    // Le rappel ralentit Queued : un thread de travail inactif aurait le temps
    // de traiter la tâche avant que Queued soit enregistré si l'ordre était mauvais.
    let uc = DownloadUseCase::new(Arc::new(move |e| {
        if matches!(e, DownloadEvent::Queued { .. }) {
            std::thread::sleep(Duration::from_millis(60));
        }
        sink.lock().unwrap().push(e);
    }));
    // La tâche A occupe le thread (~20 ms) ; B est mise en file pendant ce temps et
    // le thread la prend dès la fin de A, pendant que le rappel Queued de B dort.
    let mut busy = FakeSource::new(100);
    busy.chunk = 10;
    busy.delay = Duration::from_millis(2);
    let a = uc.enqueue(
        Arc::new(busy),
        track(&id, "a", None),
        dir.path().join("a.mp3"),
    );
    wait_for(&events, |e| {
        e.iter()
            .any(|x| matches!(x, DownloadEvent::Progress { .. }))
    });
    let b = uc.enqueue(
        Arc::new(FakeSource::new(10)),
        track(&id, "b", None),
        dir.path().join("b.mp3"),
    );
    let jobs = [a, b];
    wait_for(&events, |e| {
        e.iter()
            .filter(|x| matches!(x, DownloadEvent::Finished { .. }))
            .count()
            == 2
    });
    let ev = events.lock().unwrap();
    let id_of = |e: &DownloadEvent| match e {
        DownloadEvent::Queued { id, .. }
        | DownloadEvent::Progress { id, .. }
        | DownloadEvent::Finished { id, .. }
        | DownloadEvent::FinishedAlbum { id, .. }
        | DownloadEvent::Failed { id, .. }
        | DownloadEvent::Cancelled { id } => Some(*id),
        DownloadEvent::Idle => None,
    };
    for job in jobs {
        let first = ev.iter().find(|e| id_of(e) == Some(job)).unwrap();
        assert!(matches!(first, DownloadEvent::Queued { .. }), "job {job}");
    }
}

type PanicHook = Box<dyn Fn(&std::panic::PanicHookInfo<'_>) + Sync + Send + 'static>;

struct HookGuard(Option<PanicHook>);

impl HookGuard {
    fn silence() -> Self {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        Self(Some(previous))
    }
}

impl Drop for HookGuard {
    fn drop(&mut self) {
        if let Some(h) = self.0.take() {
            std::panic::set_hook(h);
        }
    }
}

#[test]
fn panicking_source_fails_job_and_queue_keeps_working() {
    let dir = tempfile::tempdir().unwrap();
    let id = SourceId::new();
    let (uc, events) = usecase();
    let mut bad = FakeSource::new(100);
    bad.panics = true;
    let _hook = HookGuard::silence();
    uc.enqueue(
        Arc::new(bad),
        track(&id, "1", None),
        dir.path().join("bad.mp3"),
    );
    wait_for(&events, |e| {
        e.iter().any(|x| matches!(x, DownloadEvent::Idle))
    });
    assert!(!dir.path().join("bad.mp3.part").exists());
    assert_eq!(uc.pending(), 0);
    assert!(events
        .lock()
        .unwrap()
        .iter()
        .any(|e| matches!(e, DownloadEvent::Failed { error, .. } if error == "erreur interne")));
    uc.enqueue(
        Arc::new(FakeSource::new(100)),
        track(&id, "2", None),
        dir.path().join("ok.mp3"),
    );
    wait_for(&events, |e| {
        e.iter()
            .any(|x| matches!(x, DownloadEvent::Finished { .. }))
    });
    assert!(dir.path().join("ok.mp3").exists());
}

type Gate = (Mutex<Sender<()>>, Mutex<Receiver<()>>);

/// Port d'album : écrit deux fichiers, ou attend un signal avant de rendre la main à `progress`.
struct AlbumSource {
    outcome: Result<(), String>,
    /// Si présent : prévient le test, attend le feu vert, puis appelle `progress`.
    gate: Option<Gate>,
    last_progress: Mutex<Option<bool>>,
}

impl AlbumSource {
    fn new() -> Self {
        Self {
            outcome: Ok(()),
            gate: None,
            last_progress: Mutex::new(None),
        }
    }
}

impl MusicSourcePort for AlbumSource {
    fn ping(&self) -> Result<(), SourceError> {
        Ok(())
    }
    fn artists(&self) -> Result<Vec<RemoteArtist>, SourceError> {
        Ok(vec![])
    }
    fn artist_albums(&self, _: &RemoteRef) -> Result<Vec<RemoteAlbum>, SourceError> {
        Ok(vec![])
    }
    fn album_tracks(&self, _: &RemoteRef) -> Result<Vec<RemoteTrack>, SourceError> {
        Ok(vec![])
    }
    fn search(&self, _: &str) -> Result<SearchResults, SourceError> {
        Ok(SearchResults {
            artists: vec![],
            albums: vec![],
            tracks: vec![],
        })
    }
    fn cover(&self, _: &str, _: u32) -> Result<Vec<u8>, SourceError> {
        Ok(vec![])
    }
    fn download(
        &self,
        _: &RemoteRef,
        _: &mut dyn Write,
        _: &mut dyn FnMut(u64, Option<u64>) -> bool,
    ) -> Result<(), SourceError> {
        Err(SourceError::NotFound)
    }
    fn download_album(
        &self,
        album: &RemoteRef,
        dir: &Path,
        _skip: &HashSet<RemoteRef>,
        progress: &mut dyn FnMut(u64, Option<u64>) -> bool,
    ) -> Result<Vec<(RemoteRef, PathBuf)>, SourceError> {
        if let Some((started, go)) = &self.gate {
            started.lock().unwrap().send(()).unwrap();
            go.lock().unwrap().recv().unwrap();
            let keep = progress(1, Some(2));
            *self.last_progress.lock().unwrap() = Some(keep);
            if !keep {
                return Err(SourceError::Cancelled);
            }
        }
        if let Err(e) = &self.outcome {
            return Err(SourceError::Plain(e.clone()));
        }
        let mut out = Vec::new();
        for n in 1..=2 {
            let path = dir.join(format!("{n}.flac"));
            std::fs::write(&path, b"x").map_err(|e| SourceError::Io(e.to_string()))?;
            out.push((
                RemoteRef {
                    source: album.source.clone(),
                    item: format!("{}#{n}", album.item),
                },
                path,
            ));
        }
        progress(2, Some(2));
        Ok(out)
    }
}

fn album(source: &SourceId) -> RemoteAlbum {
    RemoteAlbum {
        r#ref: RemoteRef {
            source: source.clone(),
            item: "a1".into(),
        },
        title: "Mon album".into(),
        artist: "Artiste".into(),
        year: None,
        cover: None,
        track_count: 2,
    }
}

#[test]
fn album_job_reports_all_files() {
    let dir = tempfile::tempdir().unwrap();
    let id = SourceId::new();
    let (uc, events) = usecase();
    let job = uc.enqueue_album(
        Arc::new(AlbumSource::new()),
        album(&id),
        HashSet::new(),
        dir.path().to_path_buf(),
    );
    wait_for(&events, |e| {
        e.iter().any(|x| matches!(x, DownloadEvent::Idle))
    });
    let ev = events.lock().unwrap();
    assert!(
        matches!(&ev[0], DownloadEvent::Queued { id, title } if *id == job && title == "Mon album")
    );
    assert!(ev.iter().any(|e| matches!(
        e,
        DownloadEvent::Progress {
            done: 2,
            total: Some(2),
            ..
        }
    )));
    let finished: Vec<_> = ev
        .iter()
        .filter_map(|e| match e {
            DownloadEvent::FinishedAlbum { id, files } => Some((*id, files.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(finished.len(), 1);
    assert_eq!(finished[0].0, job);
    assert_eq!(finished[0].1.len(), 2);
    assert_eq!(finished[0].1[0].0, dir.path().join("1.flac"));
    assert_eq!(finished[0].1[1].1.item, "a1#2");
    assert!(matches!(ev.last(), Some(DownloadEvent::Idle)));
}

#[test]
fn album_job_cancel_reports_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let id = SourceId::new();
    let (uc, events) = usecase();
    let (started_tx, started_rx) = channel();
    let (go_tx, go_rx) = channel();
    let mut src = AlbumSource::new();
    src.gate = Some((Mutex::new(started_tx), Mutex::new(go_rx)));
    let src = Arc::new(src);
    let job = uc.enqueue_album(
        src.clone(),
        album(&id),
        HashSet::new(),
        dir.path().to_path_buf(),
    );
    started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    uc.cancel(job);
    go_tx.send(()).unwrap();
    wait_for(&events, |e| {
        e.iter().any(|x| matches!(x, DownloadEvent::Idle))
    });
    assert_eq!(*src.last_progress.lock().unwrap(), Some(false));
    let ev = events.lock().unwrap();
    assert!(ev
        .iter()
        .any(|e| matches!(e, DownloadEvent::Cancelled { id } if *id == job)));
    assert!(!ev.iter().any(|e| matches!(
        e,
        DownloadEvent::FinishedAlbum { .. } | DownloadEvent::Failed { .. }
    )));
}

#[test]
fn album_job_error_is_failed_with_album_title() {
    let dir = tempfile::tempdir().unwrap();
    let id = SourceId::new();
    let (uc, events) = usecase();
    let mut src = AlbumSource::new();
    src.outcome = Err("x".into());
    let job = uc.enqueue_album(
        Arc::new(src),
        album(&id),
        HashSet::new(),
        dir.path().to_path_buf(),
    );
    wait_for(&events, |e| {
        e.iter().any(|x| matches!(x, DownloadEvent::Idle))
    });
    let ev = events.lock().unwrap();
    assert!(ev.iter().any(|e| matches!(
        e,
        DownloadEvent::Failed { id, title, error } if *id == job && title == "Mon album" && error == "x"
    )));
}
