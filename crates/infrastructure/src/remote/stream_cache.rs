//! Cache de streaming : télécharge les titres distants et les lit pendant qu'ils grossissent.
//!
//! Fichiers d'un titre, tous nommés `<clé>.*` dans le dossier du cache :
//! - `<clé>.part` : avant l'arrivée des en-têtes, quand l'extension est inconnue ;
//! - `<clé>.<ext>` : le son, complet ou en cours ;
//! - `<clé>.dl` : présent pendant le téléchargement, contient l'identifiant de la source ;
//! - `<clé>.src` : le même, une fois le fichier complet.
//!
//! Ordre des verrous : `state`, puis celui d'un téléchargement (`Download::progress`),
//! puis `clients`. Aucun verrou n'est tenu pendant un accès réseau.

use crate::cast::growing::{CAST_IDLE_LIMIT, GrowingMedia, ReadSeek};
use application::ports::media_resolver_port::{MediaResolver, Resolved};
use application::ports::music_source_port::{MusicSourcePort, StreamBody};
use domain::entities::source::{RemoteRef, SourceId};
use domain::entities::track::Track;
use domain::errors::SourceError;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant, SystemTime};

/// La lecture peut commencer dès que ce début du fichier est arrivé.
const READY_BYTES: u64 = 512 * 1024;
const CHUNK: usize = 64 * 1024;
const PART: &str = "part";
const RUNNING: &str = "dl";
const DONE: &str = "src";

/// Ouvre le décodeur sur le début reçu, comme le fera le lecteur, et l'abandonne.
fn decoder_probe(reader: GrowingReader) {
    let _ = rodio::Decoder::new(std::io::BufReader::new(reader));
}

/// Nom de fichier d'un titre distant : `"<source>/<item>"` haché, en 16 caractères hexadécimaux.
pub fn cache_key(r: &RemoteRef) -> String {
    let mut h = DefaultHasher::new();
    format!("{}/{}", r.source.0, r.item).hash(&mut h);
    format!("{:016x}", h.finish())
}

/// Refus définitif d'un titre : « <titre> : <raison> ».
fn refused(track: &Track, reason: &str) -> Resolved {
    Resolved::Failed(format!("{} : {reason}", track.title))
}

/// Raison d'un refus sans message de la source (`SourceError::NotFound`).
const NO_STREAM: &str = "écoute indisponible";

fn failure(track: &Track) -> Resolved {
    Resolved::Failed(format!("{} : lecture impossible (réseau)", track.title))
}

/// Extension sûre pour un nom de fichier, tirée de ce que dit le serveur.
fn clean_ext(ext: &str) -> String {
    let e: String = ext
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(8)
        .collect::<String>()
        .to_ascii_lowercase();
    if e.is_empty() || [PART, RUNNING, DONE].contains(&e.as_str()) {
        "bin".into()
    } else {
        e
    }
}

/// Marque un fichier comme lu à l'instant.
fn touch(path: &Path) {
    if let Ok(f) = File::options().write(true).open(path) {
        let _ = f.set_modified(SystemTime::now());
    }
}

/// Fichiers du cache regroupés par clé : (extension, chemin).
fn files_by_key(dir: &Path) -> HashMap<String, Vec<(String, PathBuf)>> {
    let mut out: HashMap<String, Vec<(String, PathBuf)>> = HashMap::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in entries.flatten() {
        let name = e.file_name();
        let Some((key, ext)) = name.to_str().and_then(|n| n.split_once('.')) else {
            continue;
        };
        if key.len() == 16 && key.chars().all(|c| c.is_ascii_hexdigit()) {
            out.entry(key.to_string())
                .or_default()
                .push((ext.to_string(), e.path()));
        }
    }
    out
}

/// Le son d'un titre complet, d'après ses fichiers.
fn complete_media(files: &[(String, PathBuf)]) -> Option<PathBuf> {
    let has = |x: &str| files.iter().any(|(e, _)| e == x);
    if !has(DONE) || has(RUNNING) {
        return None;
    }
    files
        .iter()
        .find(|(e, _)| ![PART, RUNNING, DONE].contains(&e.as_str()))
        .map(|(_, p)| p.clone())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    Running,
    Complete,
    Failed,
    /// La source refuse ce titre (pas d'écoute, session expirée…) : inutile de reprendre.
    /// La raison est dans `Progress::reason`.
    Unavailable,
    Cancelled,
}

struct Progress {
    /// `<clé>.part`, puis `<clé>.<ext>` dès les en-têtes reçus.
    path: PathBuf,
    received: u64,
    total: Option<u64>,
    status: Status,
    /// Message de la source pour un refus `SourceError::Plain` (texte fixe, sans URL) ;
    /// sinon le refus est `NO_STREAM`.
    reason: Option<String>,
    /// Demandé comme titre en cours, et pas seulement préchargé.
    current: bool,
    probe: Probe,
}

/// Où en est l'essai du décodeur sur le début du fichier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Probe {
    Waiting,
    Running,
    Done,
}

impl Progress {
    /// Raison d'un refus `Unavailable`.
    fn refusal(&self) -> &str {
        self.reason.as_deref().unwrap_or(NO_STREAM)
    }

    /// Erreur rendue au lecteur d'un téléchargement qui a échoué.
    fn read_error(&self) -> std::io::Error {
        match self.status {
            Status::Unavailable => std::io::Error::other(self.refusal().to_string()),
            _ => network(),
        }
    }
}

/// Un téléchargement, partagé entre son fil et les lecteurs du fichier.
struct Download {
    r#ref: RemoteRef,
    key: String,
    progress: Mutex<Progress>,
    /// Réveille les lecteurs (octets reçus, fin) et le fil qui attend une reprise (arrêt).
    changed: Condvar,
}

impl Download {
    fn lock(&self) -> MutexGuard<'_, Progress> {
        self.progress.lock().unwrap()
    }

    fn is_running(&self) -> bool {
        self.lock().status == Status::Running
    }
}

/// Ce qu'a donné une connexion au serveur.
enum Outcome {
    /// Fichier entier reçu.
    Done,
    /// Flux coupé : une reprise est possible.
    Cut,
    /// Erreur locale (disque) : inutile de reprendre.
    Broken,
    /// Téléchargement arrêté de l'extérieur.
    Stopped,
}

#[derive(Default)]
struct State {
    downloads: HashMap<String, Arc<Download>>,
    current: Option<RemoteRef>,
    next: Option<RemoteRef>,
    /// Clés des fichiers partagés (cast) : jamais effacées par `evict`.
    shared: HashSet<String>,
}

impl State {
    fn wanted(&self, key: &str) -> bool {
        [&self.current, &self.next]
            .into_iter()
            .flatten()
            .any(|r| cache_key(r) == key)
    }
}

pub struct StreamCache {
    me: Weak<StreamCache>,
    dir: PathBuf,
    cap: u64,
    /// Attentes avant chaque reprise après une coupure.
    retry_delays: [Duration; 3],
    /// Essai du décodeur, sur son propre fil, avant d'annoncer prêt un fichier en cours :
    /// le lecteur ouvre son décodeur sous le verrou du lecteur, il ne doit pas y attendre
    /// le réseau (une grosse pochette au début du fichier, par exemple).
    probe: Option<fn(GrowingReader)>,
    clients: Mutex<HashMap<SourceId, Arc<dyn MusicSourcePort>>>,
    state: Mutex<State>,
    /// Notifiée (avec `state`) quand un téléchargement se termine.
    settled: Condvar,
    /// Octets reçus des serveurs depuis le lancement : le réseau répond.
    network_bytes: AtomicU64,
}

impl StreamCache {
    pub fn new(dir: PathBuf, cap_bytes: u64) -> Arc<Self> {
        Self::build(
            dir,
            cap_bytes,
            [1, 3, 10].map(Duration::from_secs),
            Some(decoder_probe),
        )
    }

    #[cfg(test)]
    pub(crate) fn with_delays(dir: PathBuf, cap: u64, retry_delays: [Duration; 3]) -> Arc<Self> {
        Self::build(dir, cap, retry_delays, None)
    }

    #[cfg(test)]
    fn with_probe(
        dir: PathBuf,
        retry_delays: [Duration; 3],
        probe: fn(GrowingReader),
    ) -> Arc<Self> {
        Self::build(dir, u64::MAX, retry_delays, Some(probe))
    }

    fn build(
        dir: PathBuf,
        cap: u64,
        retry_delays: [Duration; 3],
        probe: Option<fn(GrowingReader)>,
    ) -> Arc<Self> {
        let _ = std::fs::create_dir_all(&dir);
        drop_unfinished(&dir);
        Arc::new_cyclic(|me| Self {
            me: me.clone(),
            dir,
            cap,
            retry_delays,
            probe,
            clients: Mutex::new(HashMap::new()),
            state: Mutex::new(State::default()),
            settled: Condvar::new(),
            network_bytes: AtomicU64::new(0),
        })
    }

