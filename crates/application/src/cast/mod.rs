//! Sorties audio du cast : appareil distant et sortie commutable.

mod remote_audio;
mod switchable_audio;

pub use remote_audio::{
    content_type_of, MediaPublisher, RemoteAudio, RemoteEvent, TrackInfo, REFUSED, UNSUPPORTED,
};
pub use switchable_audio::SwitchableAudio;
