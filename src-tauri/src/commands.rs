//! Commands invoked from the UI. Mutating player commands return the fresh
//! state so the UI updates immediately, without waiting for the next tick.

use std::path::PathBuf;
use std::time::Duration;

use base64::Engine;
use domain::entities::track::TrackId;
use domain::errors::DomainError;
use tauri::State;

use crate::dto::{PlayerStateDto, TrackDto};
use crate::AppState;

type CmdResult<T> = Result<T, String>;

fn err(e: DomainError) -> String {
    e.to_string()
}

fn parse_id(id: &str) -> CmdResult<TrackId> {
    uuid::Uuid::parse_str(id)
        .map(TrackId)
        .map_err(|_| format!("identifiant invalide : {id}"))
}

// ── Library ─────────────────────────────────────────────────────────────────

#[tauri::command]
pub fn library_default_dir(state: State<'_, AppState>) -> String {
    state.default_dir.to_string_lossy().into_owned()
}

/// Scans a folder (off the main thread) and returns the number of tracks.
#[tauri::command]
pub async fn library_scan(state: State<'_, AppState>, dir: String) -> CmdResult<usize> {
    let library = state.library.clone();
    tauri::async_runtime::spawn_blocking(move || library.scan_and_index(&PathBuf::from(dir)))
        .await
        .map_err(|e| e.to_string())?
        .map_err(err)
}

#[tauri::command]
pub fn library_tracks(state: State<'_, AppState>) -> CmdResult<Vec<TrackDto>> {
    let tracks = state.library.get_all_tracks().map_err(err)?;
    Ok(tracks.into_iter().map(TrackDto::from).collect())
}

/// Artwork as a `data:` URL, or `null` when the track has none.
#[tauri::command]
pub async fn track_artwork(state: State<'_, AppState>, id: String) -> CmdResult<Option<String>> {
    let id = parse_id(&id)?;
    let library = state.library.clone();
    let art = tauri::async_runtime::spawn_blocking(move || library.artwork(&id))
        .await
        .map_err(|e| e.to_string())?
        .map_err(err)?;
    Ok(art.map(|a| {
        format!(
            "data:{};base64,{}",
            a.mime_type,
            base64::engine::general_purpose::STANDARD.encode(a.data)
        )
    }))
}

// ── Player ──────────────────────────────────────────────────────────────────

#[tauri::command]
pub fn player_state(state: State<'_, AppState>) -> PlayerStateDto {
    state.snapshot()
}

/// Replaces the queue with `ids` and plays the track at `index`.
#[tauri::command]
pub fn player_play_queue(
    state: State<'_, AppState>,
    ids: Vec<String>,
    index: usize,
) -> CmdResult<PlayerStateDto> {
    let ids = ids.iter().map(|i| parse_id(i)).collect::<CmdResult<Vec<_>>>()?;
    state.player.lock().unwrap().play_queue(ids, index).map_err(err)?;
    Ok(state.snapshot())
}

#[tauri::command]
pub fn player_toggle(state: State<'_, AppState>) -> CmdResult<PlayerStateDto> {
    state.player.lock().unwrap().toggle_play_pause().map_err(err)?;
    Ok(state.snapshot())
}

#[tauri::command]
pub fn player_next(state: State<'_, AppState>) -> CmdResult<PlayerStateDto> {
    state.player.lock().unwrap().skip_to_next().map_err(err)?;
    Ok(state.snapshot())
}

#[tauri::command]
pub fn player_previous(state: State<'_, AppState>) -> CmdResult<PlayerStateDto> {
    state.player.lock().unwrap().previous().map_err(err)?;
    Ok(state.snapshot())
}

#[tauri::command]
pub fn player_seek(state: State<'_, AppState>, seconds: f64) -> CmdResult<PlayerStateDto> {
    let pos = Duration::from_secs_f64(seconds.max(0.0));
    state.player.lock().unwrap().seek(pos).map_err(err)?;
    Ok(state.snapshot())
}

#[tauri::command]
pub fn player_set_volume(state: State<'_, AppState>, volume: f32) -> CmdResult<PlayerStateDto> {
    state.player.lock().unwrap().set_volume(volume).map_err(err)?;
    Ok(state.snapshot())
}

#[tauri::command]
pub fn player_toggle_shuffle(state: State<'_, AppState>) -> PlayerStateDto {
    state.player.lock().unwrap().toggle_shuffle();
    state.snapshot()
}

#[tauri::command]
pub fn player_cycle_repeat(state: State<'_, AppState>) -> PlayerStateDto {
    state.player.lock().unwrap().cycle_repeat();
    state.snapshot()
}
