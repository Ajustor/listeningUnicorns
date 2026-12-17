//! Garde la file de lecture entre deux lancements : quoi comparer, quand
//! écrire. Partagé entre l'interface et le fil de lecture (`session`), qui
//! tourne aussi quand l'app est en arrière-plan sur Android.

use std::collections::HashMap;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};

use application::usecases::player_usecase::PlayerUseCase;
use domain::entities::playback::SavedPlayback;
use domain::entities::player_state::{PlaybackStatus, RepeatMode};
use domain::entities::source::RemoteTrack;
use domain::entities::track::TrackId;
use infrastructure::persistence::playback_store::PlaybackStore;

use crate::platform;

/// Ce qui, s'il change, est écrit tout de suite.
#[derive(Clone, PartialEq)]
struct Key {
    tracks: Vec<TrackId>,
    original: Vec<TrackId>,
    index: Option<usize>,
    shuffle: bool,
    repeat: RepeatMode,
    status: PlaybackStatus,
    foreground: bool,
}

/// La position est réécrite une fois déplacée de 5 s en lecture, d'1 s
/// sinon (un déplacement pendant la pause).
pub(crate) fn position_due(saved: f64, now: f64, playing: bool) -> bool {
    let moved = (now - saved).abs();
    if playing { moved >= 5.0 } else { moved >= 1.0 }
}

pub(crate) struct Saver {
    store: PlaybackStore,
    /// La file gardée a été rendue au lecteur (ou une autre lancée avant) :
    /// rien n'est écrit avant, sinon une file vide écraserait la sauvegarde.
    pub(crate) restored: bool,
    /// Ce qui a été écrit en dernier, et à quelle position.
    saved: Option<(Key, f64)>,
    /// Le fil d'écriture (démarré à la première écriture).
    tx: Option<Sender<Option<SavedPlayback>>>,
    /// Ce que la source a donné pour chaque titre exploré de la file.
    pub(crate) explored: HashMap<TrackId, RemoteTrack>,
}

impl Saver {
    pub(crate) fn new(store: PlaybackStore) -> Self {
        Self {
            store,
            restored: false,
            saved: None,
            tx: None,
            explored: HashMap::new(),
        }
    }

    pub(crate) fn load(&self) -> Option<SavedPlayback> {
        self.store.load()
    }

    /// Ce que tient le lecteur maintenant, comparé et écrit.
    fn state(p: &PlayerUseCase) -> (Key, f64) {
        let snap = p.snapshot();
        let key = Key {
            tracks: snap.tracks,
            original: snap.original,
            index: snap.index,
            shuffle: snap.shuffle,
            repeat: snap.repeat,
            status: p.get_state().status,
            foreground: platform::is_foreground(),
        };
        (key, snap.position_secs)
    }

    /// Après la restauration : le fichier dit déjà ceci, rien à écrire.
    pub(crate) fn mark_saved(&mut self, p: &PlayerUseCase) {
        self.saved = Some(Self::state(p));
    }

    /// Écrit la file si elle a changé (titres, ordre, titre en cours,
    /// aléatoire, répétition, lecture / pause, à l'écran ou non) ou si la
    /// position a bougé (voir `position_due`). Rien avant la restauration.
    /// Une file vide efface le fichier.
    pub(crate) fn save_if_changed(&mut self, p: &PlayerUseCase) {
        if !self.restored {
            return;
        }
        let (key, position) = Self::state(p);
        let due = match &self.saved {
            None => true,
            Some((last, at)) => {
                *last != key || position_due(*at, position, key.status == PlaybackStatus::Playing)
            }
        };
        if !due {
            return;
        }
        let write = (!key.tracks.is_empty()).then(|| SavedPlayback {
            explored: key
                .tracks
                .iter()
                .filter_map(|id| self.explored.get(id).cloned())
                .collect(),
            tracks: key.tracks.clone(),
            original: key.original.clone(),
            index: key.index,
            shuffle: key.shuffle,
            repeat: key.repeat,
            position_secs: position,
        });
        self.saved = Some((key, position));
        self.send(write);
    }

    /// Confie une écriture (`None` : effacer) au fil d'écriture, qui n'écrit
    /// que la plus récente, dans l'ordre.
    fn send(&mut self, write: Option<SavedPlayback>) {
        let store = self.store.clone();
        let tx = self.tx.get_or_insert_with(|| {
            let (tx, rx) = channel::<Option<SavedPlayback>>();
            std::thread::spawn(move || {
                while let Ok(mut next) = rx.recv() {
                    while let Ok(newer) = rx.try_recv() {
                        next = newer;
                    }
                    match next {
                        Some(p) => {
                            let _ = store.save(&p);
                        }
                        None => store.clear(),
                    }
                }
            });
            tx
        });
        let _ = tx.send(write);
    }
}

/// Celui de l'app lancée, pour le fil de lecture.
static SHARED: Mutex<Option<Arc<Mutex<Saver>>>> = Mutex::new(None);

pub(crate) fn share(saver: Arc<Mutex<Saver>>) {
    *SHARED.lock().unwrap_or_else(|e| e.into_inner()) = Some(saver);
}

/// Appelé par le fil de lecture : enregistre aussi quand l'interface dort.
/// Toujours le lecteur, puis le `Saver` (même ordre que l'interface).
pub(crate) fn save_in_background() {
    let Some(saver) = SHARED.lock().unwrap_or_else(|e| e.into_inner()).clone() else {
        return;
    };
    let p = crate::state::services()
        .player
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    saver
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .save_if_changed(&p);
}

#[cfg(test)]
mod tests {
    use super::position_due;

    #[test]
    fn position_is_due_after_5_s_of_play_or_1_s_paused() {
        assert!(!position_due(10.0, 13.0, true));
        assert!(position_due(10.0, 15.0, true));
        assert!(position_due(15.0, 10.0, true));
        assert!(!position_due(10.0, 10.5, false));
        assert!(position_due(10.0, 11.0, false));
    }
}
