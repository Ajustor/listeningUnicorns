//! Point d'entrée Android. Le .so est construit par cargo-ndk puis empaqueté par Gradle :
//!   (via la tâche Gradle `buildRust`) cargo ndk -t arm64-v8a -p music-player-android -- build --release

#[cfg(target_os = "android")]
mod android {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, RwLock};
    use std::time::Duration;

    use application::{
        ports::artwork_port::ArtworkPort,
        ports::audio_port::AudioPort,
        ports::settings_port::SettingsPort,
        usecases::{library_usecase::LibraryUseCase, player_usecase::PlayerUseCase},
    };
    use domain::errors::DomainError;
    use infrastructure::{
        audio::rodio_player::RodioPlayer,
        local::artwork_provider::LocalArtworkProvider,
        local::file_scanner::LocalFileScanner,
        local::fs_importer::FsImporter,
        persistence::file_settings::FileSettings,
        persistence::sqlite_repository::SqliteTrackRepository,
    };
    use presentation::app::MusicPlayerApp;
    use presentation::artwork::ArtworkCache;

    /// Lecture silencieuse de repli : si l'audio n'est pas disponible sur l'appareil,
    /// l'UI démarre quand même (au lieu de planter).
    struct SilentAudio;
    impl AudioPort for SilentAudio {
        fn play(&self, _path: &Path, _start: Duration) -> Result<(), DomainError> {
            Ok(())
        }
        fn pause(&self) -> Result<(), DomainError> {
            Ok(())
        }
        fn resume(&self) -> Result<(), DomainError> {
            Ok(())
        }
        fn stop(&self) -> Result<(), DomainError> {
            Ok(())
        }
        fn seek(&self, _pos: Duration) -> Result<(), DomainError> {
            Ok(())
        }
        fn set_volume(&self, _v: f32) -> Result<(), DomainError> {
            Ok(())
        }
        fn position(&self) -> Duration {
            Duration::ZERO
        }
        fn is_playing(&self) -> bool {
            false
        }
        fn is_paused(&self) -> bool {
            false
        }
        fn is_finished(&self) -> bool {
            false
        }
    }

    #[no_mangle]
    fn android_main(app: winit::platform::android::activity::AndroidApp) {
        use android_logger::Config;
        android_logger::init_once(Config::default().with_max_level(log::LevelFilter::Info));

        // Dossier interne inscriptible pour la base et la bibliothèque gérée.
        let data_dir = app
            .internal_data_path()
            .unwrap_or_else(|| PathBuf::from("/data/local/tmp/music-player"));
        std::fs::create_dir_all(&data_dir).ok();
        let covers_dir = data_dir.join("covers");

        let repository: Arc<RwLock<dyn domain::repositories::track_repository::TrackRepository>> =
            Arc::new(RwLock::new(
                SqliteTrackRepository::open(&data_dir.join("library.db"))
                    .expect("ouverture base de données"),
            ));

        let scanner = Arc::new(LocalFileScanner::new());

        // Garde le flux audio en vie le temps du programme ; repli silencieux sinon.
        let mut _audio_stream = None;
        let audio: Arc<dyn AudioPort> = match RodioPlayer::new() {
            Ok((player, stream)) => {
                _audio_stream = Some(stream);
                Arc::new(player)
            }
            Err(e) => {
                log::warn!("Audio indisponible ({e}) — lecture silencieuse");
                Arc::new(SilentAudio)
            }
        };

        let player = Arc::new(RwLock::new(PlayerUseCase::new(audio, repository.clone())));
        let importer = Arc::new(FsImporter::new());
        let library = Arc::new(LibraryUseCase::new(scanner, repository, importer, covers_dir.clone()));

        let artwork_provider: Arc<dyn ArtworkPort> = Arc::new(LocalArtworkProvider::new(covers_dir));
        let artwork = ArtworkCache::new(artwork_provider);

        let settings: Arc<dyn SettingsPort> = Arc::new(FileSettings::new(data_dir.join("settings.json")));

        let music_dir = PathBuf::from("/sdcard/Music");
        let library_root = data_dir.join("Library");

        // Android n'active pas la feature `youtube` : aucune source distante.
        let remote: Option<Arc<dyn application::ports::remote_source_port::RemoteSourcePort>> = None;

        // Échelle de l'UI : winit/eframe peut rapporter un facteur d'échelle erroné sur Android
        // (résultat : interface minuscule). On force le pixels_per_point canonique d'Android,
        // soit densité_dpi / 160 (la conversion standard dp→px ; 160 dpi = 1×).
        let ppp = (app.config().density().unwrap_or(160) as f32 / 160.0).clamp(1.0, 4.0);

        // eframe 0.27 n'a pas de champ `android_app` : on passe l'AndroidApp à winit
        // via le hook `event_loop_builder` (with_android_app).
        let options = eframe::NativeOptions {
            event_loop_builder: Some(Box::new(move |builder| {
                use winit::platform::android::EventLoopBuilderExtAndroid;
                builder.with_android_app(app);
            })),
            ..Default::default()
        };

        let _ = eframe::run_native(
            "Music Player",
            options,
            Box::new(move |cc| -> Box<dyn eframe::App> {
                presentation::theme::apply(&cc.egui_ctx);
                // Applique l'échelle calculée depuis la densité écran (cf. `ppp` ci-dessus).
                cc.egui_ctx.set_pixels_per_point(ppp);
                Box::new(MusicPlayerApp::new(
                    player,
                    library,
                    artwork,
                    settings,
                    music_dir,
                    library_root,
                    remote,
                ))
            }),
        );
    }
}
