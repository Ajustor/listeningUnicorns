use crate::ports::audio_port::AudioPort;
use crate::ports::cast_port::{CastClientPort, DEVICE_REFUSAL};
use domain::entities::cast::{CastControl, CastMedia, CastState, CastStatus, ControlAction};
use domain::entities::track::Track;
use domain::errors::DomainError;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

/// Nombre d'échecs consécutifs de `/status` avant de déclarer l'appareil perdu.
const MAX_FAILED_POLLS: u32 = 3;
const POLL_PERIOD: Duration = Duration::from_secs(1);
const POLL_STEP: Duration = Duration::from_millis(100);
/// Au-delà, un morceau toujours en chargement est tenu pour refusé.
const LOADING_LIMIT: Duration = Duration::from_secs(30);
/// Refus consécutifs qui arrêtent la diffusion.
const MAX_REFUSALS: u32 = 3;
/// Écart de volume rapporté en dessous duquel rien n'est signalé.
const VOLUME_STEP: f32 = 0.01;

/// Motif de l'échec de `play` pour un format que l'appareil ne lit pas.
pub const UNSUPPORTED: &str = "format non pris en charge";

/// Motif de l'échec de `play` pour un morceau que l'appareil a refusé à son
/// chargement (mode refus) : il est compté comme refusé, à sauter.
pub const REFUSED: &str = "morceau refusé par l'appareil";

/// Type MIME d'un fichier d'après son extension (insensible à la casse) ;
/// `None` : format qu'un Chromecast ne lit pas.
pub fn content_type_of(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "mp3" => "audio/mpeg",
        "m4a" | "aac" => "audio/mp4",
        "flac" => "audio/flac",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        _ => return None,
    })
}

/// Rend un fichier local accessible à l'appareil distant : URL du média et de la pochette.
pub trait MediaPublisher: Send + Sync {
    fn publish(&self, path: &Path) -> Option<(String, Option<String>)>;
    fn clear(&self);
    /// Type MIME envoyé pour `path` ; `None` : format que l'appareil ne lit
    /// pas. Par défaut tout est accepté.
    fn content_type(&self, path: &Path) -> Option<String> {
        Some(content_type_of(path).unwrap_or("audio/mpeg").into())
    }
    /// Part de `path` déjà reçue (0 à 1) quand il est publié pendant son
    /// téléchargement ; `None` : tout est là (ou inconnu).
    fn received_share(&self, _path: &Path) -> Option<f64> {
        None
    }
}

/// Informations à afficher sur le morceau.
pub trait TrackInfo: Send + Sync {
    fn info(&self, path: &Path) -> Option<Track>;
}

/// Ce que le récepteur a fait de lui-même. `Lost`, `TakenOver`, `Stopped`
/// et `Failed` sont définitifs : émis une fois, la sortie n'est plus
/// utilisable ensuite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteEvent {
    /// Trois interrogations de `/status` ont échoué.
    Lost,
    /// Le récepteur joue un autre média que le nôtre.
    TakenOver,
    /// Le récepteur a arrêté notre morceau.
    Stopped,
    /// Le récepteur n'a pas pu charger ou lire notre morceau.
    Failed,
    /// Mis en pause sur le récepteur.
    Paused,
    /// Relancé sur le récepteur.
    Resumed,
    /// Le récepteur a refusé notre morceau (mode refus) : il est tenu pour
    /// fini, la suite peut être jouée.
    Refused,
    /// Le volume rapporté a changé : voir [`RemoteAudio::reported_volume`].
    Volume,
}

type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

