//! listeningUnicorns: Rune interface over the clean-architecture core
//! (`domain`, `application`, `infrastructure`).

pub mod album_artists;
mod cast;
pub mod folder_tree;
pub mod folders;
mod icons;
mod null_audio;
pub mod platform;
mod playlists;
mod resume;
mod session;
pub mod state;
pub mod ui;
pub mod update;

#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use application::cast::SwitchableAudio;
use application::layered_repository::{LayeredRepository, RemoteTracks};
use application::ports::audio_port::AudioPort;
use application::usecases::{
    download_usecase::DownloadUseCase, library_usecase::LibraryUseCase,
    player_usecase::PlayerUseCase,
};
use domain::repositories::track_repository::TrackRepository;
use infrastructure::{
    audio::rodio_player::RodioPlayer, local::file_scanner::LocalFileScanner,
    persistence::in_memory_repository::InMemoryTrackRepository, remote::stream_cache::StreamCache,
};
use rune::{App, AppSpec};

fn default_music_dir() -> PathBuf {
    if cfg!(target_os = "android") {
        return PathBuf::from("/storage/emulated/0/Music");
    }
    dirs::audio_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Ceiling of the files of the titles played from a server.
const STREAM_CACHE_BYTES: u64 = 500 * 1024 * 1024;

/// Where the titles played from a server are kept: the app's cache folder
/// (a temporary one under test, never the user's).
fn stream_cache_dir() -> PathBuf {
    if cfg!(test) {
        return std::env::temp_dir().join(format!("lu-stream-{}", std::process::id()));
    }
    dirs::cache_dir()
        .or_else(dirs::config_dir)
        .unwrap_or_else(std::env::temp_dir)
        .join("listening-unicorns")
        .join("stream")
}

/// Builds the services (audio, library) the UI talks to.
pub fn install_services() {
    let repository: Arc<RwLock<dyn TrackRepository>> =
        Arc::new(RwLock::new(InMemoryTrackRepository::new()));
    let remote_tracks: RemoteTracks = Arc::default();
    let stream_cache = StreamCache::new(stream_cache_dir(), STREAM_CACHE_BYTES);
    let scanner = Arc::new(LocalFileScanner::new());
    // An audio backend that cannot start (no device, or a platform where the
    // backend panics) must not take the UI down: fall back to silence.
    let audio: Arc<dyn AudioPort> =
        match std::panic::catch_unwind(RodioPlayer::new).unwrap_or_else(|_| {
            Err(domain::errors::DomainError::Audio(
                "initialisation audio impossible".into(),
            ))
        }) {
            Ok((player, stream)) => {
                // The output stream must outlive the app; it is never dropped.
                std::mem::forget(stream);
                Arc::new(player.with_stream_cache(stream_cache.clone()))
            }
            Err(e) => {
                eprintln!("Audio indisponible : {e}");
                Arc::new(null_audio::NullAudio)
            }
        };
    // Casting swaps the output under the player (see `cast`).
    let audio = Arc::new(SwitchableAudio::new(audio));
    // The player also finds the servers' titles; the library sees files only.
    let layered: Arc<RwLock<dyn TrackRepository>> = Arc::new(RwLock::new(LayeredRepository::new(
        repository.clone(),
        remote_tracks.clone(),
    )));
    let mut player = PlayerUseCase::new(audio.clone(), layered);
    player.set_resolver(stream_cache.clone());
    state::install(state::Services {
        player: Mutex::new(player),
        audio,
        repository: repository.clone(),
        library: Arc::new(LibraryUseCase::new(scanner, repository)),
        downloads: Arc::new(DownloadUseCase::new(Arc::new(state::download_event))),
        default_dir: default_music_dir(),
        remote_tracks,
        stream_cache,
        remote_covers: Arc::default(),
    });
}

pub fn spec() -> AppSpec<state::App> {
    AppSpec {
        min_size: Some((340.0, 560.0)),
        setup: Some(state::setup),
        poll: Some(state::poll),
        on_key: Some(ui::on_key),
        scenes: &[
            ("tracks", |s| state::demo_scene(s)),
            ("albums", |s| {
                state::demo_scene(s);
                s.view = state::View::Albums;
            }),
            ("album", |s| {
                state::demo_scene(s);
                s.view = state::View::Album(0);
                s.history = vec![state::View::Albums];
            }),
            ("artists", |s| {
                state::demo_scene(s);
                s.view = state::View::Artists;
            }),
            ("playing", |s| {
                state::demo_scene(s);
                s.now_playing = true;
            }),
            ("queue", |s| {
                state::demo_scene(s);
                s.now_playing = true;
                s.show_queue = true;
            }),
            ("settings", |s| {
                state::demo_scene(s);
                s.view = state::View::Settings;
            }),
            ("downloads", |s| {
                state::demo_scene(s);
                s.demo_downloads();
            }),
            ("sources", |s| {
                state::demo_scene(s);
                s.view = state::View::Settings;
                s.demo_sources();
            }),
            ("browse", |s| {
                state::demo_scene(s);
                s.demo_browse();
            }),
            ("update", |s| {
                state::demo_scene(s);
                s.update = update::UpdateState::Available(update::Release {
                    version: "0.3.0".into(),
                    notes: String::new(),
                    page_url: String::new(),
                    asset_url: None,
                    sha256: None,
                });
            }),
            ("folders", |s| {
                state::demo_scene(s);
                s.view = state::View::Settings;
                // Shows the artist folders of the demo library.
                s.open_browser();
                if let Some(b) = &mut s.browser
                    && let Some(parent) = b.path.parent()
                {
                    b.enter(parent.to_path_buf());
                }
            }),
            ("album-artist", |s| {
                state::demo_scene(s);
                s.go(state::View::Album(0));
                s.open_album_artist_sheet(0);
            }),
            ("playlists", |s| {
                state::demo_scene(s);
                s.demo_playlists();
                s.go(state::View::Playlists);
            }),
            ("playlist", |s| {
                state::demo_scene(s);
                if let Some(id) = s.demo_playlists() {
                    s.go(state::View::Playlists);
                    s.go(state::View::Playlist(id));
                    s.open_track_menu(vec![0], Some((s.playlists.all()[0].id.clone(), 1)));
                }
            }),
            ("cast", |s| {
                state::demo_scene(s);
                s.demo_cast();
            }),
            ("pair", |s| {
                state::demo_scene(s);
                s.demo_pair();
            }),
            ("access", |s| {
                s.demo = true;
                s.loaded = true;
                s.access = platform::Access::Denied;
            }),
            ("empty", |s| {
                s.demo = true;
                s.loaded = true;
            }),
        ],
        ..AppSpec::new(
            "listeningUnicorns",
            (1120.0, 760.0),
            state::App::new,
            ui::view,
        )
    }
}

pub fn start() {
    install_services();
    // Rune ends the process once the app has quit: nothing after `run`
    // runs, so the cast is stopped from its last step.
    rune::fast_exit(stop_cast_on_exit);
    App::new(spec()).media_keys().run();
}

/// The window is closed: a cast in progress stops (1 s at most).
fn stop_cast_on_exit() {
    cast::stop_on_exit(std::time::Duration::from_secs(1));
}

// Equivalent of `rune::android_main!(start)`, which also hands the JavaVM to
// `ndk-context`: cpal (audio) reads it to query Android's AudioTrack.
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub unsafe extern "system" fn JNI_OnLoad(
    vm: *mut std::ffi::c_void,
    _reserved: *mut std::ffi::c_void,
) -> i32 {
    if !vm.is_null() {
        // SAFETY: ART passes a valid JavaVM* to JNI_OnLoad; it lives as long
        // as the process. cpal only needs the VM, not an Android Context.
        unsafe { ndk_context::initialize_android_context(vm, std::ptr::null_mut()) };
    }
    // SAFETY: same JavaVM* as above, forwarded unchanged.
    unsafe { rune::__android::jni_on_load(vm, start) }
}
