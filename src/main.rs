use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use eframe::egui;
use application::{
    ports::artwork_port::ArtworkPort,
    ports::audio_port::AudioPort,
    usecases::{library_usecase::LibraryUseCase, player_usecase::PlayerUseCase},
};
use infrastructure::{
    audio::rodio_player::RodioPlayer,
    local::artwork_provider::LocalArtworkProvider,
    local::file_scanner::LocalFileScanner,
    local::fs_importer::FsImporter,
    persistence::sqlite_repository::SqliteTrackRepository,
};
use presentation::app::MusicPlayerApp;
use presentation::artwork::ArtworkCache;

fn main() -> eframe::Result<()> {
    env_logger::init();

    let music_dir = dirs::audio_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."));

    let data_dir = dirs::data_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("music-player");
    std::fs::create_dir_all(&data_dir).ok();
    let db_path = data_dir.join("library.db");

    let repository: Arc<RwLock<dyn domain::repositories::track_repository::TrackRepository>> =
        Arc::new(RwLock::new(
            SqliteTrackRepository::open(&db_path).expect("ouverture base de données"),
        ));

    let scanner = Arc::new(LocalFileScanner::new());

    // Keep _stream alive for the entire duration of the program —
    // dropping it would silence all audio.
    let (rodio_player, _stream) = match RodioPlayer::new() {
        Ok(pair) => pair,
        Err(e) => {
            eprintln!("Impossible d'initialiser l'audio : {e}");
            std::process::exit(1);
        }
    };
    let audio: Arc<dyn AudioPort> = Arc::new(rodio_player);

    let player = Arc::new(RwLock::new(PlayerUseCase::new(audio, repository.clone())));
    let importer = Arc::new(FsImporter::new());
    let library = Arc::new(LibraryUseCase::new(scanner, repository, importer));

    let artwork_provider: Arc<dyn ArtworkPort> = Arc::new(LocalArtworkProvider::new());
    let artwork = ArtworkCache::new(artwork_provider);

    let library_root = dirs::audio_dir()
        .unwrap_or_else(|| music_dir.clone())
        .join("MusicPlayer");

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([960.0, 620.0])
            .with_min_inner_size([600.0, 400.0])
            .with_title("Music Player"),
        ..Default::default()
    };

    eframe::run_native(
        "Music Player",
        options,
        Box::new(move |cc| -> Box<dyn eframe::App> {
            presentation::theme::apply(&cc.egui_ctx);
            Box::new(MusicPlayerApp::new(player, library, artwork, music_dir, library_root))
        }),
    )
}