struct State {
    state: CastState,
    position_ms: u64,
    at: Instant,
    last_url: Option<String>,
    failed_polls: u32,
    /// Durée du média envoyé (0 = inconnue) : plafonne la position extrapolée.
    duration_ms: u64,
    /// Incrémenté à chaque commande ou changement de morceau : un statut
    /// demandé avant est périmé et ignoré.
    generation: u64,
    /// Un envoi de média est en cours : aucun statut n'est appliqué.
    casting: bool,
    /// Perdu ou repris : plus aucune commande, plus d'interrogation.
    dead: bool,
    /// Incrémenté avant et après chaque pause ou reprise : un statut demandé
    /// pendant l'une d'elles ne dit rien de l'état voulu.
    commands: u64,
    /// Suivant annoncé, publié, prêt à partir avec la prochaine LOAD.
    next: Option<Next>,
    /// Suivant que le récepteur a enchaîné de lui-même : le `play` de ce
    /// chemin l'adopte sans rien envoyer.
    adopted: Option<Adopted>,
    /// Suivants remplacés depuis la dernière LOAD : le récepteur a pu en
    /// recevoir un et l'enchaîner avant d'apprendre le remplacement.
    superseded: Vec<Next>,
    /// Refus consécutifs ; remis à zéro dès qu'un morceau joue.
    refusals: u32,
    /// Le morceau courant a déjà été compté comme refusé.
    refused: bool,
    /// Depuis quand notre morceau est envoyé sans avoir encore quitté le chargement.
    loading_since: Option<Instant>,
    /// Dernier volume rapporté par le récepteur.
    volume: Option<f32>,
    /// Incrémenté à chaque LOAD (et arrêt) : un suivant demandé avant est
    /// déjà parti avec elle, ou n'a plus lieu d'être.
    loads: u64,
    /// Suivant à transmettre au récepteur (le plus récent seulement).
    pending_next: Option<PendingNext>,
    /// Suivant annoncé juste avant un `play` : gardé pour lui. Une LOAD
    /// l'emporte ; un `play` adopté le transmet.
    held_next: Option<PendingNext>,
    /// Chemin du morceau en cours (dernier `play` accepté) ; `None` après un arrêt.
    current: Option<PathBuf>,
}

/// Un suivant en attente d'envoi : `media` (`None` : plus de suivant),
/// demandé quand `loads` valait cette valeur.
struct PendingNext {
    media: Option<CastMedia>,
    loads: u64,
}

#[derive(Clone)]
struct Next {
    path: PathBuf,
    media: CastMedia,
}

struct Adopted {
    path: PathBuf,
    url: String,
    duration_ms: u64,
    position_ms: u64,
    at: Instant,
}

/// Sortie audio qui pilote un autre appareil listeningUnicorns.
pub struct RemoteAudio {
    client: Arc<dyn CastClientPort>,
    publisher: Arc<dyn MediaPublisher>,
    info: Arc<dyn TrackInfo>,
    events: Box<dyn Fn(RemoteEvent) + Send + Sync>,
    clock: Clock,
    state: Mutex<State>,
    stop_flag: AtomicBool,
    /// Un morceau refusé est sauté au lieu d'arrêter la diffusion.
    refusals: AtomicBool,
    this: Weak<RemoteAudio>,
    /// Le suivant part dans l'appel même (tests) plutôt que sur un fil.
    sync_next: bool,
    /// Un fil envoie les suivants en attente.
    next_worker: AtomicBool,
    /// Tenu pendant l'envoi d'une LOAD ou d'un suivant : ils ne se
    /// croisent pas sur le récepteur.
    io: Mutex<()>,
}

impl RemoteAudio {
    /// Crée la sortie et démarre le fil qui interroge `/status` chaque seconde.
    pub fn new(
        client: Arc<dyn CastClientPort>,
        publisher: Arc<dyn MediaPublisher>,
        info: Arc<dyn TrackInfo>,
        events: Box<dyn Fn(RemoteEvent) + Send + Sync>,
    ) -> Arc<RemoteAudio> {
        let this = Self::build(
            client,
            publisher,
            info,
            events,
            Arc::new(Instant::now),
            false,
        );
        let weak: Weak<RemoteAudio> = Arc::downgrade(&this);
        std::thread::spawn(move || poll_loop(weak));
        this
    }

    /// Variante sans fil d'interrogation, avec horloge injectable : pour les
    /// tests. Le suivant y est transmis dans l'appel même.
    #[doc(hidden)]
    pub fn without_thread(
        client: Arc<dyn CastClientPort>,
        publisher: Arc<dyn MediaPublisher>,
        info: Arc<dyn TrackInfo>,
        events: Box<dyn Fn(RemoteEvent) + Send + Sync>,
        clock: Clock,
    ) -> Arc<RemoteAudio> {
        Self::build(client, publisher, info, events, clock, true)
    }

