//! Tauri shell: exposes the application use cases to the Svelte UI.
//!
//! The UI is a thin client: every action goes through a command below and the
//! backend pushes the player state to the UI with the `player://state` event.

mod commands;
mod dto;
mod null_audio;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use application::ports::audio_port::AudioPort;
use application::usecases::{library_usecase::LibraryUseCase, player_usecase::PlayerUseCase};
use domain::repositories::track_repository::TrackRepository;
use infrastructure::{
    audio::rodio_player::RodioPlayer, local::file_scanner::LocalFileScanner,
    persistence::in_memory_repository::InMemoryTrackRepository,
};
use tauri::{Emitter, Manager};

use crate::dto::PlayerStateDto;

pub const STATE_EVENT: &str = "player://state";

pub struct AppState {
    pub player: Mutex<PlayerUseCase>,
    pub library: Arc<LibraryUseCase>,
    pub default_dir: PathBuf,
}

impl AppState {
    pub fn snapshot(&self) -> PlayerStateDto {
        PlayerStateDto::from_player(&self.player.lock().unwrap())
    }
}

fn default_music_dir() -> PathBuf {
    #[cfg(target_os = "android")]
    {
        PathBuf::from("/storage/emulated/0/Music")
    }
    #[cfg(not(target_os = "android"))]
    {
        dirs::audio_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."))
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = env_logger::try_init();

    let repository: Arc<RwLock<dyn TrackRepository>> =
        Arc::new(RwLock::new(InMemoryTrackRepository::new()));
    let scanner = Arc::new(LocalFileScanner::new());

    // `_stream` must stay alive as long as audio plays: it lives on this
    // stack frame, which only returns when the app exits.
    let (audio, _stream): (Arc<dyn AudioPort>, _) = match RodioPlayer::new() {
        Ok((player, stream)) => (Arc::new(player), Some(stream)),
        Err(e) => {
            log::error!("Audio indisponible : {e}");
            (Arc::new(null_audio::NullAudio), None)
        }
    };

    let state = AppState {
        player: Mutex::new(PlayerUseCase::new(audio, repository.clone())),
        library: Arc::new(LibraryUseCase::new(scanner, repository)),
        default_dir: default_music_dir(),
    };

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(state)
        .setup(|app| {
            spawn_ticker(app.handle().clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::library_default_dir,
            commands::library_scan,
            commands::library_tracks,
            commands::track_artwork,
            commands::player_state,
            commands::player_play_queue,
            commands::player_toggle,
            commands::player_next,
            commands::player_previous,
            commands::player_seek,
            commands::player_set_volume,
            commands::player_toggle_shuffle,
            commands::player_cycle_repeat,
        ])
        .run(tauri::generate_context!())
        .expect("erreur au lancement de l'application");
}

/// Background loop: syncs the playback position, chains tracks at the end
/// and pushes the state to the UI whenever it changes.
fn spawn_ticker(handle: tauri::AppHandle) {
    std::thread::spawn(move || {
        let mut last: Option<PlayerStateDto> = None;
        loop {
            let snapshot = {
                let state = handle.state::<AppState>();
                let mut player = state.player.lock().unwrap();
                player.tick();
                PlayerStateDto::from_player(&player)
            };
            if last.as_ref() != Some(&snapshot) {
                let _ = handle.emit(STATE_EVENT, &snapshot);
                last = Some(snapshot.clone());
            }
            let delay = if snapshot.status == dto::Status::Playing {
                250
            } else {
                500
            };
            std::thread::sleep(Duration::from_millis(delay));
        }
    });
}
