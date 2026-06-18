use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use eframe::egui;
use application::{
    ports::artwork_port::ArtworkPort,
    ports::audio_port::AudioPort,
    ports::settings_port::SettingsPort,
    usecases::{library_usecase::LibraryUseCase, player_usecase::PlayerUseCase},
};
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
    let covers_dir = data_dir.join("covers");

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
    let library = Arc::new(LibraryUseCase::new(scanner, repository, importer, covers_dir.clone()));

    let artwork_provider: Arc<dyn ArtworkPort> = Arc::new(LocalArtworkProvider::new(covers_dir));
    let artwork = ArtworkCache::new(artwork_provider);

    let settings: Arc<dyn SettingsPort> = Arc::new(FileSettings::new(data_dir.join("settings.json")));

    let library_root = dirs::audio_dir()
        .unwrap_or_else(|| music_dir.clone())
        .join("MusicPlayer");

    // Source distante optionnelle : présente uniquement si la feature `youtube` est activée.
    #[cfg(feature = "youtube")]
    let remote: Option<std::sync::Arc<dyn application::ports::remote_source_port::RemoteSourcePort>> =
        Some(std::sync::Arc::new(infrastructure::remote::yt_music::YtMusicSource::new()));
    #[cfg(not(feature = "youtube"))]
    let remote: Option<std::sync::Arc<dyn application::ports::remote_source_port::RemoteSourcePort>> =
        None;

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([960.0, 620.0])
            .with_min_inner_size([600.0, 400.0])
            .with_icon(Arc::new(app_icon()))
            .with_title("Music Player"),
        ..Default::default()
    };

    eframe::run_native(
        "Music Player",
        options,
        Box::new(move |cc| -> Box<dyn eframe::App> {
            presentation::theme::apply(&cc.egui_ctx);
            Box::new(MusicPlayerApp::new(player, library, artwork, settings, music_dir, library_root, remote))
        }),
    )
}

/// Génère l'icône de l'application (mark vinyle) en RGBA, sans dépendance.
/// Rendu à 256×256 en bords nets : l'OS la réduit lui-même en lissant.
fn app_icon() -> egui::IconData {
    const N: u32 = 256;
    let c = N as f32 / 2.0;
    let r_disc = N as f32 * 0.487;
    let r_label = N as f32 * 0.20;
    let r_hole = N as f32 * 0.022;
    let t = N as f32;
    // Triangle « play » pointant à droite, centré dans le label.
    let tri = [
        (c - 0.07 * t, c - 0.095 * t),
        (c - 0.07 * t, c + 0.095 * t),
        (c + 0.105 * t, c),
    ];
    let mut rgba = Vec::with_capacity((N * N * 4) as usize);
    for y in 0..N {
        for x in 0..N {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let d = ((px - c).powi(2) + (py - c).powi(2)).sqrt();
            let pixel: [u8; 4] = if d > r_disc {
                [0, 0, 0, 0]
            } else if d < r_hole {
                [12, 12, 12, 255]
            } else if in_triangle((px, py), &tri) {
                [255, 255, 255, 255]
            } else if d < r_label {
                [29, 185, 84, 255]
            } else {
                [22, 22, 22, 255]
            };
            rgba.extend_from_slice(&pixel);
        }
    }
    egui::IconData { rgba, width: N, height: N }
}

/// Test d'appartenance d'un point à un triangle (par signe des produits vectoriels).
fn in_triangle(p: (f32, f32), t: &[(f32, f32); 3]) -> bool {
    let sign = |a: (f32, f32), b: (f32, f32), c: (f32, f32)| {
        (a.0 - c.0) * (b.1 - c.1) - (b.0 - c.0) * (a.1 - c.1)
    };
    let d1 = sign(p, t[0], t[1]);
    let d2 = sign(p, t[1], t[2]);
    let d3 = sign(p, t[2], t[0]);
    let has_neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let has_pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(has_neg && has_pos)
}