    fn build(
        client: Arc<dyn CastClientPort>,
        publisher: Arc<dyn MediaPublisher>,
        info: Arc<dyn TrackInfo>,
        events: Box<dyn Fn(RemoteEvent) + Send + Sync>,
        clock: Clock,
        sync_next: bool,
    ) -> Arc<RemoteAudio> {
        let now = clock();
        Arc::new_cyclic(|this| RemoteAudio {
            client,
            publisher,
            info,
            events,
            clock,
            state: Mutex::new(State {
                state: CastState::Stopped,
                position_ms: 0,
                at: now,
                last_url: None,
                failed_polls: 0,
                duration_ms: 0,
                generation: 0,
                casting: false,
                dead: false,
                commands: 0,
                next: None,
                adopted: None,
                superseded: Vec::new(),
                refusals: 0,
                refused: false,
                loading_since: None,
                volume: None,
                loads: 0,
                pending_next: None,
                held_next: None,
                current: None,
            }),
            stop_flag: AtomicBool::new(false),
            refusals: AtomicBool::new(false),
            this: this.clone(),
            sync_next,
            next_worker: AtomicBool::new(false),
            io: Mutex::new(()),
        })
    }

    /// Transmet le suivant en attente, s'il est toujours d'actualité : ni
    /// remplacé (seul le dernier reste en attente), ni dépassé par une LOAD
    /// (elle l'a emporté). Jamais sous le verrou de l'état.
    fn flush_next(&self) {
        loop {
            let _io = self.io.lock().unwrap_or_else(|e| e.into_inner());
            let media = {
                let mut s = self.lock();
                let Some(p) = s.pending_next.take() else {
                    return;
                };
                if p.loads != s.loads || s.dead {
                    continue;
                }
                p.media
            };
            // En cas d'échec, le récepteur finit simplement le morceau.
            let _ = self.client.set_next(media.as_ref());
        }
    }

    /// Lance le fil qui transmet les suivants, s'il ne tourne pas déjà.
    fn spawn_next_worker(&self) {
        if self.next_worker.swap(true, Ordering::AcqRel) {
            return;
        }
        let Some(this) = self.this.upgrade() else {
            self.next_worker.store(false, Ordering::Release);
            return;
        };
        std::thread::spawn(move || {
            loop {
                this.flush_next();
                this.next_worker.store(false, Ordering::Release);
                // Demandé entre la fin de l'envoi et ici : on continue.
                if this.lock().pending_next.is_none()
                    || this.next_worker.swap(true, Ordering::AcqRel)
                {
                    return;
                }
            }
        });
    }

    /// Transmet le suivant en attente : dans l'appel même en test, sinon
    /// sur le fil des suivants.
    fn kick_next(&self) {
        if self.sync_next {
            self.flush_next();
        } else {
            self.spawn_next_worker();
        }
    }

    /// Annonce le suivant ; `now` : transmis au récepteur, sinon gardé pour
    /// le `play` qui suit.
    fn announce(&self, next: Option<&Path>, now: bool) {
        let known = next.and_then(|p| {
            let s = self.lock();
            s.next
                .iter()
                .chain(&s.superseded)
                .find(|n| n.path == p)
                .cloned()
        });
        let slot = known.or_else(|| {
            let path = next?;
            // Format non diffusable : pas de suivant annoncé.
            let content_type = self.publisher.content_type(path)?;
            let (url, cover_url) = self.publisher.publish(path)?;
            Some(Next {
                path: path.to_path_buf(),
                media: self.media(path, url, cover_url, content_type, 0),
            })
        });
        let forward = {
            let mut s = self.lock();
            let old = std::mem::replace(&mut s.next, slot.clone());
            if let Some(old) = old {
                if slot.as_ref().map(|n| &n.media.url) != Some(&old.media.url)
                    && !s.superseded.iter().any(|n| n.media.url == old.media.url)
                {
                    s.superseded.push(old);
                }
            }
            // Plus récent que ce qui était gardé.
            s.held_next = None;
            // Seulement si un morceau à nous est là-bas : sinon la prochaine
            // LOAD emporte le suivant. Fini sans enchaînement : un `play` arrive.
            let forward = !s.dead
                && !s.casting
                && s.last_url.is_some()
                && (s.state != CastState::Ended || s.adopted.is_some());
            if forward {
                let p = PendingNext {
                    media: slot.map(|n| n.media),
                    loads: s.loads,
                };
                if now {
                    s.pending_next = Some(p);
                } else {
                    // Le `play` qui suit charge un autre morceau (la LOAD
                    // emporte le suivant) ou adopte l'enchaîné (transmis
                    // alors) : rien à faire attendre maintenant.
                    s.held_next = Some(p);
                }
            }
            forward && now
        };
        // Plusieurs allers-retours sur un Chromecast : hors de l'appel (le
        // lecteur est verrouillé), sauf en test.
        if forward {
            self.kick_next();
        }
    }

