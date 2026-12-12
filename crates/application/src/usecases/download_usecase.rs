use crate::ports::music_source_port::MusicSourcePort;
use domain::entities::source::{RemoteAlbum, RemoteRef, RemoteTrack};
use domain::errors::SourceError;
use std::collections::{HashSet, VecDeque};
use std::io::{BufWriter, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

pub type JobId = u64;

#[derive(Debug, Clone, PartialEq)]
pub enum DownloadEvent {
    Queued {
        id: JobId,
        title: String,
    },
    Progress {
        id: JobId,
        done: u64,
        total: Option<u64>,
    },
    Finished {
        id: JobId,
        path: PathBuf,
        r#ref: RemoteRef,
    },
    /// Un album entier est arrivé : un couple (chemin final, référence) par titre.
    FinishedAlbum {
        id: JobId,
        files: Vec<(PathBuf, RemoteRef)>,
    },
    Failed {
        id: JobId,
        title: String,
        error: String,
    },
    Cancelled {
        id: JobId,
    },
    Idle,
}

type OnEvent = Arc<dyn Fn(DownloadEvent) + Send + Sync>;

enum What {
    Track(RemoteTrack),
    /// `skip` : titres déjà présents, à ne pas extraire.
    Album {
        album: RemoteAlbum,
        skip: HashSet<RemoteRef>,
    },
}

struct Job {
    id: JobId,
    generation: u64,
    source: Arc<dyn MusicSourcePort>,
    what: What,
    /// Fichier de destination d'un titre, dossier de destination d'un album.
    dest: PathBuf,
}

impl Job {
    fn title(&self) -> &str {
        match &self.what {
            What::Track(t) => &t.title,
            What::Album { album, .. } => &album.title,
        }
    }
}

#[derive(Default)]
struct State {
    queue: VecDeque<Job>,
    running: Option<JobId>,
    cancelled: HashSet<JobId>,
    /// Incrémenté par `cancel_all` : les tâches d'une génération antérieure sont annulées.
    generation: u64,
    next_id: JobId,
    started: bool,
    shutdown: bool,
}

struct Inner {
    state: Mutex<State>,
    wake: Condvar,
    on_event: OnEvent,
}

/// File de téléchargements en mémoire, servie par un seul thread démarré à la première mise en file.
pub struct DownloadUseCase {
    inner: Arc<Inner>,
}

impl DownloadUseCase {
    pub fn new(on_event: Arc<dyn Fn(DownloadEvent) + Send + Sync>) -> Self {
        Self {
            inner: Arc::new(Inner {
                state: Mutex::new(State::default()),
                wake: Condvar::new(),
                on_event,
            }),
        }
    }

    pub fn enqueue(
        &self,
        source: Arc<dyn MusicSourcePort>,
        track: RemoteTrack,
        dest: PathBuf,
    ) -> JobId {
        let title = track.title.clone();
        self.push(source, What::Track(track), title, dest)
    }

    /// Met en file un album entier, extrait dans `dir` (les titres de `skip` sont ignorés).
    pub fn enqueue_album(
        &self,
        source: Arc<dyn MusicSourcePort>,
        album: RemoteAlbum,
        skip: HashSet<RemoteRef>,
        dir: PathBuf,
    ) -> JobId {
        let title = album.title.clone();
        self.push(source, What::Album { album, skip }, title, dir)
    }

    fn push(
        &self,
        source: Arc<dyn MusicSourcePort>,
        what: What,
        title: String,
        dest: PathBuf,
    ) -> JobId {
        let id = {
            let mut st = self.inner.state.lock().unwrap();
            let id = st.next_id;
            st.next_id += 1;
            id
        };
        // Queued part avant que la tâche soit visible du thread de travail.
        self.inner.emit(DownloadEvent::Queued { id, title });
        let start = {
            let mut st = self.inner.state.lock().unwrap();
            let generation = st.generation;
            st.queue.push_back(Job {
                id,
                generation,
                source,
                what,
                dest,
            });
            let start = !st.started;
            st.started = true;
            start
        };
        if start {
            let inner = self.inner.clone();
            std::thread::spawn(move || inner.work());
        } else {
            self.inner.wake.notify_one();
        }
        id
    }

    pub fn cancel(&self, id: JobId) {
        let mut st = self.inner.state.lock().unwrap();
        if st.running == Some(id) || st.queue.iter().any(|j| j.id == id) {
            st.cancelled.insert(id);
        }
    }

    pub fn cancel_all(&self) {
        self.inner.state.lock().unwrap().generation += 1;
    }

    pub fn pending(&self) -> usize {
        let st = self.inner.state.lock().unwrap();
        st.queue.len() + usize::from(st.running.is_some())
    }
}

impl Drop for DownloadUseCase {
    fn drop(&mut self) {
        self.inner.state.lock().unwrap().shutdown = true;
        self.inner.wake.notify_all();
    }
}

impl Inner {
    /// Un rappel qui panique ne doit pas tuer le thread de travail.
    fn emit(&self, e: DownloadEvent) {
        let _ = catch_unwind(AssertUnwindSafe(|| (self.on_event)(e)));
    }

    fn is_cancelled(&self, job: &Job) -> bool {
        let st = self.state.lock().unwrap();
        st.cancelled.contains(&job.id) || st.generation > job.generation
    }

    fn next_job(&self) -> Option<Job> {
        let mut st = self.state.lock().unwrap();
        loop {
            if st.shutdown {
                return None;
            }
            if let Some(job) = st.queue.pop_front() {
                st.running = Some(job.id);
                return Some(job);
            }
            st = self.wake.wait(st).unwrap();
        }
    }

    fn work(&self) {
        loop {
            // Un événement n'est jamais émis pendant que le verrou est tenu.
            let Some(job) = self.next_job() else { return };
            let event = catch_unwind(AssertUnwindSafe(|| self.run(&job))).unwrap_or_else(|_| {
                if matches!(job.what, What::Track(_)) {
                    let _ = std::fs::remove_file(part_path(&job.dest));
                }
                DownloadEvent::Failed {
                    id: job.id,
                    title: job.title().to_string(),
                    error: "erreur interne".to_string(),
                }
            });
            let drained = {
                let mut st = self.state.lock().unwrap();
                st.cancelled.remove(&job.id);
                st.running = None;
                st.queue.is_empty()
            };
            self.emit(event);
            if drained {
                self.emit(DownloadEvent::Idle);
            }
        }
    }

    fn run(&self, job: &Job) -> DownloadEvent {
        let id = job.id;
        if self.is_cancelled(job) {
            return DownloadEvent::Cancelled { id };
        }
        let track = match &job.what {
            What::Track(t) => t,
            What::Album { album, skip } => return self.run_album(job, album, skip),
        };
        let part = part_path(&job.dest);
        let result = self.download_to(job, track, &part);
        match result {
            Ok(()) => match std::fs::rename(&part, &job.dest) {
                Ok(()) => DownloadEvent::Finished {
                    id,
                    path: job.dest.clone(),
                    r#ref: track.r#ref.clone(),
                },
                Err(e) => {
                    let _ = std::fs::remove_file(&part);
                    failed(job, SourceError::Io(e.to_string()))
                }
            },
            Err(err) => {
                let _ = std::fs::remove_file(&part);
                match err {
                    SourceError::Cancelled => DownloadEvent::Cancelled { id },
                    e => failed(job, e),
                }
            }
        }
    }

    /// Le port nettoie lui-même ses fichiers partiels (voir `download_album`).
    fn run_album(
        &self,
        job: &Job,
        album: &RemoteAlbum,
        skip: &HashSet<RemoteRef>,
    ) -> DownloadEvent {
        let id = job.id;
        let result =
            job.source
                .download_album(&album.r#ref, &job.dest, skip, &mut |done, total| {
                    if self.is_cancelled(job) {
                        return false;
                    }
                    self.emit(DownloadEvent::Progress { id, done, total });
                    true
                });
        match result {
            Ok(files) => DownloadEvent::FinishedAlbum {
                id,
                files: files.into_iter().map(|(r, p)| (p, r)).collect(),
            },
            Err(SourceError::Cancelled) => DownloadEvent::Cancelled { id },
            Err(e) => failed(job, e),
        }
    }

    fn download_to(&self, job: &Job, track: &RemoteTrack, part: &Path) -> Result<(), SourceError> {
        let io = |e: std::io::Error| SourceError::Io(e.to_string());
        if let Some(parent) = part.parent() {
            std::fs::create_dir_all(parent).map_err(io)?;
        }
        let mut out = BufWriter::new(std::fs::File::create(part).map_err(io)?);
        let id = job.id;
        job.source
            .download(&track.r#ref, &mut out, &mut |done, total| {
                if self.is_cancelled(job) {
                    return false;
                }
                self.emit(DownloadEvent::Progress { id, done, total });
                true
            })?;
        out.flush().map_err(io)
    }
}

fn failed(job: &Job, e: SourceError) -> DownloadEvent {
    DownloadEvent::Failed {
        id: job.id,
        title: job.title().to_string(),
        error: e.to_string(),
    }
}

fn part_path(dest: &Path) -> PathBuf {
    let mut s = dest.as_os_str().to_owned();
    s.push(".part");
    PathBuf::from(s)
}
