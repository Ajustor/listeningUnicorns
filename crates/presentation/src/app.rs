use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use eframe::egui::{self, Margin};
use application::usecases::library_usecase::LibraryUseCase;
use application::usecases::player_usecase::PlayerUseCase;
use domain::entities::player_state::PlaybackStatus;
use domain::entities::track::{Track, TrackId};

use crate::action::{Action, View};
use crate::artwork::ArtworkCache;
use crate::theme;
use crate::views::{library, now_playing};
use crate::widgets::{player_bar, sidebar};

pub struct MusicPlayerApp {
    player: Arc<RwLock<PlayerUseCase>>,
    library: Arc<LibraryUseCase>,
    artwork: ArtworkCache,
    tracks: Vec<Track>,
    search_query: String,
    music_dir: String,
    library_root: PathBuf,
    scan_status: String,
    view: View,
    last_tick: std::time::Instant,
}

impl MusicPlayerApp {
    pub fn new(
        player: Arc<RwLock<PlayerUseCase>>,
        library: Arc<LibraryUseCase>,
        artwork: ArtworkCache,
        default_music_dir: PathBuf,
        library_root: PathBuf,
    ) -> Self {
        let mut app = Self {
            player,
            library,
            artwork,
            tracks: Vec::new(),
            search_query: String::new(),
            music_dir: default_music_dir.to_string_lossy().to_string(),
            library_root,
            scan_status: String::new(),
            view: View::Library,
            last_tick: std::time::Instant::now(),
        };
        app.refresh_tracks();
        if app.tracks.is_empty() && default_music_dir.exists() {
            app.do_scan();
        }
        app
    }

    fn do_scan(&mut self) {
        let path = PathBuf::from(&self.music_dir);
        match self.library.scan_and_index(&path) {
            Ok(n) => self.scan_status = format!("{n} pistes"),
            Err(e) => self.scan_status = format!("Erreur : {e}"),
        }
        self.refresh_tracks();
    }

    fn refresh_tracks(&mut self) {
        self.tracks = if self.search_query.is_empty() {
            self.library.get_all_tracks().unwrap_or_default()
        } else {
            self.library.search(&self.search_query).unwrap_or_default()
        };
        let ids: Vec<TrackId> = self.tracks.iter().map(|t| t.id.clone()).collect();
        self.player.write().unwrap().set_queue_preserving_current(ids);
    }

    fn track_by_id(&self, id: &TrackId) -> Option<&Track> {
        self.tracks.iter().find(|t| &t.id == id)
    }

    fn apply(&mut self, action: Action) {
        match action {
            Action::PlayIndex(i) => {
                let _ = self.player.write().unwrap().play_queue_at(i);
            }
            Action::TogglePlay => {
                let _ = self.player.write().unwrap().toggle_play_pause();
            }
            Action::Next => {
                let _ = self.player.write().unwrap().skip_to_next();
            }
            Action::Prev => {
                let _ = self.player.write().unwrap().previous();
            }
            Action::Seek(p) => {
                let _ = self.player.write().unwrap().seek(p);
            }
            Action::SetVolume(v) => {
                let _ = self.player.write().unwrap().set_volume(v);
            }
            Action::ToggleShuffle => self.player.write().unwrap().toggle_shuffle(),
            Action::CycleRepeat => self.player.write().unwrap().cycle_repeat(),
            Action::Show(v) => self.view = v,
            Action::PickFolderAndScan => {
                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    self.music_dir = dir.to_string_lossy().to_string();
                    self.do_scan();
                }
            }
            Action::PickFilesAndAdd => {
                if let Some(files) = rfd::FileDialog::new()
                    .add_filter("Audio", LocalFileScannerExts::ALL)
                    .pick_files()
                {
                    match self.library.add_paths(&files) {
                        Ok(n) => self.scan_status = format!("+{n} pistes ajoutées"),
                        Err(e) => self.scan_status = format!("Erreur : {e}"),
                    }
                    self.refresh_tracks();
                }
            }
            Action::PickFolderAndImportCopy => {
                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    match self.library.import_into_library(&[dir], &self.library_root) {
                        Ok(n) => self.scan_status = format!("{n} pistes importées"),
                        Err(e) => self.scan_status = format!("Erreur : {e}"),
                    }
                    self.refresh_tracks();
                }
            }
            Action::PickPlaylist => {
                if let Some(file) = rfd::FileDialog::new()
                    .add_filter("Playlist", &["m3u", "m3u8", "pls"])
                    .pick_file()
                {
                    match self.library.import_playlist(&file) {
                        Ok((ids, not_found)) => {
                            self.scan_status = if not_found > 0 {
                                format!("{} pistes (playlist), {} introuvables", ids.len(), not_found)
                            } else {
                                format!("{} pistes (playlist)", ids.len())
                            };
                            self.refresh_tracks();
                            let _ = self.player.write().unwrap().play_ids(ids);
                            self.view = View::NowPlaying;
                        }
                        Err(e) => self.scan_status = format!("Erreur : {e}"),
                    }
                }
            }
        }
    }
}