    /// Mode refus (Chromecast) : un morceau en erreur est sauté
    /// (`RemoteEvent::Refused`) ; le troisième de suite arrête la diffusion.
    /// À appeler juste après la création. Désactivé par défaut.
    pub fn set_refusals(&self, on: bool) {
        self.refusals.store(on, Ordering::SeqCst);
    }

    /// Dernier volume rapporté par le récepteur, s'il en a rapporté un.
    pub fn reported_volume(&self) -> Option<f32> {
        self.lock().volume
    }

    /// Le média à envoyer pour `path`, sans suivant.
    fn media(
        &self,
        path: &Path,
        url: String,
        cover_url: Option<String>,
        content_type: String,
        start_ms: u64,
    ) -> CastMedia {
        let track = self.info.info(path);
        CastMedia {
            url,
            next_url: None,
            title: track.as_ref().map(|t| t.title.clone()).unwrap_or_default(),
            artist: track.as_ref().map(|t| t.artist.clone()).unwrap_or_default(),
            album: track.as_ref().map(|t| t.album.clone()).unwrap_or_default(),
            duration_ms: track
                .as_ref()
                .and_then(|t| t.duration)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
            position_ms: start_ms,
            playing: true,
            cover_url,
            content_type: Some(content_type),
            next_content_type: None,
        }
    }

    /// Le média déjà publié pour `path` comme suivant, remplacé depuis (le
    /// lecteur annonce N+2 avant de jouer N+1). Jamais celui du suivant
    /// actuel : il partira dans la même LOAD et doit garder son URL à lui.
    fn announced(&self, path: &Path) -> Option<CastMedia> {
        let s = self.lock();
        let next_url = s.next.as_ref().map(|n| n.media.url.as_str());
        s.superseded
            .iter()
            .find(|n| n.path == path && Some(n.media.url.as_str()) != next_url)
            .map(|n| n.media.clone())
    }

    /// Le `play` de `path` reprend le morceau que le récepteur a déjà
    /// enchaîné ? Alors il est adopté, sans envoi. Un autre chemin oublie
    /// le morceau enchaîné.
    fn adopt(&self, path: &Path) -> bool {
        let mut s = self.lock();
        let Some(a) = s.adopted.take() else {
            return false;
        };
        if a.path != path {
            return false;
        }
        s.generation += 1;
        s.last_url = Some(a.url);
        s.state = CastState::Playing;
        s.position_ms = a.position_ms;
        s.at = a.at;
        s.duration_ms = a.duration_ms;
        s.refused = false;
        s.loading_since = Some((self.clock)());
        true
    }

