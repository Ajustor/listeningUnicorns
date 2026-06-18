//! Contrôles média OS (touches multimédia clavier + overlay Windows SMTC).
//!
//! Encapsule `souvlaki` derrière une façade `MediaBridge` exposant la **même** API
//! sous tous les `cfg`. Sur Android, `souvlaki` n'est pas une dépendance : la façade
//! devient un no-op pour que `app.rs` compile partout.

/// Action de lecture déduite d'un événement média OS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaAction {
    Toggle,
    Play,
    Pause,
    Next,
    Previous,
    Stop,
}

/// Traduit un événement média `souvlaki` en `MediaAction` (les événements non
/// gérés — volume, seek, etc. — renvoient `None`).
#[cfg(not(target_os = "android"))]
pub fn map_media_event(ev: &souvlaki::MediaControlEvent) -> Option<MediaAction> {
    use souvlaki::MediaControlEvent as E;
    Some(match ev {
        E::Toggle => MediaAction::Toggle,
        E::Play => MediaAction::Play,
        E::Pause => MediaAction::Pause,
        E::Next => MediaAction::Next,
        E::Previous => MediaAction::Previous,
        E::Stop => MediaAction::Stop,
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// Implémentation desktop (SMTC via souvlaki)
// ---------------------------------------------------------------------------
#[cfg(not(target_os = "android"))]
mod imp {
    use super::{map_media_event, MediaAction};
    use souvlaki::{MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, PlatformConfig};
    use std::sync::mpsc::{self, Receiver};

    /// Façade des contrôles média : détient les `MediaControls` OS et draine les
    /// événements reçus via un canal `mpsc`.
    pub struct MediaBridge {
        controls: MediaControls,
        rx: Receiver<MediaControlEvent>,
    }

    impl MediaBridge {
        /// Crée les contrôles média et attache le callback. `hwnd` est le handle de
        /// fenêtre Windows (pointeur brut) ; ignoré sur les autres plateformes.
        /// Renvoie `None` si l'OS refuse la création des contrôles.
        pub fn new(hwnd: Option<*mut std::ffi::c_void>) -> Option<Self> {
            let config = PlatformConfig {
                dbus_name: "music_player",
                display_name: "Music Player",
                hwnd,
            };
            let mut controls = MediaControls::new(config).ok()?;
            let (tx, rx) = mpsc::channel();
            controls
                .attach(move |event: MediaControlEvent| {
                    let _ = tx.send(event);
                })
                .ok()?;
            Some(Self { controls, rx })
        }

        /// Draine les événements reçus depuis la dernière frame et les traduit en actions.
        pub fn poll(&mut self) -> Vec<MediaAction> {
            self.rx.try_iter().filter_map(|ev| map_media_event(&ev)).collect()
        }

        /// Crée le `MediaBridge` à partir d'une fenêtre eframe (extrait le HWND sous
        /// Windows). Renvoie `None` si le handle est indisponible ou non Windows.
        pub fn from_frame(frame: &eframe::Frame) -> Option<Self> {
            Self::new(hwnd_from_frame(frame))
        }

        /// Publie les métadonnées et le statut de lecture vers l'overlay OS (SMTC).
        pub fn set_now_playing(
            &mut self,
            title: &str,
            artist: &str,
            album: &str,
            playing: bool,
        ) {
            let _ = self.controls.set_metadata(MediaMetadata {
                title: Some(title),
                artist: Some(artist),
                album: Some(album),
                ..Default::default()
            });
            let playback = if playing {
                MediaPlayback::Playing { progress: None }
            } else {
                MediaPlayback::Paused { progress: None }
            };
            let _ = self.controls.set_playback(playback);
        }
    }

    /// Extrait le HWND (pointeur brut) de la fenêtre eframe sous Windows.
    /// `None` hors Windows ou si le handle est indisponible.
    fn hwnd_from_frame(frame: &eframe::Frame) -> Option<*mut std::ffi::c_void> {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        match frame.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(w) => Some(w.hwnd.get() as *mut std::ffi::c_void),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Implémentation no-op (Android : souvlaki absent)
// ---------------------------------------------------------------------------
#[cfg(target_os = "android")]
mod imp {
    use super::MediaAction;

    /// Façade no-op : mêmes signatures que la version desktop, ne fait rien.
    pub struct MediaBridge;

    impl MediaBridge {
        pub fn new(_hwnd: Option<*mut std::ffi::c_void>) -> Option<Self> {
            None
        }

        pub fn from_frame(_frame: &eframe::Frame) -> Option<Self> {
            None
        }

        pub fn poll(&mut self) -> Vec<MediaAction> {
            Vec::new()
        }

        pub fn set_now_playing(&mut self, _title: &str, _artist: &str, _album: &str, _playing: bool) {
        }
    }
}

pub use imp::MediaBridge;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_action_variants_are_distinct() {
        // Garde-fou trivial : les constructeurs existent et se comparent.
        assert_ne!(MediaAction::Play, MediaAction::Pause);
        assert_eq!(MediaAction::Toggle, MediaAction::Toggle);
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn map_media_event_maps_known_events_and_ignores_others() {
        use souvlaki::{MediaControlEvent as E, SeekDirection};
        assert_eq!(map_media_event(&E::Toggle), Some(MediaAction::Toggle));
        assert_eq!(map_media_event(&E::Play), Some(MediaAction::Play));
        assert_eq!(map_media_event(&E::Pause), Some(MediaAction::Pause));
        assert_eq!(map_media_event(&E::Next), Some(MediaAction::Next));
        assert_eq!(map_media_event(&E::Previous), Some(MediaAction::Previous));
        assert_eq!(map_media_event(&E::Stop), Some(MediaAction::Stop));
        // Événements non gérés -> None.
        assert_eq!(map_media_event(&E::Seek(SeekDirection::Forward)), None);
        assert_eq!(map_media_event(&E::SetVolume(0.5)), None);
        assert_eq!(map_media_event(&E::Raise), None);
    }
}