/// Liste d'extensions audio pour le filtre de dialogue (miroir du scanner).
struct LocalFileScannerExts;
impl LocalFileScannerExts {
    const ALL: &'static [&'static str] =
        &["mp3", "flac", "ogg", "wav", "m4a", "aac", "opus", "wma", "ape", "mpc"];
}

impl eframe::App for MusicPlayerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.last_tick.elapsed() > Duration::from_millis(250) {
            self.player.write().unwrap().tick();
            self.last_tick = std::time::Instant::now();
        }

        // Snapshot de l'état du player
        let (status, current_id, position, total_dur, volume, shuffle, repeat) = {
            let p = self.player.read().unwrap();
            let s = p.get_state();
            (s.status, s.current_track_id.clone(), s.position, s.duration, s.volume, s.shuffle, s.repeat)
        };

        // Pochette + titres de la piste courante
        let current_track = current_id.as_ref().and_then(|id| self.track_by_id(id)).cloned();
        let cover = current_track.as_ref().and_then(|t| self.artwork.texture(ctx, t));

        let mut actions: Vec<Action> = Vec::new();

        // Sidebar
        egui::SidePanel::left("sidebar")
            .resizable(false)
            .exact_width(210.0)
            .frame(egui::Frame::none().fill(theme::BG_SIDEBAR).inner_margin(Margin::same(12.0)))
            .show(ctx, |ui| {
                sidebar::show(ui, self.view, &self.scan_status, &mut actions);
            });

        // Barre de lecture (bas)
        let bar_state = player_bar::PlayerBarState {
            status,
            title: current_track
                .as_ref()
                .map(|t| (t.title.clone(), format!("{} — {}", t.artist, t.album))),
            cover: cover.clone(),
            position,
            duration: total_dur,
            volume,
            shuffle,
            repeat,
        };
        egui::TopBottomPanel::bottom("player_bar")
            .frame(egui::Frame::none().fill(theme::BG_PANEL).inner_margin(Margin {
                left: 16.0,
                right: 16.0,
                top: 8.0,
                bottom: 8.0,
            }))
            .min_height(96.0)
            .show(ctx, |ui| {
                player_bar::show(ui, &bar_state, &mut actions);
            });

        // Vue centrale
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(theme::BG_APP).inner_margin(Margin::same(12.0)))
            .show(ctx, |ui| match self.view {
                View::Library => {
                    let changed = library::show(
                        ui,
                        &self.tracks,
                        current_id.as_ref(),
                        &mut self.search_query,
                        &mut self.artwork,
                        &mut actions,
                    );
                    if changed {
                        self.refresh_tracks();
                    }
                }
                View::NowPlaying => {
                    let np = now_playing::NowPlaying {
                        status,
                        title: current_track
                            .as_ref()
                            .map(|t| (t.title.clone(), t.artist.clone(), t.album.clone())),
                        cover: cover.clone(),
                        position,
                        duration: total_dur,
                    };
                    now_playing::show(ui, &np, &mut actions);
                }
            });

        // Application des actions (après rendu)
        for action in actions {
            self.apply(action);
        }

        if status == PlaybackStatus::Playing && self.view == View::Library {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }
}