    /// Arrête le fil d'interrogation. Idempotent.
    pub fn shutdown(&self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        self.lock().current = None;
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn ensure_alive(&self) -> Result<(), DomainError> {
        if self.lock().dead {
            Err(DomainError::Audio("appareil distant indisponible".into()))
        } else {
            Ok(())
        }
    }

    /// `invalidate` : la commande change le morceau ou la position, un statut
    /// déjà demandé est périmé. Pause, reprise et volume n'invalident pas, pour
    /// qu'un geste répété ne masque pas la perte de l'appareil.
    fn send(
        &self,
        action: ControlAction,
        value: Option<f64>,
        invalidate: bool,
    ) -> Result<(), DomainError> {
        let toggles = matches!(action, ControlAction::Play | ControlAction::Pause);
        {
            let mut s = self.lock();
            if s.dead {
                return Err(DomainError::Audio("appareil distant indisponible".into()));
            }
            if invalidate {
                s.generation += 1;
            }
            if toggles {
                s.commands += 1;
            }
        }
        let result = self
            .client
            .control(&CastControl { action, value })
            .map_err(DomainError::Audio);
        if toggles {
            self.lock().commands += 1;
        }
        result
    }

    /// Une interrogation de `/status` ; le fil l'appelle chaque seconde.
    #[doc(hidden)]
    pub fn poll_once(&self) {
        let (generation, commands) = {
            let s = self.lock();
            if s.dead {
                return;
            }
            (s.generation, s.commands)
        };
        let result = self.client.status();
        let events = {
            let mut s = self.lock();
            if s.dead || s.casting || s.generation != generation {
                // Une commande ou un changement de morceau a eu lieu pendant
                // la requête : cette réponse est périmée.
                return;
            }
            match result {
                Ok(status) => {
                    s.failed_polls = 0;
                    let settled = s.commands == commands;
                    let volume = status.volume;
                    let event = self.apply_status(&mut s, status, settled);
                    let mut events = Vec::new();
                    if !s.dead {
                        // Le premier relevé sert de base, sans événement.
                        let before = s.volume.replace(volume);
                        if before.is_some_and(|v| (v - volume).abs() > VOLUME_STEP) {
                            events.push(RemoteEvent::Volume);
                        }
                    }
                    events.extend(event);
                    events
                }
                Err(_) => {
                    s.failed_polls += 1;
                    if s.failed_polls >= MAX_FAILED_POLLS {
                        s.dead = true;
                        vec![RemoteEvent::Lost]
                    } else {
                        Vec::new()
                    }
                }
            }
        };
        for e in events {
            (self.events)(e);
        }
    }

    /// Dernière position connue, plus le temps écoulé si on joue, plafonnée à la durée.
    fn extrapolated_ms(&self, s: &State) -> u64 {
        let mut ms = s.position_ms;
        if s.state == CastState::Playing {
            ms += (self.clock)().saturating_duration_since(s.at).as_millis() as u64;
        }
        if s.duration_ms > 0 {
            ms = ms.min(s.duration_ms);
        }
        ms
    }

    /// `settled` : aucune pause ni reprise n'a eu lieu pendant la requête.
    fn apply_status(
        &self,
        s: &mut State,
        status: CastStatus,
        settled: bool,
    ) -> Option<RemoteEvent> {
        if let Some(ours) = s.last_url.clone() {
            let foreign = status.track_url.as_deref().filter(|theirs| *theirs != ours);
            if let Some(theirs) = foreign.filter(|_| status.state != CastState::TakenOver) {
                if let Some(event) = self.chained(s, theirs, &status) {
                    return event;
                }
            }
            let now = (self.clock)();
            // Borne seulement en mode refus : un listeningUnicorns rapporte
            // `Loading` tant qu'il télécharge.
            let stuck = status.state == CastState::Loading
                && self.refusals.load(Ordering::SeqCst)
                && s.loading_since
                    .is_some_and(|t| now.saturating_duration_since(t) > LOADING_LIMIT);
            if status.state != CastState::Loading {
                s.loading_since = None;
            }
            let end = match &status.track_url {
                _ if status.state == CastState::TakenOver => Some(RemoteEvent::TakenOver),
                Some(theirs) if *theirs != ours => Some(RemoteEvent::TakenOver),
                // Plus rien de reçu, ou notre morceau abandonné là-bas.
                None => Some(RemoteEvent::Stopped),
                // Déjà compté comme refusé : le lecteur passe à la suite.
                Some(_) if s.refused => return None,
                Some(_) if status.state == CastState::Stopped => Some(RemoteEvent::Stopped),
                Some(_) if status.state == CastState::Error || stuck => {
                    return self.refuse(s);
                }
                Some(_) => None,
            };
            if end.is_some() {
                s.dead = true;
                return end;
            }
            if status.state == CastState::Playing {
                s.refusals = 0;
            }
        }
        if !settled {
            return None;
        }
        let before = s.state;
        s.state = status.state;
        s.position_ms = status.position_ms;
        s.at = (self.clock)();
        s.last_url.as_ref()?;
        match (before, s.state) {
            (CastState::Playing | CastState::Loading, CastState::Paused) => {
                Some(RemoteEvent::Paused)
            }
            (CastState::Paused | CastState::Loading, CastState::Playing) => {
                Some(RemoteEvent::Resumed)
            }
            _ => None,
        }
    }

    /// Le récepteur joue `theirs`, qui n'est pas notre morceau : est-ce le
    /// suivant annoncé, qu'il a enchaîné ? Alors notre morceau est fini et
    /// ce suivant est « déjà joué là-bas ». `None` : ce n'est pas lui.
    fn chained(
        &self,
        s: &mut State,
        theirs: &str,
        status: &CastStatus,
    ) -> Option<Option<RemoteEvent>> {
        let known = s.adopted.as_ref().is_some_and(|a| a.url == theirs);
        if !known {
            let next = match s.next.take_if(|n| n.media.url == theirs) {
                Some(next) => next,
                None => {
                    let i = s.superseded.iter().position(|n| n.media.url == theirs)?;
                    s.superseded.remove(i)
                }
            };
            // Le récepteur joue déjà ce suivant : c'est lui, le morceau en cours.
            s.current = Some(next.path.clone());
            s.adopted = Some(Adopted {
                path: next.path,
                url: next.media.url,
                duration_ms: next.media.duration_ms,
                position_ms: 0,
                at: (self.clock)(),
            });
        }
        if let Some(a) = s.adopted.as_mut() {
            a.position_ms = status.position_ms;
            a.at = (self.clock)();
        }
        if status.state == CastState::Playing {
            s.refusals = 0;
        }
        if s.state != CastState::Ended {
            s.position_ms = self.extrapolated_ms(s);
            s.state = CastState::Ended;
            s.at = (self.clock)();
        }
        Some(None)
    }

    /// Notre morceau est en erreur ou bloqué au chargement.
    fn refuse(&self, s: &mut State) -> Option<RemoteEvent> {
        if !self.refusals.load(Ordering::SeqCst) {
            s.dead = true;
            return Some(RemoteEvent::Failed);
        }
        s.refusals += 1;
        if s.refusals >= MAX_REFUSALS {
            s.dead = true;
            return Some(RemoteEvent::Failed);
        }
        s.refused = true;
        s.loading_since = None;
        s.state = CastState::Ended;
        s.at = (self.clock)();
        Some(RemoteEvent::Refused)
    }
}

fn poll_loop(weak: Weak<RemoteAudio>) {
    loop {
        let mut waited = Duration::ZERO;
        while waited < POLL_PERIOD {
            match weak.upgrade() {
                Some(r) if !r.stop_flag.load(Ordering::SeqCst) => {}
                _ => return,
            }
            std::thread::sleep(POLL_STEP);
            waited += POLL_STEP;
        }
        let Some(r) = weak.upgrade() else { return };
        if r.stop_flag.load(Ordering::SeqCst) || r.lock().dead {
            return;
        }
        r.poll_once();
    }
}

impl Drop for RemoteAudio {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl AudioPort for RemoteAudio {
    fn play(&self, path: &Path, start_position: Duration) -> Result<(), DomainError> {
        self.ensure_alive()?;
        // Avant d'adopter : un échec ne doit pas oublier le morceau enchaîné.
        let content_type = self
            .publisher
            .content_type(path)
            .ok_or_else(|| DomainError::Audio(UNSUPPORTED.into()))?;
        if self.adopt(path) {
            let kick = {
                let mut s = self.lock();
                s.current = Some(path.to_path_buf());
                match s.held_next.take() {
                    Some(h) if h.loads == s.loads && !s.dead => {
                        s.pending_next = Some(h);
                        true
                    }
                    _ => false,
                }
            };
            if kick {
                self.kick_next();
            }
            return Ok(());
        }
        let start_ms = start_position.as_millis() as u64;
        // Déjà publié comme suivant : même URL, le récepteur reconnaît ce
        // qu'il a préchargé.
        let announced = self.announced(path);
        let mut media = match announced {
            Some(mut media) => {
                media.position_ms = start_ms;
                media
            }
            None => {
                let (url, cover_url) = self
                    .publisher
                    .publish(path)
                    .ok_or_else(|| DomainError::NotFound(path.display().to_string()))?;
                self.media(path, url, cover_url, content_type, start_ms)
            }
        };
        let url = media.url.clone();
        // Les suivants en attente tombent (la LOAD emporte le suivant) ;
        // un suivant en cours d'envoi passe avant.
        {
            let mut s = self.lock();
            s.loads += 1;
            s.pending_next = None;
            s.held_next = None;
            s.current = Some(path.to_path_buf());
        }
        let _io = self.io.lock().unwrap_or_else(|e| e.into_inner());
        {
            // Avant d'envoyer : le récepteur peut déjà répondre avec la nouvelle URL.
            let mut s = self.lock();
            s.generation += 1;
            s.casting = true;
            s.last_url = Some(url);
            if let Some(next) = &s.next {
                media.next_url = Some(next.media.url.clone());
                media.next_content_type = next.media.content_type.clone();
            }
            // La LOAD remplace la file du récepteur.
            s.superseded.clear();
        }
        if let Err(e) = self.client.cast(&media) {
            self.publisher.clear();
            let refused = self.refusals.load(Ordering::SeqCst) && e.starts_with(DEVICE_REFUSAL);
            let failed = {
                let mut s = self.lock();
                s.generation += 1;
                s.casting = false;
                s.last_url = None;
                // Publications effacées : le suivant n'est plus joignable.
                s.next = None;
                s.superseded.clear();
                if !refused {
                    return Err(DomainError::Audio(e));
                }
                // Refusé au chargement : compté comme un refus en lecture.
                s.refusals += 1;
                s.refused = false;
                s.loading_since = None;
                s.state = CastState::Ended;
                s.at = (self.clock)();
                if s.refusals >= MAX_REFUSALS {
                    s.dead = true;
                }
                s.dead
            };
            if failed {
                (self.events)(RemoteEvent::Failed);
                return Err(DomainError::Audio(e));
            }
            return Err(DomainError::Audio(REFUSED.into()));
        }
        let now = (self.clock)();
        let mut s = self.lock();
        s.generation += 1;
        s.casting = false;
        // Ce qu'un statut a pu faire passer pour enchaîné pendant l'envoi
        // n'a plus lieu d'être : la LOAD a remplacé la file.
        s.adopted = None;
        if s.next
            .as_ref()
            .is_some_and(|n| Some(&n.media.url) == s.last_url.as_ref())
        {
            s.next = None;
        }
        s.state = CastState::Playing;
        s.position_ms = start_ms;
        s.duration_ms = media.duration_ms;
        s.at = now;
        s.refused = false;
        s.loading_since = Some(now);
        Ok(())
    }