    pub fn set_client(&self, source: SourceId, client: Arc<dyn MusicSourcePort>) {
        self.clients.lock().unwrap().insert(source, client);
    }

    /// Le client d'une source, s'il est connu.
    pub fn client(&self, source: &SourceId) -> Option<Arc<dyn MusicSourcePort>> {
        self.clients.lock().unwrap().get(source).cloned()
    }

    /// La source est supprimée : plus aucun téléchargement ne peut partir pour elle.
    pub fn remove_client(&self, source: &SourceId) {
        self.clients.lock().unwrap().remove(source);
    }

    /// Arrête les téléchargements de la source et efface ses fichiers. Son client reste
    /// connu : `set_client` le remplace, `remove_client` l'oublie.
    pub fn forget_source(&self, source: &SourceId) {
        let mut st = self.state.lock().unwrap();
        let mine: Vec<String> = st
            .downloads
            .iter()
            .filter(|(_, d)| &d.r#ref.source == source)
            .map(|(k, _)| k.clone())
            .collect();
        for key in mine {
            if let Some(d) = st.downloads.remove(&key) {
                self.cancel(&d);
            }
        }
        let st = &mut *st;
        for slot in [&mut st.current, &mut st.next] {
            if slot.as_ref().is_some_and(|r| &r.source == source) {
                *slot = None;
            }
        }
        let wanted = source.0.to_string();
        for (_, files) in files_by_key(&self.dir) {
            let owned = files.iter().any(|(e, p)| {
                (e == DONE || e == RUNNING)
                    && std::fs::read_to_string(p).is_ok_and(|s| s.trim() == wanted)
            });
            if owned {
                for (_, p) in files {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
        self.settled.notify_all();
    }

    /// Dossier du cache : tous ses fichiers y sont.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Lecteur d'un fichier en cours de téléchargement ; `None` s'il ne l'est pas.
    pub fn open_reader(&self, path: &Path) -> Option<GrowingReader> {
        let key = path.file_stem()?.to_str()?;
        let st = self.state.lock().unwrap();
        let download = st.downloads.get(key)?.clone();
        let p = download.lock();
        if p.status != Status::Running || p.path != path {
            return None;
        }
        let file = File::open(path).ok()?;
        drop(p);
        Some(GrowingReader {
            file,
            pos: 0,
            download,
            idle: None,
        })
    }

    /// Remplace les fichiers partagés : ils ne sont pas effacés tant qu'ils le restent.
    pub fn set_shared(&self, paths: Vec<PathBuf>) {
        let keys = paths
            .iter()
            .filter_map(|p| Some(p.file_stem()?.to_str()?.to_string()))
            .collect();
        self.state.lock().unwrap().shared = keys;
    }

    /// Vrai tant que le fichier `path` se télécharge : sa lecture peut attendre des octets.
    pub fn is_growing(&self, path: &Path) -> bool {
        let Some(key) = path.file_stem().and_then(|k| k.to_str()) else {
            return false;
        };
        let st = self.state.lock().unwrap();
        st.downloads.get(key).is_some_and(|d| {
            let p = d.lock();
            p.status == Status::Running && p.path == path
        })
    }

    /// Octets reçus des serveurs depuis le lancement, tous titres confondus.
    pub fn network_bytes(&self) -> u64 {
        self.network_bytes.load(Ordering::Relaxed)
    }

    /// Part (0 à 1) du fichier `path` déjà reçue pendant son téléchargement, 0 si sa
    /// taille est inconnue ; `None` s'il ne se télécharge pas.
    pub fn received_share(&self, path: &Path) -> Option<f64> {
        let key = path.file_stem()?.to_str()?;
        let st = self.state.lock().unwrap();
        let d = st.downloads.get(key)?;
        let p = d.lock();
        if p.status != Status::Running || p.path != path {
            return None;
        }
        Some(match p.total {
            Some(t) if t > 0 => (p.received as f64 / t as f64).min(1.0),
            _ => 0.0,
        })
    }

    /// Lance l'essai du décodeur sur le début du fichier ; vrai une fois fini.
    fn probed(&self, d: &Arc<Download>, p: &mut Progress) -> bool {
        let Some(probe) = self.probe else {
            return true;
        };
        if p.probe != Probe::Waiting {
            return p.probe == Probe::Done;
        }
        let Ok(file) = File::open(&p.path) else {
            p.probe = Probe::Done;
            return true;
        };
        let reader = GrowingReader {
            file,
            pos: 0,
            download: d.clone(),
            idle: None,
        };
        let download = d.clone();
        let spawned = std::thread::Builder::new()
            .name("stream-probe".into())
            .spawn(move || {
                probe(reader);
                download.lock().probe = Probe::Done;
            });
        p.probe = if spawned.is_ok() {
            Probe::Running
        } else {
            Probe::Done
        };
        p.probe == Probe::Done
    }

    fn media_of(&self, key: &str) -> Option<PathBuf> {
        let prefix = format!("{key}.");
        let files: Vec<(String, PathBuf)> = std::fs::read_dir(&self.dir)
            .ok()?
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let ext = name.strip_prefix(&prefix)?.to_string();
                Some((ext, e.path()))
            })
            .collect();
        complete_media(&files)
    }

    /// Arrête un téléchargement et efface ses fichiers. Son fil n'écrit plus rien ensuite :
    /// il crée et renomme ses fichiers sous le même verrou, après avoir vu son état.
    fn cancel(&self, d: &Download) {
        let mut p = d.lock();
        if p.status == Status::Running {
            p.status = Status::Cancelled;
            let _ = std::fs::remove_file(&p.path);
            let _ = std::fs::remove_file(self.sidecar(&d.key, RUNNING));
        }
        d.changed.notify_all();
    }

    /// Arrête ce qui n'est ni le titre en cours ni le suivant : au plus deux téléchargements.
    fn cancel_strays(&self, st: &mut State) {
        let strays: Vec<String> = st
            .downloads
            .iter()
            .filter(|(k, d)| !st.wanted(k) && d.lock().status != Status::Complete)
            .map(|(k, _)| k.clone())
            .collect();
        for key in strays {
            if let Some(d) = st.downloads.remove(&key) {
                self.cancel(&d);
            }
        }
    }

    fn sidecar(&self, key: &str, ext: &str) -> PathBuf {
        self.dir.join(format!("{key}.{ext}"))
    }

    /// Lance le téléchargement d'un titre ; faux sans client pour sa source.
    fn start(&self, st: &mut State, r: &RemoteRef, current: bool) -> bool {
        let Some(client) = self.clients.lock().unwrap().get(&r.source).cloned() else {
            return false;
        };
        let Some(me) = self.me.upgrade() else {
            return false;
        };
        let key = cache_key(r);
        let download = Arc::new(Download {
            r#ref: r.clone(),
            key: key.clone(),
            progress: Mutex::new(Progress {
                path: self.sidecar(&key, PART),
                received: 0,
                total: None,
                status: Status::Running,
                reason: None,
                current,
                probe: Probe::Waiting,
            }),
            changed: Condvar::new(),
        });
        let d = download.clone();
        let spawned = std::thread::Builder::new()
            .name("stream-cache".into())
            .spawn(move || me.run(&d, client.as_ref()));
        if spawned.is_err() {
            return false;
        }
        st.downloads.insert(key, download);
        true
    }

    /// Lance le suivant si le titre en cours ne se télécharge plus.
    fn start_next(&self, st: &mut State) {
        let Some(next) = st.next.clone() else {
            return;
        };
        let key = cache_key(&next);
        let busy = |k: &str| st.downloads.get(k).is_some_and(|d| d.is_running());
        if let Some(cur) = &st.current {
            let cur = cache_key(cur);
            if cur == key || busy(&cur) {
                return;
            }
        }
        if st.downloads.contains_key(&key) || self.media_of(&key).is_some() {
            return;
        }
        self.start(st, &next, false);
    }

    /// Fil d'un téléchargement : connexions successives jusqu'au fichier entier.
    fn run(&self, d: &Download, client: &dyn MusicSourcePort) {
        let mut file = {
            let p = d.lock();
            if p.status != Status::Running {
                return;
            }
            // Le système (ou l'utilisateur) a pu vider le dossier cache depuis le lancement.
            let marked = std::fs::create_dir_all(&self.dir).and_then(|_| {
                std::fs::write(self.sidecar(&d.key, RUNNING), d.r#ref.source.0.to_string())
            });
            match marked.and_then(|_| File::create(&p.path)) {
                Ok(f) => f,
                Err(_) => {
                    drop(p);
                    return self.finish(d, Status::Failed);
                }
            }
        };
        let mut named = false;
        let mut retries = 0;
        loop {
            let from = d.lock().received;
            // Erreurs du serveur ou du flux ignorées : elles peuvent porter l'URL.
            let outcome = match client.open_stream(&d.r#ref, from) {
                Ok(body) => self.receive(d, body, &mut file, &mut named, &mut retries),
                Err(SourceError::NotFound) => {
                    return self.finish(d, Status::Unavailable);
                }
                // Message déjà en français, sans URL : refus définitif, sans reprise.
                Err(SourceError::Plain(msg)) => {
                    d.lock().reason = Some(msg);
                    return self.finish(d, Status::Unavailable);
                }
                Err(_) => Outcome::Cut,
            };
            match outcome {
                Outcome::Done => return self.finish(d, Status::Complete),
                Outcome::Broken => return self.finish(d, Status::Failed),
                Outcome::Stopped => return,
                Outcome::Cut => {}
            }
            let Some(delay) = self.retry_delays.get(retries).copied() else {
                return self.finish(d, Status::Failed);
            };
            let p = d.lock();
            let (p, _) = d
                .changed
                .wait_timeout_while(p, delay, |p| p.status == Status::Running)
                .unwrap();
            if p.status != Status::Running {
                return;
            }
            retries += 1;
        }
    }

    /// Recopie une connexion dans le fichier. Remet `retries` à zéro dès qu'un octet arrive.
    fn receive(
        &self,
        d: &Download,
        mut body: StreamBody,
        file: &mut File,
        named: &mut bool,
        retries: &mut usize,
    ) -> Outcome {
        {
            let mut p = d.lock();
            if p.status != Status::Running {
                return Outcome::Stopped;
            }
            if !*named {
                let path = self.sidecar(&d.key, &clean_ext(&body.ext));
                if std::fs::rename(&p.path, &path).is_err() {
                    return Outcome::Broken;
                }
                p.path = path;
                *named = true;
            }
            if p.total.is_none() {
                p.total = body.total;
            }
        }
        let mut buf = vec![0u8; CHUNK];
        loop {
            let n = match body.reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => return Outcome::Cut,
            };
            if file.write_all(&buf[..n]).is_err() {
                return Outcome::Broken;
            }
            let mut p = d.lock();
            if p.status != Status::Running {
                return Outcome::Stopped;
            }
            p.received += n as u64;
            self.network_bytes.fetch_add(n as u64, Ordering::Relaxed);
            *retries = 0;
            d.changed.notify_all();
        }
        let p = d.lock();
        match p.status {
            Status::Running if p.total.is_some_and(|t| p.received < t) => Outcome::Cut,
            Status::Running => Outcome::Done,
            _ => Outcome::Stopped,
        }
    }

    /// Fin d'un téléchargement : fichier complet ou abandonné.
    fn finish(&self, d: &Download, status: Status) {
        {
            let mut p = d.lock();
            if p.status != Status::Running {
                return;
            }
            let done = status == Status::Complete
                && std::fs::rename(self.sidecar(&d.key, RUNNING), self.sidecar(&d.key, DONE))
                    .is_ok();
            if done {
                touch(&p.path);
                p.status = Status::Complete;
            } else {
                p.status = match status {
                    Status::Unavailable => Status::Unavailable,
                    _ => Status::Failed,
                };
                let _ = std::fs::remove_file(&p.path);
                let _ = std::fs::remove_file(self.sidecar(&d.key, RUNNING));
            }
            d.changed.notify_all();
        }
        let mut st = self.state.lock().unwrap();
        let mine = st
            .downloads
            .get(&d.key)
            .is_some_and(|x| std::ptr::eq(Arc::as_ptr(x), d));
        if mine && d.lock().status == Status::Complete {
            st.downloads.remove(&d.key);
            self.evict(&st);
        }
        self.start_next(&mut st);
        self.settled.notify_all();
    }

    /// Ramène le dossier sous le plafond en effaçant les fichiers lus il y a le plus
    /// longtemps, sauf le titre en cours, le suivant, les fichiers partagés et ceux qui se téléchargent.
    fn evict(&self, st: &State) {
        let files = files_by_key(&self.dir);
        let size = |p: &Path| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        let mut total: u64 = files.values().flatten().map(|(_, p)| size(p)).sum();
        if total <= self.cap {
            return;
        }
        let keep: HashSet<&String> = st.downloads.keys().collect();
        let mut old: Vec<(SystemTime, &Vec<(String, PathBuf)>)> = files
            .iter()
            .filter(|(k, _)| !keep.contains(k) && !st.wanted(k) && !st.shared.contains(*k))
            .filter_map(|(_, f)| {
                let media = complete_media(f)?;
                let read = std::fs::metadata(media).and_then(|m| m.modified()).ok()?;
                Some((read, f))
            })
            .collect();
        old.sort_by_key(|(t, _)| *t);
        for (_, f) in old {
            if total <= self.cap {
                break;
            }
            for (_, p) in f {
                let n = size(p);
                if std::fs::remove_file(p).is_ok() {
                    total = total.saturating_sub(n);
                }
            }
        }
    }

    #[cfg(test)]
    fn wait_received(&self, r: &RemoteRef, n: u64) {
        let d = self.state.lock().unwrap().downloads[&cache_key(r)].clone();
        let p = d.lock();
        let (p, _) = d
            .changed
            .wait_timeout_while(p, Duration::from_secs(10), |p| {
                p.received < n && p.status == Status::Running
            })
            .unwrap();
        assert!(p.received >= n, "{} octets reçus sur {n}", p.received);
    }

    /// Attend qu'aucun téléchargement ne tourne ni ne soit en train de finir.
    #[cfg(test)]
    fn wait_idle(&self) {
        let st = self.state.lock().unwrap();
        let (_st, t) = self
            .settled
            .wait_timeout_while(st, Duration::from_secs(10), |st| {
                st.downloads
                    .values()
                    .any(|d| matches!(d.lock().status, Status::Running | Status::Complete))
            })
            .unwrap();
        assert!(!t.timed_out(), "téléchargements toujours en cours");
    }

    #[cfg(test)]
    fn is_downloading(&self, r: &RemoteRef) -> bool {
        let st = self.state.lock().unwrap();
        st.downloads
            .get(&cache_key(r))
            .is_some_and(|d| d.is_running())
    }
}

/// Au démarrage, rien ne se télécharge : tout fichier inachevé ou sans fiche est effacé.
fn drop_unfinished(dir: &Path) {
    for (_, files) in files_by_key(dir) {
        if complete_media(&files).is_none() {
            for (_, p) in files {
                let _ = std::fs::remove_file(p);
            }
        } else {
            for (_, p) in files.iter().filter(|(e, _)| e == PART) {
                let _ = std::fs::remove_file(p);
            }
        }
    }
}

impl MediaResolver for StreamCache {
    fn resolve(&self, track: &Track) -> Resolved {
        let Some(r) = &track.remote else {
            let mut st = self.state.lock().unwrap();
            st.current = None;
            self.cancel_strays(&mut st);
            self.start_next(&mut st);
            return Resolved::Ready(track.path.clone());
        };
        let key = cache_key(r);
        let mut st = self.state.lock().unwrap();
        st.current = Some(r.clone());
        self.cancel_strays(&mut st);
        if let Some(d) = st.downloads.get(&key).cloned() {
            let mut p = d.lock();
            match p.status {
                Status::Running => {
                    p.current = true;
                    if p.received >= READY_BYTES && self.probed(&d, &mut p) {
                        return Resolved::Ready(p.path.clone());
                    }
                    return Resolved::Pending;
                }
                // Échec pendant qu'il était le titre en cours : il est sauté.
                Status::Failed if p.current => {
                    drop(p);
                    st.downloads.remove(&key);
                    return failure(track);
                }
                // Échec d'un préchargement : un nouveau téléchargement part.
                Status::Unavailable if p.current => {
                    let reason = p.refusal().to_string();
                    drop(p);
                    st.downloads.remove(&key);
                    return refused(track, &reason);
                }
                Status::Failed | Status::Unavailable => {
                    drop(p);
                    st.downloads.remove(&key);
                }
                // Complet, en train d'être rangé : le disque fait foi.
                Status::Complete | Status::Cancelled => {}
            }
        }
        if let Some(path) = self.media_of(&key) {
            touch(&path);
            return Resolved::Ready(path);
        }
        if self.start(&mut st, r, true) {
            Resolved::Pending
        } else {
            failure(track)
        }
    }

    fn prefetch(&self, next: Option<&Track>) {
        let mut st = self.state.lock().unwrap();
        st.next = next.and_then(|t| t.remote.clone());
        self.cancel_strays(&mut st);
        self.start_next(&mut st);
    }
}

impl GrowingMedia for StreamCache {
    fn open_growing(&self, path: &Path) -> Option<(Box<dyn ReadSeek>, Option<u64>)> {
        let reader = self.open_reader(path)?.with_idle_limit(CAST_IDLE_LIMIT);
        let total = reader.byte_len();
        Some((Box::new(reader), total))
    }

    fn received_share(&self, path: &Path) -> Option<f64> {
        StreamCache::received_share(self, path)
    }

    fn keep_shared(&self, paths: Vec<PathBuf>) {
        self.set_shared(paths);
    }
}

/// Lecture d'un fichier qui grossit : attend les octets qui manquent au lieu de finir.
pub struct GrowingReader {
    file: File,
    pos: u64,
    download: Arc<Download>,
    /// Délai sans octet nouveau au bout duquel une attente échoue ; `None` : sans limite.
    idle: Option<Duration>,
}

/// Textes fixes : jamais l'erreur du flux, qui peut porter l'URL.
fn stopped() -> std::io::Error {
    std::io::Error::other("téléchargement arrêté")
}

fn idle() -> std::io::Error {
    std::io::Error::new(ErrorKind::TimedOut, "aucun octet reçu")
}

fn network() -> std::io::Error {
    std::io::Error::other("lecture impossible (réseau)")
}

impl GrowingReader {
    /// Les attentes échouent (`TimedOut`) après `limit` sans octet nouveau.
    pub fn with_idle_limit(mut self, limit: Duration) -> Self {
        self.idle = Some(limit);
        self
    }

    /// Attend un changement du téléchargement. Avec une limite, le délai repart à chaque
    /// progrès de `received` (`seen`) ; sans progrès avant son terme, l'attente échoue.
    fn wait_change<'a>(
        &self,
        p: MutexGuard<'a, Progress>,
        seen: &mut (u64, Instant),
    ) -> std::io::Result<MutexGuard<'a, Progress>> {
        let d = &self.download;
        let Some(limit) = self.idle else {
            return Ok(d.changed.wait(p).unwrap());
        };
        if p.received != seen.0 {
            *seen = (p.received, Instant::now());
        }
        let left = limit.saturating_sub(seen.1.elapsed());
        if left.is_zero() {
            return Err(idle());
        }
        Ok(d.changed.wait_timeout(p, left).unwrap().0)
    }

