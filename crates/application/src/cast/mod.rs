//! Sorties audio du cast : appareil distant et sortie commutable.

mod remote_audio;
mod switchable_audio;

pub use remote_audio::{MediaPublisher, RemoteAudio, RemoteEvent, TrackInfo};
pub use switchable_audio::SwitchableAudio;