    fn pause(&self) -> Result<(), DomainError> {
        self.send(ControlAction::Pause, None, false)?;
        let mut s = self.lock();
        s.position_ms = self.extrapolated_ms(&s);
        s.state = CastState::Paused;
        s.at = (self.clock)();
        Ok(())
    }

    fn resume(&self) -> Result<(), DomainError> {
        self.send(ControlAction::Play, None, false)?;
        let mut s = self.lock();
        s.position_ms = self.extrapolated_ms(&s);
        s.state = CastState::Playing;
        s.at = (self.clock)();
        Ok(())
    }

    fn stop(&self) -> Result<(), DomainError> {
        self.publisher.clear();
        let result = self.send(ControlAction::Stop, None, true);
        let mut s = self.lock();
        s.generation += 1;
        s.loads += 1;
        s.pending_next = None;
        s.held_next = None;
        s.current = None;
        s.state = CastState::Stopped;
        s.position_ms = 0;
        s.last_url = None;
        s.next = None;
        s.adopted = None;
        s.superseded.clear();
        s.refused = false;
        s.loading_since = None;
        s.at = (self.clock)();
        result
    }

    fn seek(&self, position: Duration) -> Result<(), DomainError> {
        self.send(ControlAction::Seek, Some(position.as_millis() as f64), true)?;
        let mut s = self.lock();
        s.generation += 1;
        s.position_ms = position.as_millis() as u64;
        s.at = (self.clock)();
        Ok(())
    }

    fn set_volume(&self, volume: f32) -> Result<(), DomainError> {
        self.send(ControlAction::Volume, Some(volume as f64), false)
    }

    fn position(&self) -> Duration {
        let s = self.lock();
        Duration::from_millis(self.extrapolated_ms(&s))
    }

    fn is_playing(&self) -> bool {
        let s = self.lock();
        !s.dead && matches!(s.state, CastState::Playing | CastState::Loading)
    }

    fn is_paused(&self) -> bool {
        let s = self.lock();
        !s.dead && s.state == CastState::Paused
    }

    fn is_finished(&self) -> bool {
        let s = self.lock();
        !s.dead && s.state == CastState::Ended
    }

    fn received_share(&self) -> Option<f64> {
        let path = self.lock().current.clone()?;
        self.publisher.received_share(&path)
    }

    fn set_next(&self, next: Option<&Path>) {
        self.announce(next, true);
    }

    fn set_next_before_play(&self, next: Option<&Path>) {
        self.announce(next, false);
    }
}