    /// Taille du fichier entier, si le serveur l'a donnée.
    pub fn byte_len(&self) -> Option<u64> {
        self.download.lock().total
    }

    /// Attend que l'octet `target` soit reçu (ou le fichier complet) ; renvoie les octets
    /// reçus.
    fn wait_until(&self, target: u64) -> std::io::Result<u64> {
        let d = &self.download;
        let mut p = d.lock();
        let mut seen = (p.received, Instant::now());
        loop {
            match p.status {
                Status::Cancelled => return Err(stopped()),
                _ if p.received >= target => return Ok(p.received),
                Status::Complete => return Ok(p.received),
                Status::Failed | Status::Unavailable => return Err(p.read_error()),
                Status::Running => p = self.wait_change(p, &mut seen)?,
            }
        }
    }

    /// Taille entière : donnée par le serveur, ou connue à la fin du téléchargement.
    fn wait_total(&self) -> std::io::Result<u64> {
        let d = &self.download;
        let mut p = d.lock();
        let mut seen = (p.received, Instant::now());
        loop {
            match (p.status, p.total) {
                (Status::Cancelled, _) => return Err(stopped()),
                (_, Some(t)) => return Ok(t),
                (Status::Complete, None) => return Ok(p.received),
                (Status::Failed | Status::Unavailable, None) => return Err(p.read_error()),
                (Status::Running, None) => p = self.wait_change(p, &mut seen)?,
            }
        }
    }
}

