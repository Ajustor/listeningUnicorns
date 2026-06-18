//! Android entry point. Build with cargo-ndk:
//!   cargo ndk --target aarch64-linux-android --platform 26 -- build --release --lib -p music-player-android

#[cfg(target_os = "android")]
mod android {
    use std::path::PathBuf;
    use std::sync::{Arc, RwLock};

    use application::{
        ports::audio_port::AudioPort,
        usecases::{library_usecase::LibraryUseCase, player_usecase::PlayerUseCase},
    };
    use infrastructure::{
        audio::rodio_player::RodioPlayer,
        local::file_scanner::LocalFileScanner,
        persistence::in_memory_repository::InMemoryTrackRepository,
    };
    use presentation::app::MusicPlayerApp;

    #[no_mangle]
    fn android_main(app: eframe::android_activity::AndroidApp) {
        use android_logger::Config;
        android_logger::init_once(Config::default().with_max_level(log::LevelFilter::Info));

        // Music directory on Android
        let music_dir = PathBuf::from("/sdcard/Music");

        let repository: Arc<RwLock<dyn domain::repositories::track_repository::TrackRepository>> =
            Arc::new(RwLock::new(InMemoryTrackRepository::new()));

        let scanner = Arc::new(LocalFileScanner::new());

        let (rodio_player, _stream) = RodioPlayer::new().expect("audio init failed");
        let audio: Arc<dyn AudioPort> = Arc::new(rodio_player);

        let player = Arc::new(RwLock::new(PlayerUseCase::new(audio, repository.clone())));
        let library = Arc::new(LibraryUseCase::new(scanner, repository));

        let options = eframe::NativeOptions {
            android_app: Some(app),
            ..Default::default()
        };

        eframe::run_native(
            "Music Player",
            options,
            Box::new(move |_cc| -> Box<dyn eframe::App> {
                Box::new(MusicPlayerApp::new(player, library, music_dir))
            }),
        )
        .expect("eframe failed");
    }
}
