#[cfg(feature = "youtube")]
pub mod yt_music;

#[cfg(feature = "youtube")]
pub use yt_music::YtMusicSource;