impl Read for GrowingReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let received = self.wait_until(self.pos + 1)?;
        if received <= self.pos {
            return Ok(0);
        }
        let n = (received - self.pos).min(buf.len() as u64) as usize;
        self.file.seek(SeekFrom::Start(self.pos))?;
        let got = self.file.read(&mut buf[..n])?;
        self.pos += got as u64;
        Ok(got)
    }
}

impl Seek for GrowingReader {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        let target = match pos {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::Current(delta) => self.pos.checked_add_signed(delta),
            SeekFrom::End(delta) => self.wait_total()?.checked_add_signed(delta),
        }
        .ok_or_else(|| std::io::Error::new(ErrorKind::InvalidInput, "position invalide"))?;
        self.wait_until(target)?;
        self.pos = target;
        Ok(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::entities::source::{RemoteAlbum, RemoteArtist, RemoteTrack, SearchResults};
    use domain::errors::SourceError;
    use std::collections::HashSet;
    use std::io::Write;
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::time::SystemTime;

    const KIB: usize = 1024;
    const WAIT: Duration = Duration::from_secs(10);

    enum Cmd {
        Bytes(usize),
        Cut,
    }

    /// Ouverture vue par la fausse source : titre, `from`, et la commande du flux
    /// si ce titre est servi à la main.
    type Open = (String, u64, Option<Sender<Cmd>>);

    /// Fausse source : sert `data[item]`, d'un coup ou au rythme des commandes reçues.
    struct Fake {
        data: HashMap<String, Vec<u8>>,
        manual: HashSet<String>,
        fail_opens: Mutex<usize>,
        /// Erreur rendue par toutes les ouvertures qui suivent, si elle est donnée.
        fail_with: Mutex<Option<SourceError>>,
        opens: Mutex<Vec<(String, u64)>>,
        open_tx: Mutex<Sender<Open>>,
    }

    impl Fake {
        fn new(data: &[(&str, Vec<u8>)], manual: &[&str]) -> (Arc<Self>, Receiver<Open>) {
            let (tx, rx) = mpsc::channel();
            let fake = Fake {
                data: data
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.clone()))
                    .collect(),
                manual: manual.iter().map(|s| s.to_string()).collect(),
                fail_opens: Mutex::new(0),
                fail_with: Mutex::new(None),
                opens: Mutex::new(Vec::new()),
                open_tx: Mutex::new(tx),
            };
            (Arc::new(fake), rx)
        }

