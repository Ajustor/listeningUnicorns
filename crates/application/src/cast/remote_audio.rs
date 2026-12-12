use crate::ports::audio_port::AudioPort;
use crate::ports::cast_port::CastClientPort;
use domain::entities::cast::{CastControl, CastMedia, CastState, CastStatus, ControlAction};
use domain::entities::track::Track;
use domain::errors::DomainError;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

/// Nombre d'échecs consécutifs de `/status` avant de déclarer l'appareil perdu.
const MAX_FAILED_POLLS: u32 = 3;
const POLL_PERIOD: Duration = Duration::from_secs(1);
const POLL_STEP: Duration = Duration::from_millis(100);

/// Rend un fichier local accessible à l'appareil distant : URL du média et de la pochette.
pub trait MediaPublisher: Send + Sync {
    fn publish(&self, path: &Path) -> Option<(String, Option<String>)>;
    fn clear(&self);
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
}

impl RemoteAudio {
    /// Crée la sortie et démarre le fil qui interroge `/status` chaque seconde.
    pub fn new(
        client: Arc<dyn CastClientPort>,
        publisher: Arc<dyn MediaPublisher>,
        info: Arc<dyn TrackInfo>,
        events: Box<dyn Fn(RemoteEvent) + Send + Sync>,
    ) -> Arc<RemoteAudio> {
        let this = Self::without_thread(client, publisher, info, events, Arc::new(Instant::now));
        let weak: Weak<RemoteAudio> = Arc::downgrade(&this);
        std::thread::spawn(move || poll_loop(weak));
        this
    }

    /// Variante sans fil d'interrogation, avec horloge injectable : pour les tests.
    #[doc(hidden)]
    pub fn without_thread(
        client: Arc<dyn CastClientPort>,
        publisher: Arc<dyn MediaPublisher>,
        info: Arc<dyn TrackInfo>,
        events: Box<dyn Fn(RemoteEvent) + Send + Sync>,
        clock: Clock,
    ) -> Arc<RemoteAudio> {
        let now = clock();
        Arc::new(RemoteAudio {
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
            }),
            stop_flag: AtomicBool::new(false),
        })
    }

    /// Arrête le fil d'interrogation. Idempotent.
    pub fn shutdown(&self) {
        self.stop_flag.store(true, Ordering::SeqCst);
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
        let event = {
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
                    self.apply_status(&mut s, status, settled)
                }
                Err(_) => {
                    s.failed_polls += 1;
                    if s.failed_polls >= MAX_FAILED_POLLS {
                        s.dead = true;
                        Some(RemoteEvent::Lost)
                    } else {
                        None
                    }
                }
            }
        };
        if let Some(e) = event {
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
        if let Some(ours) = &s.last_url {
            let end = match &status.track_url {
                Some(theirs) if theirs != ours => Some(RemoteEvent::TakenOver),
                // Plus rien de reçu, ou notre morceau abandonné là-bas.
                None => Some(RemoteEvent::Stopped),
                Some(_) if status.state == CastState::Stopped => Some(RemoteEvent::Stopped),
                Some(_) if status.state == CastState::Error => Some(RemoteEvent::Failed),
                Some(_) => None,
            };
            if end.is_some() {
                s.dead = true;
                return end;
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
        let (url, cover_url) = self
            .publisher
            .publish(path)
            .ok_or_else(|| DomainError::NotFound(path.display().to_string()))?;
        let track = self.info.info(path);
        let start_ms = start_position.as_millis() as u64;
        let media = CastMedia {
            url: url.clone(),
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
            content_type: None,
            next_content_type: None,
        };
        {
            // Avant d'envoyer : le récepteur peut déjà répondre avec la nouvelle URL.
            let mut s = self.lock();
            s.generation += 1;
            s.casting = true;
            s.last_url = Some(url);
        }
        if let Err(e) = self.client.cast(&media) {
            self.publisher.clear();
            let mut s = self.lock();
            s.generation += 1;
            s.casting = false;
            s.last_url = None;
            return Err(DomainError::Audio(e));
        }
        let mut s = self.lock();
        s.generation += 1;
        s.casting = false;
        s.state = CastState::Playing;
        s.position_ms = start_ms;
        s.duration_ms = media.duration_ms;
        s.at = (self.clock)();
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
        s.state = CastState::Stopped;
        s.position_ms = 0;
        s.last_url = None;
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
}