        fn open_count(&self) -> usize {
            self.opens.lock().unwrap().len()
        }
    }

    /// Flux servi à la main : ne rend que les octets autorisés par les commandes.
    struct Manual {
        data: Vec<u8>,
        pos: usize,
        budget: usize,
        rx: Receiver<Cmd>,
    }

    impl Read for Manual {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.pos == self.data.len() {
                return Ok(0);
            }
            while self.budget == 0 {
                match self.rx.recv() {
                    Ok(Cmd::Bytes(n)) => self.budget += n,
                    Ok(Cmd::Cut) | Err(_) => {
                        return Err(std::io::Error::other("coupure"));
                    }
                }
            }
            let n = buf.len().min(self.budget).min(self.data.len() - self.pos);
            buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
            self.pos += n;
            self.budget -= n;
            Ok(n)
        }
    }

    impl MusicSourcePort for Fake {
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
            Err(SourceError::NotFound)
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
            Ok(())
        }

        fn open_stream(&self, track: &RemoteRef, from: u64) -> Result<StreamBody, SourceError> {
            self.opens.lock().unwrap().push((track.item.clone(), from));
            let tx = self.open_tx.lock().unwrap().clone();
            let failing = {
                let mut n = self.fail_opens.lock().unwrap();
                let fail = *n > 0;
                *n = n.saturating_sub(1);
                fail
            };
            if failing {
                let _ = tx.send((track.item.clone(), from, None));
                return Err(SourceError::Unreachable("hors ligne".into()));
            }
            if let Some(e) = self.fail_with.lock().unwrap().clone() {
                let _ = tx.send((track.item.clone(), from, None));
                return Err(e);
            }
            let data = self.data.get(&track.item).ok_or(SourceError::NotFound)?;
            let total = Some(data.len() as u64);
            let rest = data[from as usize..].to_vec();
            let reader: Box<dyn Read + Send> = if self.manual.contains(&track.item) {
                let (ctx, crx) = mpsc::channel();
                let _ = tx.send((track.item.clone(), from, Some(ctx)));
                Box::new(Manual {
                    data: rest,
                    pos: 0,
                    budget: 0,
                    rx: crx,
                })
            } else {
                let _ = tx.send((track.item.clone(), from, None));
                Box::new(std::io::Cursor::new(rest))
            };
            Ok(StreamBody {
                reader,
                total,
                ext: "mp3".into(),
            })
        }
    }

    fn bytes(len: usize, seed: u8) -> Vec<u8> {
        (0..len)
            .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
            .collect()
    }

    fn track(source: &SourceId, item: &str) -> Track {
        let mut t = Track::new(format!("Titre {item}"), "Artiste", "Album", PathBuf::new());
        t.remote = Some(RemoteRef {
            source: source.clone(),
            item: item.into(),
        });
        t
    }

    fn rref(t: &Track) -> RemoteRef {
        t.remote.clone().unwrap()
    }

    fn fast(dir: &Path, cap: u64) -> Arc<StreamCache> {
        StreamCache::with_delays(dir.to_path_buf(), cap, [Duration::from_millis(1); 3])
    }

    fn media_path(dir: &Path, t: &Track) -> PathBuf {
        dir.join(format!("{}.mp3", cache_key(&rref(t))))
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    fn set_mtime(path: &Path, secs_ago: u64) {
        let f = std::fs::File::options().write(true).open(path).unwrap();
        f.set_modified(SystemTime::now() - Duration::from_secs(secs_ago))
            .unwrap();
    }

    fn mtime(path: &Path) -> SystemTime {
        std::fs::metadata(path).unwrap().modified().unwrap()
    }

    #[test]
    fn cache_key_is_16_hex_of_source_and_item() {
        let r = RemoteRef {
            source: SourceId::new(),
            item: "42".into(),
        };
        let k = cache_key(&r);
        assert_eq!(k.len(), 16);
        assert!(k.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(k, cache_key(&r.clone()));
    }

    #[test]
    fn ready_after_512_kib_then_complete() {
        let dir = tempfile::tempdir().unwrap();
        let src = SourceId::new();
        let data = bytes(800 * KIB, 1);
        let (fake, opens) = Fake::new(&[("a", data.clone())], &["a"]);
        let cache = fast(dir.path(), u64::MAX);
        cache.set_client(src.clone(), fake.clone());
        let a = track(&src, "a");

        assert_eq!(cache.resolve(&a), Resolved::Pending);
        let (_, from, ctl) = opens.recv_timeout(WAIT).unwrap();
        assert_eq!(from, 0);
        let ctl = ctl.unwrap();
        ctl.send(Cmd::Bytes(512 * KIB - 1)).unwrap();
        cache.wait_received(&rref(&a), (512 * KIB - 1) as u64);
        assert_eq!(cache.resolve(&a), Resolved::Pending);

        ctl.send(Cmd::Bytes(1)).unwrap();
        cache.wait_received(&rref(&a), (512 * KIB) as u64);
        let path = media_path(dir.path(), &a);
        assert_eq!(cache.resolve(&a), Resolved::Ready(path.clone()));

        ctl.send(Cmd::Bytes(data.len())).unwrap();
        cache.wait_idle();
        assert_eq!(cache.resolve(&a), Resolved::Ready(path.clone()));
        assert_eq!(std::fs::read(&path).unwrap(), data);
        assert!(cache.open_reader(&path).is_none(), "fichier complet");
        assert_eq!(fake.open_count(), 1);
    }

    #[test]
    fn is_growing_until_the_download_completes() {
        let dir = tempfile::tempdir().unwrap();
        let src = SourceId::new();
        let data = bytes(600 * KIB, 9);
        let (fake, opens) = Fake::new(&[("a", data.clone())], &["a"]);
        let cache = fast(dir.path(), u64::MAX);
        cache.set_client(src.clone(), fake);
        let a = track(&src, "a");
        let path = media_path(dir.path(), &a);
        assert!(!cache.is_growing(&path), "pas encore demandé");

        cache.resolve(&a);
        let (_, _, ctl) = opens.recv_timeout(WAIT).unwrap();
        let ctl = ctl.unwrap();
        ctl.send(Cmd::Bytes(512 * KIB)).unwrap();
        cache.wait_received(&rref(&a), (512 * KIB) as u64);
        assert!(cache.is_growing(&path));
        assert!(!cache.is_growing(&dir.path().join("autre.mp3")));

        ctl.send(Cmd::Bytes(data.len())).unwrap();
        cache.wait_idle();
        assert!(!cache.is_growing(&path), "fichier complet");
    }

    #[test]
    fn small_file_is_ready_once_complete() {
        let dir = tempfile::tempdir().unwrap();
        let src = SourceId::new();
        let data = bytes(10 * KIB, 2);
        let (fake, _opens) = Fake::new(&[("a", data.clone())], &[]);
        let cache = fast(dir.path(), u64::MAX);
        cache.set_client(src.clone(), fake);
        let a = track(&src, "a");
        cache.resolve(&a);
        cache.wait_idle();
        let path = media_path(dir.path(), &a);
        assert_eq!(cache.resolve(&a), Resolved::Ready(path.clone()));
        assert_eq!(std::fs::read(&path).unwrap(), data);
    }

    #[test]
    fn complete_file_is_ready_without_network() {
        let dir = tempfile::tempdir().unwrap();
        let src = SourceId::new();
        let (fake, _opens) = Fake::new(&[("a", bytes(20 * KIB, 3))], &[]);
        let a = track(&src, "a");
        {
            let cache = fast(dir.path(), u64::MAX);
            cache.set_client(src.clone(), fake.clone());
            cache.resolve(&a);
            cache.wait_idle();
        }
        let path = media_path(dir.path(), &a);
        set_mtime(&path, 3600);
        let before = mtime(&path);

        // Nouveau cache, sans aucun client : rien ne peut passer par le réseau.
        let cache = fast(dir.path(), u64::MAX);
        assert_eq!(cache.resolve(&a), Resolved::Ready(path.clone()));
        assert!(mtime(&path) > before, "heure de lecture mise à jour");
        assert_eq!(fake.open_count(), 1);
    }

    #[test]
    fn leftover_partial_download_is_dropped_on_start() {
        let dir = tempfile::tempdir().unwrap();
        let src = SourceId::new();
        let a = track(&src, "a");
        let b = track(&src, "b");
        let (ka, kb) = (cache_key(&rref(&a)), cache_key(&rref(&b)));
        // `a` : téléchargement interrompu par l'arrêt de l'app ; `b` : sans fiche.
        std::fs::write(dir.path().join(format!("{ka}.dl")), src.0.to_string()).unwrap();
        std::fs::write(dir.path().join(format!("{ka}.mp3")), b"moitie").unwrap();
        std::fs::write(dir.path().join(format!("{kb}.mp3")), b"orphelin").unwrap();

        let cache = fast(dir.path(), u64::MAX);
        assert!(files(dir.path()).is_empty(), "{:?}", files(dir.path()));
        assert_eq!(
            cache.resolve(&a),
            Resolved::Failed("Titre a : lecture impossible (réseau)".into()),
            "sans client, rien à lire"
        );
    }

    #[test]
    fn reader_waits_for_bytes_then_reads_all() {
        let dir = tempfile::tempdir().unwrap();
        let src = SourceId::new();
        let data = bytes(1200 * KIB, 5);
        let (fake, opens) = Fake::new(&[("a", data.clone())], &["a"]);
        let cache = fast(dir.path(), u64::MAX);
        cache.set_client(src.clone(), fake);
        let a = track(&src, "a");
        cache.resolve(&a);
        let ctl = opens.recv_timeout(WAIT).unwrap().2.unwrap();
        ctl.send(Cmd::Bytes(512 * KIB)).unwrap();
        cache.wait_received(&rref(&a), (512 * KIB) as u64);
        let Resolved::Ready(path) = cache.resolve(&a) else {
            panic!("prêt attendu");
        };
        let mut reader = cache.open_reader(&path).expect("en cours");
        assert_eq!(reader.byte_len(), Some(data.len() as u64));
        let reading = std::thread::spawn(move || {
            let mut out = Vec::new();
            reader.read_to_end(&mut out).map(|_| out)
        });
        for _ in 0..10 {
            ctl.send(Cmd::Bytes(70 * KIB)).unwrap();
        }
        let out = reading.join().unwrap().unwrap();
        assert_eq!(out.len(), data.len());
        assert!(out == data);
    }

    #[test]
    fn seek_past_received_waits() {
        let dir = tempfile::tempdir().unwrap();
        let src = SourceId::new();
        let data = bytes(1000 * KIB, 6);
        let (fake, opens) = Fake::new(&[("a", data.clone())], &["a"]);
        let cache = fast(dir.path(), u64::MAX);
        cache.set_client(src.clone(), fake);
        let a = track(&src, "a");
        cache.resolve(&a);
        let ctl = opens.recv_timeout(WAIT).unwrap().2.unwrap();
        ctl.send(Cmd::Bytes(512 * KIB)).unwrap();
        cache.wait_received(&rref(&a), (512 * KIB) as u64);
        let path = media_path(dir.path(), &a);
        let mut reader = cache.open_reader(&path).expect("en cours");

        // Un saut dans ce qui est reçu ne bloque pas.
        assert_eq!(reader.seek(SeekFrom::Start(100)).unwrap(), 100);
        let mut b = [0u8; 4];
        reader.read_exact(&mut b).unwrap();
        assert_eq!(&b, &data[100..104]);

        let (tx, rx) = mpsc::channel();
        let target = 900 * KIB;
        std::thread::spawn(move || {
            let r = reader.seek(SeekFrom::Start(target as u64)).and_then(|p| {
                let mut b = [0u8; 16];
                reader.read_exact(&mut b).map(|_| (p, b))
            });
            let _ = tx.send(r.map_err(|e| e.to_string()));
        });
        assert!(
            rx.recv_timeout(Duration::from_millis(100)).is_err(),
            "le saut attend les octets"
        );
        ctl.send(Cmd::Bytes(data.len())).unwrap();
        let (p, got) = rx.recv_timeout(WAIT).unwrap().unwrap();
        assert_eq!(p, target as u64);
        assert_eq!(&got, &data[target..target + 16]);
    }

    #[test]
    fn seek_from_end_uses_the_total() {
        let dir = tempfile::tempdir().unwrap();
        let src = SourceId::new();
        let data = bytes(600 * KIB, 7);
        let (fake, opens) = Fake::new(&[("a", data.clone())], &["a"]);
        let cache = fast(dir.path(), u64::MAX);
        cache.set_client(src.clone(), fake);
        let a = track(&src, "a");
        cache.resolve(&a);
        let ctl = opens.recv_timeout(WAIT).unwrap().2.unwrap();
        ctl.send(Cmd::Bytes(512 * KIB)).unwrap();
        cache.wait_received(&rref(&a), (512 * KIB) as u64);
        let mut reader = cache.open_reader(&media_path(dir.path(), &a)).unwrap();
        let handle = std::thread::spawn(move || {
            let p = reader.seek(SeekFrom::End(-8)).unwrap();
            let mut b = Vec::new();
            reader.read_to_end(&mut b).unwrap();
            (p, b)
        });
        ctl.send(Cmd::Bytes(data.len())).unwrap();
        let (p, b) = handle.join().unwrap();
        assert_eq!(p, (data.len() - 8) as u64);
        assert_eq!(b, &data[data.len() - 8..]);
    }

    #[test]
    fn resumes_with_range_after_cut() {
        let dir = tempfile::tempdir().unwrap();
        let src = SourceId::new();
        let data = bytes(900 * KIB, 8);
        let (fake, opens) = Fake::new(&[("a", data.clone())], &["a"]);
        let cache = fast(dir.path(), u64::MAX);
        cache.set_client(src.clone(), fake.clone());
        let a = track(&src, "a");
        cache.resolve(&a);
        let (_, from, ctl) = opens.recv_timeout(WAIT).unwrap();
        assert_eq!(from, 0);
        let ctl = ctl.unwrap();
        ctl.send(Cmd::Bytes(300 * KIB)).unwrap();
        ctl.send(Cmd::Cut).unwrap();

        let (_, from, ctl) = opens.recv_timeout(WAIT).unwrap();
        assert_eq!(from, (300 * KIB) as u64, "reprise à l'octet reçu");
        let ctl = ctl.unwrap();
        ctl.send(Cmd::Bytes(100 * KIB)).unwrap();
        ctl.send(Cmd::Cut).unwrap();

        let (_, from, ctl) = opens.recv_timeout(WAIT).unwrap();
        assert_eq!(from, (400 * KIB) as u64);
        ctl.unwrap().send(Cmd::Bytes(data.len())).unwrap();
        cache.wait_idle();

        let path = media_path(dir.path(), &a);
        assert_eq!(cache.resolve(&a), Resolved::Ready(path.clone()));
        assert!(std::fs::read(&path).unwrap() == data);
        assert_eq!(fake.open_count(), 3);
    }

    #[test]
    fn fails_after_three_retries() {
        let dir = tempfile::tempdir().unwrap();
        let src = SourceId::new();
        let data = bytes(900 * KIB, 9);
        let (fake, opens) = Fake::new(&[("a", data.clone())], &["a"]);
        let cache = fast(dir.path(), u64::MAX);
        cache.set_client(src.clone(), fake.clone());
        let a = track(&src, "a");
        cache.resolve(&a);
        let ctl = opens.recv_timeout(WAIT).unwrap().2.unwrap();
        ctl.send(Cmd::Bytes(600 * KIB)).unwrap();
        cache.wait_received(&rref(&a), (600 * KIB) as u64);
        let path = media_path(dir.path(), &a);
        let mut reader = cache.open_reader(&path).expect("en cours");
        let reading = std::thread::spawn(move || {
            let mut out = Vec::new();
            let r = reader.read_to_end(&mut out);
            (r.map_err(|e| e.to_string()), out.len())
        });

        *fake.fail_opens.lock().unwrap() = 3;
        ctl.send(Cmd::Cut).unwrap();
        cache.wait_idle();

        let (res, read) = reading.join().unwrap();
        let err = res.expect_err("le lecteur finit en erreur");
        assert!(!err.contains("http"), "pas d'URL dans l'erreur");
        assert_eq!(read, 600 * KIB);
        assert_eq!(fake.open_count(), 4, "un essai puis trois reprises");
        assert_eq!(
            cache.resolve(&a),
            Resolved::Failed("Titre a : lecture impossible (réseau)".into())
        );
    }

    #[test]
    fn not_found_fails_at_once_as_unavailable() {
        let dir = tempfile::tempdir().unwrap();
        let src = SourceId::new();
        let (fake, _opens) = Fake::new(&[], &[]);
        let cache = fast(dir.path(), u64::MAX);
        cache.set_client(src.clone(), fake.clone());
        let a = track(&src, "a");
        assert_eq!(cache.resolve(&a), Resolved::Pending);
        cache.wait_idle();
        assert_eq!(fake.open_count(), 1, "aucune reprise");
        assert_eq!(
            cache.resolve(&a),
            Resolved::Failed("Titre a : écoute indisponible".into())
        );
        assert!(
            files(dir.path()).iter().all(|f| !f.ends_with(".dl")),
            "aucun .dl ne reste : {:?}",
            files(dir.path())
        );
    }

    const EXPIRED: &str = "Session Bandcamp expirée : reconnecte-toi";

    #[test]
    fn plain_error_fails_at_once_with_its_message() {
        let dir = tempfile::tempdir().unwrap();
        let src = SourceId::new();
        let (fake, _opens) = Fake::new(&[("a", bytes(KIB, 1))], &[]);
        *fake.fail_with.lock().unwrap() = Some(SourceError::Plain(EXPIRED.into()));
        let cache = fast(dir.path(), u64::MAX);
        cache.set_client(src.clone(), fake.clone());
        let a = track(&src, "a");
        assert_eq!(cache.resolve(&a), Resolved::Pending);
        cache.wait_idle();
        assert_eq!(fake.open_count(), 1, "aucune reprise");
        let text = format!("Titre a : {EXPIRED}");
        assert!(!text.ends_with("lecture impossible (réseau)"));
        assert_eq!(cache.resolve(&a), Resolved::Failed(text));
        assert!(
            files(dir.path()).iter().all(|f| !f.ends_with(".dl")),
            "aucun .dl ne reste : {:?}",
            files(dir.path())
        );
    }

    #[test]
    fn plain_error_prefetch_is_tried_again_when_current() {
        let dir = tempfile::tempdir().unwrap();
        let src = SourceId::new();
        let (fake, _opens) = Fake::new(&[("b", bytes(KIB, 1))], &[]);
        *fake.fail_with.lock().unwrap() = Some(SourceError::Plain(EXPIRED.into()));
        let cache = fast(dir.path(), u64::MAX);
        cache.set_client(src.clone(), fake.clone());
        let b = track(&src, "b");
        cache.prefetch(Some(&b));
        cache.wait_idle();
        assert_eq!(fake.open_count(), 1);

        assert_eq!(cache.resolve(&b), Resolved::Pending);
        cache.wait_idle();
        assert_eq!(fake.open_count(), 2, "nouvelle tentative");
        assert_eq!(
            cache.resolve(&b),
            Resolved::Failed(format!("Titre b : {EXPIRED}"))
        );
    }

    /// Un lecteur qui attend un titre refusé en cours de route reçoit le texte du refus.
    #[test]
    fn waiting_reader_gets_the_refusal_text() {
        for (error, want) in [
            (SourceError::NotFound, "écoute indisponible"),
            (SourceError::Plain(EXPIRED.into()), EXPIRED),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let src = SourceId::new();
            let data = bytes(900 * KIB, 9);
            let (fake, opens) = Fake::new(&[("a", data)], &["a"]);
            let cache = fast(dir.path(), u64::MAX);
            cache.set_client(src.clone(), fake.clone());
            let a = track(&src, "a");
            cache.resolve(&a);
            let ctl = opens.recv_timeout(WAIT).unwrap().2.unwrap();
            ctl.send(Cmd::Bytes(600 * KIB)).unwrap();
            cache.wait_received(&rref(&a), (600 * KIB) as u64);
            let path = media_path(dir.path(), &a);
            let mut reader = cache.open_reader(&path).expect("en cours");
            let reading = std::thread::spawn(move || {
                let mut out = Vec::new();
                reader.read_to_end(&mut out).map_err(|e| e.to_string())
            });
            *fake.fail_with.lock().unwrap() = Some(error);
            ctl.send(Cmd::Cut).unwrap();
            cache.wait_idle();
            assert_eq!(reading.join().unwrap().unwrap_err(), want);
        }
    }

    #[test]
    fn other_errors_still_retry() {
        let dir = tempfile::tempdir().unwrap();
        let src = SourceId::new();
        let (fake, _opens) = Fake::new(&[("a", bytes(KIB, 1))], &[]);
        let cache = fast(dir.path(), u64::MAX);
        cache.set_client(src.clone(), fake.clone());
        let a = track(&src, "a");
        *fake.fail_opens.lock().unwrap() = 4;
        cache.resolve(&a);
        cache.wait_idle();
        assert_eq!(fake.open_count(), 4, "un essai puis trois reprises");
        assert_eq!(
            cache.resolve(&a),
            Resolved::Failed("Titre a : lecture impossible (réseau)".into())
        );
    }

    #[test]
    fn unavailable_prefetch_is_tried_again_when_current() {
        let dir = tempfile::tempdir().unwrap();
        let src = SourceId::new();
        let (fake, _opens) = Fake::new(&[], &[]);
        let cache = fast(dir.path(), u64::MAX);
        cache.set_client(src.clone(), fake.clone());
        let b = track(&src, "b");
        cache.prefetch(Some(&b));
        cache.wait_idle();
        assert_eq!(fake.open_count(), 1);

        assert_eq!(cache.resolve(&b), Resolved::Pending);
        cache.wait_idle();
        assert_eq!(fake.open_count(), 2, "nouvelle tentative");
        assert_eq!(
            cache.resolve(&b),
            Resolved::Failed("Titre b : écoute indisponible".into())
        );
    }

    #[test]
    fn failed_prefetch_is_tried_again_once_current() {
        let dir = tempfile::tempdir().unwrap();
        let src = SourceId::new();
        let data = bytes(40 * KIB, 12);
        let (fake, _opens) = Fake::new(&[("b", data.clone())], &[]);
        let cache = fast(dir.path(), u64::MAX);
        cache.set_client(src.clone(), fake.clone());
        let b = track(&src, "b");
        // Le préchargement échoue : un essai puis trois reprises.
        *fake.fail_opens.lock().unwrap() = 4;
        cache.prefetch(Some(&b));
        cache.wait_idle();
        assert_eq!(fake.open_count(), 4);

        // Devenu le titre en cours, il est retéléchargé au lieu d'être sauté.
        assert_eq!(cache.resolve(&b), Resolved::Pending);
        cache.wait_idle();
        let path = media_path(dir.path(), &b);
        assert_eq!(cache.resolve(&b), Resolved::Ready(path.clone()));
        assert_eq!(std::fs::read(&path).unwrap(), data);
    }

    #[test]
    fn downloads_again_after_the_folder_was_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let cache_dir = dir.path().join("stream");
        let src = SourceId::new();
        let data = bytes(10 * KIB, 4);
        let (fake, _opens) = Fake::new(&[("a", data.clone())], &[]);
        let cache = fast(&cache_dir, u64::MAX);
        cache.set_client(src.clone(), fake);
        // Android vide son dossier cache pendant que l'app tourne.
        std::fs::remove_dir_all(&cache_dir).unwrap();
        let a = track(&src, "a");
        assert_eq!(cache.resolve(&a), Resolved::Pending);
        cache.wait_idle();
        let path = media_path(&cache_dir, &a);
        assert_eq!(cache.resolve(&a), Resolved::Ready(path.clone()));
        assert_eq!(std::fs::read(&path).unwrap(), data);
    }

    #[test]
    fn network_bytes_counts_every_download() {
        let dir = tempfile::tempdir().unwrap();
        let src = SourceId::new();
        let (fake, _opens) = Fake::new(&[("a", bytes(10 * KIB, 1)), ("b", bytes(3 * KIB, 2))], &[]);
        let cache = fast(dir.path(), u64::MAX);
        cache.set_client(src.clone(), fake);
        assert_eq!(cache.network_bytes(), 0);
        cache.resolve(&track(&src, "a"));
        cache.wait_idle();
        cache.resolve(&track(&src, "b"));
        cache.wait_idle();
        assert_eq!(cache.network_bytes(), 13 * KIB as u64);
    }

    #[test]
    fn received_share_while_growing() {
        let dir = tempfile::tempdir().unwrap();
        let src = SourceId::new();
        let data = bytes(1024 * KIB, 13);
        let (fake, opens) = Fake::new(&[("a", data.clone())], &["a"]);
        let cache = fast(dir.path(), u64::MAX);
        cache.set_client(src.clone(), fake);
        let a = track(&src, "a");
        let path = media_path(dir.path(), &a);
        assert_eq!(cache.received_share(&path), None);
        cache.resolve(&a);
        let ctl = opens.recv_timeout(WAIT).unwrap().2.unwrap();
        ctl.send(Cmd::Bytes(256 * KIB)).unwrap();
        cache.wait_received(&rref(&a), (256 * KIB) as u64);
        assert_eq!(cache.received_share(&path), Some(0.25));
        ctl.send(Cmd::Bytes(data.len())).unwrap();
        cache.wait_idle();
        assert_eq!(cache.received_share(&path), None, "fichier complet");
    }

    /// Sonde qui, comme un décodeur gêné par une grosse pochette, lit 600 Kio.
    fn probe_600_kib(mut r: GrowingReader) {
        let mut buf = vec![0u8; 600 * KIB];
        let _ = r.read_exact(&mut buf);
    }

    #[test]
    fn ready_once_the_probe_has_its_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let src = SourceId::new();
        let data = bytes(900 * KIB, 14);
        let (fake, opens) = Fake::new(&[("a", data.clone())], &["a"]);
        let cache = StreamCache::with_probe(
            dir.path().to_path_buf(),
            [Duration::from_millis(1); 3],
            probe_600_kib,
        );
        cache.set_client(src.clone(), fake);
        let a = track(&src, "a");
        cache.resolve(&a);
        let ctl = opens.recv_timeout(WAIT).unwrap().2.unwrap();
        ctl.send(Cmd::Bytes(512 * KIB)).unwrap();
        cache.wait_received(&rref(&a), (512 * KIB) as u64);
        // 512 Kio reçus, mais la sonde en veut plus : pas encore prêt.
        assert_eq!(cache.resolve(&a), Resolved::Pending);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(cache.resolve(&a), Resolved::Pending);

        ctl.send(Cmd::Bytes(100 * KIB)).unwrap();
        let path = media_path(dir.path(), &a);
        let t = std::time::Instant::now();
        while cache.resolve(&a) != Resolved::Ready(path.clone()) {
            assert!(t.elapsed() < WAIT, "jamais prêt");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            cache.is_growing(&path),
            "prêt avant la fin du téléchargement"
        );
        ctl.send(Cmd::Bytes(data.len())).unwrap();
        cache.wait_idle();
    }

    #[test]
    fn prefetch_waits_for_the_current_track() {
        let dir = tempfile::tempdir().unwrap();
        let src = SourceId::new();
        let data = bytes(700 * KIB, 10);
        let (fake, opens) = Fake::new(&[("a", data.clone()), ("b", bytes(50 * KIB, 11))], &["a"]);
        let cache = fast(dir.path(), u64::MAX);
        cache.set_client(src.clone(), fake.clone());
        let a = track(&src, "a");
        let b = track(&src, "b");
        cache.resolve(&a);
        let (item, _, ctl) = opens.recv_timeout(WAIT).unwrap();
        assert_eq!(item, "a");
        let ctl = ctl.unwrap();

        cache.prefetch(Some(&b));
        assert!(!cache.is_downloading(&rref(&b)), "le suivant attend");
        ctl.send(Cmd::Bytes(600 * KIB)).unwrap();
        cache.wait_received(&rref(&a), (600 * KIB) as u64);
        assert!(!cache.is_downloading(&rref(&b)), "le suivant attend encore");
        assert_eq!(fake.open_count(), 1);

        ctl.send(Cmd::Bytes(data.len())).unwrap();
        let (item, from, _) = opens.recv_timeout(WAIT).unwrap();
        assert_eq!((item.as_str(), from), ("b", 0));
        cache.wait_idle();
        assert_eq!(
            cache.resolve(&b),
            Resolved::Ready(media_path(dir.path(), &b))
        );
    }

    #[test]
    fn at_most_two_downloads() {
        let dir = tempfile::tempdir().unwrap();
        let src = SourceId::new();
        let (fake, opens) = Fake::new(
            &[
                ("a", bytes(600 * KIB, 12)),
                ("b", bytes(600 * KIB, 13)),
                ("c", bytes(600 * KIB, 14)),
            ],
            &["a", "b", "c"],
        );
        let cache = fast(dir.path(), u64::MAX);
        cache.set_client(src.clone(), fake);
        let (a, b, c) = (track(&src, "a"), track(&src, "b"), track(&src, "c"));
        cache.resolve(&a);
        let _ca = opens.recv_timeout(WAIT).unwrap();
        cache.resolve(&b);
        let _cb = opens.recv_timeout(WAIT).unwrap();
        cache.resolve(&c);
        let _cc = opens.recv_timeout(WAIT).unwrap();
        assert!(!cache.is_downloading(&rref(&a)));
        assert!(!cache.is_downloading(&rref(&b)));
        assert!(cache.is_downloading(&rref(&c)));
    }

    #[test]
    fn cap_evicts_oldest_but_not_current_or_next() {
        let dir = tempfile::tempdir().unwrap();
        let src = SourceId::new();
        let size = 100 * KIB;
        let (fake, _opens) = Fake::new(
            &[
                ("x", bytes(size, 15)),
                ("y", bytes(size, 16)),
                ("a", bytes(size, 17)),
                ("b", bytes(size, 18)),
            ],
            &[],
        );
        let cache = fast(dir.path(), (250 * KIB) as u64 + 1024);
        cache.set_client(src.clone(), fake);
        let (x, y, a, b) = (
            track(&src, "x"),
            track(&src, "y"),
            track(&src, "a"),
            track(&src, "b"),
        );
        for t in [&x, &y] {
            cache.resolve(t);
            cache.wait_idle();
        }
        set_mtime(&media_path(dir.path(), &x), 300);
        set_mtime(&media_path(dir.path(), &y), 200);
        cache.resolve(&a);
        cache.wait_idle();
        // 300 Kio > plafond : le plus ancien (x) part, et cela suffit.
        assert!(!media_path(dir.path(), &x).exists());
        assert!(media_path(dir.path(), &y).exists());

        // `a` est en cours et le plus ancien ; `b` est le suivant.
        assert_eq!(
            cache.resolve(&a),
            Resolved::Ready(media_path(dir.path(), &a))
        );
        set_mtime(&media_path(dir.path(), &a), 1000);
        set_mtime(&media_path(dir.path(), &y), 200);
        cache.prefetch(Some(&b));
        cache.wait_idle();

        assert!(!media_path(dir.path(), &y).exists(), "le plus ancien part");
        assert!(
            media_path(dir.path(), &a).exists(),
            "le titre en cours reste"
        );
        assert!(media_path(dir.path(), &b).exists(), "le suivant reste");
    }

    #[test]
    fn removed_client_downloads_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let src = SourceId::new();
        let (fake, _opens) = Fake::new(&[("a", bytes(10 * KIB, 4))], &[]);
        let cache = fast(dir.path(), u64::MAX);
        cache.set_client(src.clone(), fake.clone());
        cache.remove_client(&src);
        let a = track(&src, "a");
        assert!(matches!(cache.resolve(&a), Resolved::Failed(_)));
        assert_eq!(fake.open_count(), 0);
    }

    #[test]
    fn forget_source_removes_its_files() {
        let dir = tempfile::tempdir().unwrap();
        let (s1, s2) = (SourceId::new(), SourceId::new());
        let (fake, opens) = Fake::new(
            &[
                ("a", bytes(20 * KIB, 19)),
                ("b", bytes(20 * KIB, 20)),
                ("c", bytes(800 * KIB, 21)),
            ],
            &["c"],
        );
        let cache = fast(dir.path(), u64::MAX);
        cache.set_client(s1.clone(), fake.clone());
        cache.set_client(s2.clone(), fake.clone());
        let (a, b, c) = (track(&s1, "a"), track(&s2, "b"), track(&s1, "c"));
        cache.resolve(&a);
        cache.wait_idle();
        cache.resolve(&b);
        cache.wait_idle();
        let kept = files(dir.path());

        cache.resolve(&c);
        let ctl = (0..3)
            .find_map(|_| opens.recv_timeout(WAIT).unwrap().2)
            .unwrap();
        ctl.send(Cmd::Bytes(100 * KIB)).unwrap();
        cache.wait_received(&rref(&c), (100 * KIB) as u64);
        let mut reader = cache.open_reader(&media_path(dir.path(), &c)).unwrap();
        let reading = std::thread::spawn(move || {
            let mut out = Vec::new();
            reader.read_to_end(&mut out).map_err(|e| e.to_string())
        });

        cache.forget_source(&s1);
        assert!(reading.join().unwrap().is_err(), "le lecteur est réveillé");
        assert!(!cache.is_downloading(&rref(&c)));
        let left = files(dir.path());
        assert!(!media_path(dir.path(), &a).exists());
        assert!(!media_path(dir.path(), &c).exists());
        assert!(media_path(dir.path(), &b).exists());
        let b_key = cache_key(&rref(&b));
        assert!(left.iter().all(|f| f.starts_with(&b_key)), "{left:?}");
        assert!(kept.iter().any(|f| f.starts_with(&b_key)));
        // Le fil arrêté n'écrit plus rien.
        drop(ctl);
        cache.wait_idle();
        assert_eq!(files(dir.path()), left);
    }

    /// Lecteur sur `a`, servi à la main, avec 512 Kio déjà reçus.
    fn manual_reader(dir: &Path, len: usize) -> (Arc<StreamCache>, GrowingReader, Sender<Cmd>) {
        let src = SourceId::new();
        let (fake, opens) = Fake::new(&[("a", bytes(len, 21))], &["a"]);
        let cache = fast(dir, u64::MAX);
        cache.set_client(src.clone(), fake);
        let a = track(&src, "a");
        cache.resolve(&a);
        let ctl = opens.recv_timeout(WAIT).unwrap().2.unwrap();
        ctl.send(Cmd::Bytes(512 * KIB)).unwrap();
        cache.wait_received(&rref(&a), (512 * KIB) as u64);
        let reader = cache.open_reader(&media_path(dir, &a)).unwrap();
        (cache, reader, ctl)
    }

    #[test]
    fn idle_limit_times_out_without_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let (_cache, reader, _ctl) = manual_reader(dir.path(), 900 * KIB);
        let mut reader = reader.with_idle_limit(Duration::from_millis(200));
        let mut head = vec![0u8; 512 * KIB];
        reader.read_exact(&mut head).unwrap();
        let t = std::time::Instant::now();
        let err = reader.read(&mut [0u8; 16]).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::TimedOut);
        assert!(t.elapsed() < Duration::from_secs(2));
        assert_eq!(err.to_string(), "aucun octet reçu");
    }

    #[test]
    fn idle_limit_resets_on_progress() {
        let dir = tempfile::tempdir().unwrap();
        let (_cache, reader, ctl) = manual_reader(dir.path(), 700 * KIB);
        // Un envoi toutes les 150 ms, une limite quatre fois plus longue : seul l'arrêt
        // des progrès peut la dépasser.
        let mut reader = reader.with_idle_limit(Duration::from_millis(600));
        let mut head = vec![0u8; 512 * KIB];
        reader.read_exact(&mut head).unwrap();
        let sender = std::thread::spawn(move || {
            for _ in 0..7 {
                std::thread::sleep(Duration::from_millis(150));
                ctl.send(Cmd::Bytes(27 * KIB)).unwrap();
            }
            ctl.send(Cmd::Bytes(KIB * KIB)).unwrap();
        });
        let mut rest = Vec::new();
        reader.read_to_end(&mut rest).unwrap();
        assert_eq!(rest.len(), 188 * KIB);
        sender.join().unwrap();
    }

    #[test]
    fn no_idle_limit_by_default() {
        let dir = tempfile::tempdir().unwrap();
        let (_cache, mut reader, ctl) = manual_reader(dir.path(), 900 * KIB);
        let mut head = vec![0u8; 512 * KIB];
        reader.read_exact(&mut head).unwrap();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            ctl.send(Cmd::Bytes(10 * KIB)).unwrap();
        });
        let mut b = [0u8; 8];
        assert_eq!(reader.read(&mut b).unwrap(), 8);
    }

    #[test]
    fn shared_files_are_not_evicted() {
        let dir = tempfile::tempdir().unwrap();
        let src = SourceId::new();
        let size = 100 * KIB;
        let (fake, _opens) = Fake::new(
            &[
                ("x", bytes(size, 1)),
                ("y", bytes(size, 2)),
                ("z", bytes(size, 3)),
            ],
            &[],
        );
        let cache = fast(dir.path(), (150 * KIB) as u64);
        cache.set_client(src.clone(), fake);
        let (x, y, z) = (track(&src, "x"), track(&src, "y"), track(&src, "z"));
        cache.resolve(&x);
        cache.wait_idle();
        cache.set_shared(vec![media_path(dir.path(), &x)]);
        cache.resolve(&y);
        cache.wait_idle();
        assert!(media_path(dir.path(), &x).exists(), "fichier partagé gardé");

        cache.set_shared(vec![]);
        cache.resolve(&z);
        cache.wait_idle();
        assert!(
            !media_path(dir.path(), &x).exists(),
            "plus partagé : effacé"
        );
    }
}
