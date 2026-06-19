use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, RwLock};
use std::thread;
use std::time::Duration;

use eframe::egui::{self, Margin};
use application::ports::remote_source_port::{RemoteSourcePort, RemoteTrack};
use application::ports::settings_port::SettingsPort;
use application::usecases::library_usecase::LibraryUseCase;
use application::usecases::player_usecase::PlayerUseCase;
use domain::entities::album::Album;
use domain::entities::player_state::PlaybackStatus;
use domain::entities::track::{Track, TrackId, TrackSource};

use domain::entities::track::TrackOverride;

use crate::action::{Action, LibraryMode, View};
use crate::artwork::ArtworkCache;
use crate::media_controls::{MediaAction, MediaBridge};
use crate::theme;
use crate::views::{library, now_playing, youtube};
use crate::widgets::{player_bar, sidebar, turntable};

/// Message d'une tâche YouTube (recherche/téléchargement) exécutée en thread de fond.
enum YtTaskMsg {
    Results(Vec<RemoteTrack>),
    Play {
        path: std::path::PathBuf,
        track: RemoteTrack,
    },
    Error(String),
}

/// Résultat d'une tâche de bibliothèque exécutée en thread de fond.
struct TaskMsg {
    status: String,
    /// Ids à lire (import playlist) ; `None` pour les scans/imports simples.
    play: Option<Vec<TrackId>>,
}

/// État du formulaire d'édition de métadonnées (clic droit → « Modifier… »).
struct EditState {
    title: String,
    artist: String,
    album: String,
    track_number: String,
    year: String,
    genre: String,
    /// 1 piste, ou toutes les pistes d'un album.
    ids: Vec<TrackId>,
    heading: String,
}

/// Confirmation de suppression durable (clic droit → « Supprimer »).
struct ConfirmDelete {
    ids: Vec<TrackId>,
    label: String,
}

/// `None` si la chaîne (après trim) est vide, `Some(valeur)` sinon.
fn non_empty(s: String) -> Option<String> {
    let s = s.trim();
    if s.is_empty() {
        None
    } else {
        Some(s.to_string())
    }
}

pub struct MusicPlayerApp {
    player: Arc<RwLock<PlayerUseCase>>,
    library: Arc<LibraryUseCase>,
    artwork: ArtworkCache,
    settings: Arc<dyn SettingsPort>,
    tracks: Vec<Track>,
    library_mode: LibraryMode,
    selected_album: Option<String>,
    albums: Vec<Album>,
    search_query: String,
    music_dir: String,
    library_root: PathBuf,
    scan_status: String,
    view: View,
    last_tick: std::time::Instant,
    turntable_angle: f32,
    task_rx: Option<Receiver<TaskMsg>>,
    busy: bool,
    editing: Option<EditState>,
    /// Boîte de confirmation de suppression durable (`None` = aucune en attente).
    confirm_delete: Option<ConfirmDelete>,
    /// Contrôles média OS (touches multimédia + overlay Windows). `None` tant que la
    /// 1ʳᵉ frame n'a pas fourni le HWND, ou si l'OS refuse / sur Android.
    media: Option<MediaBridge>,
    /// `true` une fois la création du `MediaBridge` tentée (ne réessaie pas à chaque frame).
    media_init_done: bool,
    /// Dernier `(piste, statut)` publié vers l'overlay OS — pour ne pousser qu'au changement.
    last_published: (Option<TrackId>, PlaybackStatus),
    /// Source distante optionnelle (YouTube Music…). `None` => entrée masquée.
    remote: Option<Arc<dyn RemoteSourcePort>>,
    /// Requête courante du champ de recherche YouTube.
    yt_query: String,
    /// Derniers résultats de recherche YouTube.
    yt_results: Vec<RemoteTrack>,
    /// Une tâche YouTube (recherche/téléchargement) est en cours.
    yt_busy: bool,
    /// Canal de réception du résultat de la tâche YouTube en cours.
    yt_rx: Option<Receiver<YtTaskMsg>>,
    /// Piste distante en cours de lecture (hors bibliothèque) — pour l'afficher dans la barre/Now Playing.
    now_playing_remote: Option<Track>,
}

impl MusicPlayerApp {
    pub fn new(
        player: Arc<RwLock<PlayerUseCase>>,
        library: Arc<LibraryUseCase>,
        artwork: ArtworkCache,
        settings: Arc<dyn SettingsPort>,
        default_music_dir: PathBuf,
        library_root: PathBuf,
        remote: Option<Arc<dyn RemoteSourcePort>>,
    ) -> Self {
        let mut app = Self {
            player,
            library,
            artwork,
            settings,
            tracks: Vec::new(),
            library_mode: LibraryMode::Albums,
            selected_album: None,
            albums: Vec::new(),
            search_query: String::new(),
            music_dir: default_music_dir.to_string_lossy().to_string(),
            library_root,
            scan_status: String::new(),
            view: View::Library,
            last_tick: std::time::Instant::now(),
            turntable_angle: 0.0,
            task_rx: None,
            busy: false,
            editing: None,
            confirm_delete: None,
            media: None,
            media_init_done: false,
            last_published: (None, PlaybackStatus::Stopped),
            remote,
            yt_query: String::new(),
            yt_results: Vec::new(),
            yt_busy: false,
            yt_rx: None,
            now_playing_remote: None,
        };
        app.refresh_tracks();
        if let Some(v) = app.settings.load_volume() {
            let _ = app.player.write().unwrap().set_volume(v);
        }
        if app.tracks.is_empty() && default_music_dir.exists() {
            let dir = default_music_dir.clone();
            app.spawn_job("Analyse du dossier par défaut…", move |lib| {
                let status = match lib.scan_and_index(&dir) {
                    Ok(n) => format!("{n} pistes"),
                    Err(e) => format!("Erreur : {e}"),
                };
                TaskMsg { status, play: None }
            });
        }
        app
    }

    /// Lance une opération de bibliothèque en thread de fond. Ignorée si une tâche tourne déjà.
    fn spawn_job(
        &mut self,
        label: &str,
        f: impl FnOnce(Arc<LibraryUseCase>) -> TaskMsg + Send + 'static,
    ) {
        if self.busy {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let lib = self.library.clone();
        self.task_rx = Some(rx);
        self.busy = true;
        self.scan_status = label.to_string();
        thread::spawn(move || {
            // Une panique du worker (ex. fichier illisible) ne doit pas laisser l'UI bloquée
            // sur « Analyse en cours… » : on la convertit en statut d'erreur visible.
            let msg = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(lib)))
                .unwrap_or_else(|_| TaskMsg {
                    status: "Erreur : analyse interrompue".to_string(),
                    play: None,
                });
            let _ = tx.send(msg);
        });
    }

    /// Lance une recherche YouTube en thread de fond. Ignorée si pas de source ou tâche en cours.
    fn spawn_yt_search(&mut self, query: String) {
        let Some(remote) = self.remote.clone() else {
            return;
        };
        if self.yt_busy {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.yt_rx = Some(rx);
        self.yt_busy = true;
        self.scan_status = "Recherche…".to_string();
        thread::spawn(move || {
            let msg = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                match remote.search(&query) {
                    Ok(v) => YtTaskMsg::Results(v),
                    Err(e) => YtTaskMsg::Error(e.to_string()),
                }
            }))
            .unwrap_or_else(|_| YtTaskMsg::Error("recherche interrompue".to_string()));
            let _ = tx.send(msg);
        });
    }

    /// Télécharge puis joue une piste distante en thread de fond. Ignorée si tâche en cours.
    fn spawn_yt_play(&mut self, track: RemoteTrack) {
        let Some(remote) = self.remote.clone() else {
            return;
        };
        if self.yt_busy {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.yt_rx = Some(rx);
        self.yt_busy = true;
        self.scan_status = "Téléchargement…".to_string();
        let cache = std::env::temp_dir().join("music-player-yt");
        thread::spawn(move || {
            let msg = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if let Err(e) = std::fs::create_dir_all(&cache) {
                    return YtTaskMsg::Error(e.to_string());
                }
                match remote.fetch_audio(&track.url, &cache) {
                    Ok(path) => YtTaskMsg::Play { path, track },
                    Err(e) => YtTaskMsg::Error(e.to_string()),
                }
            }))
            .unwrap_or_else(|_| YtTaskMsg::Error("téléchargement interrompu".to_string()));
            let _ = tx.send(msg);
        });
    }

    fn refresh_tracks(&mut self) {
        self.tracks = if self.search_query.is_empty() {
            self.library.get_all_tracks().unwrap_or_default()
        } else {
            self.library.search(&self.search_query).unwrap_or_default()
        };
        let ids: Vec<TrackId> = self.tracks.iter().map(|t| t.id.clone()).collect();
        self.player.write().unwrap().set_queue_preserving_current(ids);
        self.albums = self.library.albums().unwrap_or_default();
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
                if let Err(e) = self.player.write().unwrap().seek(p) {
                    self.scan_status = format!("Déplacement impossible : {e}");
                }
            }
            Action::SetVolume(v) => {
                let _ = self.player.write().unwrap().set_volume(v);
                self.settings.save_volume(v);
            }
            Action::ToggleShuffle => self.player.write().unwrap().toggle_shuffle(),
            Action::CycleRepeat => self.player.write().unwrap().cycle_repeat(),
            Action::Show(v) => self.view = v,
            Action::PickFolderAndScan => {
                if let Some(dir) = crate::dialogs::pick_folder() {
                    self.music_dir = dir.to_string_lossy().to_string();
                    self.spawn_job("Analyse en cours…", move |lib| {
                        let status = match lib.scan_and_index(&dir) {
                            Ok(n) => format!("{n} pistes"),
                            Err(e) => format!("Erreur : {e}"),
                        };
                        TaskMsg { status, play: None }
                    });
                }
            }
            Action::PickFilesAndAdd => {
                if let Some(files) = crate::dialogs::pick_audio_files() {
                    self.spawn_job("Import en cours…", move |lib| {
                        let status = match lib.add_paths(&files) {
                            Ok(n) => format!("+{n} pistes ajoutées"),
                            Err(e) => format!("Erreur : {e}"),
                        };
                        TaskMsg { status, play: None }
                    });
                }
            }
            Action::PickFolderAndImportCopy => {
                if let Some(dir) = crate::dialogs::pick_folder() {
                    let root = self.library_root.clone();
                    self.spawn_job("Import en cours…", move |lib| {
                        let status = match lib.import_into_library(&[dir], &root) {
                            Ok(n) => format!("{n} pistes importées"),
                            Err(e) => format!("Erreur : {e}"),
                        };
                        TaskMsg { status, play: None }
                    });
                }
            }
            Action::PickFolderAsAlbum => {
                if let Some(dir) = crate::dialogs::pick_folder() {
                    let root = self.library_root.clone();
                    self.spawn_job("Import de l'album…", move |lib| {
                        let status = match lib.import_folder_as_album(&dir, &root) {
                            Ok(n) => format!("Album importé ({n} pistes)"),
                            Err(e) => format!("Erreur : {e}"),
                        };
                        TaskMsg { status, play: None }
                    });
                }
            }
            Action::PickPlaylist => {
                if let Some(file) = crate::dialogs::pick_playlist() {
                    self.spawn_job("Import de la playlist…", move |lib| match lib.import_playlist(&file) {
                        Ok((ids, not_found)) => {
                            let status = if not_found > 0 {
                                format!("{} pistes (playlist), {} introuvables", ids.len(), not_found)
                            } else {
                                format!("{} pistes (playlist)", ids.len())
                            };
                            TaskMsg { status, play: Some(ids) }
                        }
                        Err(e) => TaskMsg { status: format!("Erreur : {e}"), play: None },
                    });
                }
            }
            Action::SetLibraryMode(m) => {
                self.library_mode = m;
                self.selected_album = None;
            }
            Action::OpenAlbum(title) => self.selected_album = Some(title),
            Action::CloseAlbum => self.selected_album = None,
            Action::PlayTracks { ids, index } => {
                let _ = self.player.write().unwrap().play_ids_at(ids, index);
            }
            Action::EditTrack(id) => {
                if let Some(t) = self.track_by_id(&id) {
                    self.editing = Some(EditState {
                        title: t.title.clone(),
                        artist: t.artist.clone(),
                        album: t.album.clone(),
                        track_number: t.track_number.map(|n| n.to_string()).unwrap_or_default(),
                        year: t.year.map(|n| n.to_string()).unwrap_or_default(),
                        genre: t.genre.clone().unwrap_or_default(),
                        ids: vec![id.clone()],
                        heading: "Modifier la piste".into(),
                    });
                }
            }
            Action::EditAlbum(title) => {
                if let Some(al) = self.albums.iter().find(|a| a.title == title) {
                    let ids = al.tracks.iter().map(|t| t.id.clone()).collect();
                    self.editing = Some(EditState {
                        title: String::new(),
                        artist: al.artist.clone(),
                        album: al.title.clone(),
                        track_number: String::new(),
                        year: String::new(),
                        genre: String::new(),
                        ids,
                        heading: format!("Modifier l'album : {}", al.title),
                    });
                    // NB : pour un album, « Titre » (piste) est ignoré à l'enregistrement.
                }
            }
            Action::PickAlbumCover(dir) => {
                if let Some(img) = crate::dialogs::pick_image() {
                    match self.library.set_album_cover(&dir, &img) {
                        Ok(()) => {
                            self.artwork.clear();
                            self.scan_status = "Pochette mise à jour".into();
                            self.refresh_tracks();
                        }
                        Err(e) => self.scan_status = format!("Erreur : {e}"),
                    }
                }
            }
            Action::SaveOverride { ids, ov } => {
                let _ = self.library.update_album_info(&ids, ov); // 1 ou N ids
                self.refresh_tracks();
            }
            Action::RequestDelete { ids, label } => {
                self.confirm_delete = Some(ConfirmDelete { ids, label });
            }
            Action::DeleteTracks(ids) => {
                let _ = self.library.delete_tracks(&ids);
                self.refresh_tracks();
                // L'album ouvert peut avoir disparu après suppression de toutes ses pistes.
                if let Some(title) = self.selected_album.clone() {
                    if !self.albums.iter().any(|a| a.title == title) {
                        self.selected_album = None;
                    }
                }
            }
            Action::YtSearch(q) => {
                self.yt_query = q.clone();
                self.spawn_yt_search(q);
            }
            Action::YtPlay(i) => {
                if let Some(rt) = self.yt_results.get(i).cloned() {
                    self.spawn_yt_play(rt);
                }
            }
        }
    }
}

impl eframe::App for MusicPlayerApp {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // Contrôles média OS : créés une seule fois, dès que la fenêtre (HWND) existe.
        if !self.media_init_done {
            self.media = MediaBridge::from_frame(frame);
            self.media_init_done = true;
        }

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

        // (a) Tâche de fond terminée ?
        let recv = self.task_rx.as_ref().map(|rx| rx.try_recv());
        if let Some(result) = recv {
            match result {
                Ok(msg) => {
                    self.task_rx = None;
                    self.busy = false;
                    self.scan_status = msg.status;
                    self.refresh_tracks();
                    if let Some(ids) = msg.play {
                        let _ = self.player.write().unwrap().play_ids(ids);
                        self.view = View::NowPlaying;
                    }
                }
                Err(mpsc::TryRecvError::Empty) => ctx.request_repaint(),
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.task_rx = None;
                    self.busy = false;
                    self.scan_status = "Analyse interrompue (erreur inattendue)".to_string();
                }
            }
        }

        // (a bis) Tâche YouTube (recherche / téléchargement) terminée ?
        let yt_recv = self.yt_rx.as_ref().map(|rx| rx.try_recv());
        if let Some(result) = yt_recv {
            match result {
                Ok(YtTaskMsg::Results(v)) => {
                    self.yt_rx = None;
                    self.yt_results = v;
                    self.yt_busy = false;
                    self.scan_status.clear();
                }
                Ok(YtTaskMsg::Play { path, track }) => {
                    self.yt_rx = None;
                    let mut t = Track::new(
                        track.title.clone(),
                        track.artist.clone(),
                        "YouTube Music",
                        path.clone(),
                    );
                    t.id = TrackId::from_path(&path);
                    t.source = TrackSource::Remote {
                        url: track.url.clone(),
                        provider: "YouTube".into(),
                    };
                    t.duration = Some(track.duration);
                    let _ = self.player.write().unwrap().play_track_direct(t.clone());
                    self.now_playing_remote = Some(t);
                    self.view = View::NowPlaying;
                    self.yt_busy = false;
                    self.scan_status.clear();
                }
                Ok(YtTaskMsg::Error(e)) => {
                    self.yt_rx = None;
                    self.scan_status = format!("Erreur : {e}");
                    self.yt_busy = false;
                }
                Err(mpsc::TryRecvError::Empty) => ctx.request_repaint(),
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.yt_rx = None;
                    self.yt_busy = false;
                    self.scan_status = "Tâche YouTube interrompue (erreur inattendue)".to_string();
                }
            }
        }

        // (b) Rotation fluide de la platine (par frame, gel en pause)
        if status == PlaybackStatus::Playing {
            let dt = ctx.input(|i| i.stable_dt);
            self.turntable_angle = turntable::advance_angle(self.turntable_angle, dt, 33.3);
        }

        // Pochette + titres de la piste courante. Repli sur la piste distante en cours si l'id
        // correspond mais n'est pas dans la bibliothèque locale.
        let current_track = current_id.as_ref().and_then(|id| {
            self.track_by_id(id)
                .cloned()
                .or_else(|| self.now_playing_remote.clone().filter(|t| &t.id == id))
        });
        let cover = current_track.as_ref().and_then(|t| self.artwork.texture(ctx, t));

        let mut actions: Vec<Action> = Vec::new();

        // Navigation : sidebar large sur desktop/tablette, barre compacte en haut sur écran
        // étroit (mobile). screen_rect() est en points (échelle déjà appliquée).
        let narrow = ctx.screen_rect().width() < 600.0;
        if narrow {
            egui::TopBottomPanel::top("topnav")
                .frame(
                    egui::Frame::none()
                        .fill(theme::BG_SIDEBAR)
                        .inner_margin(Margin::symmetric(10.0, 8.0)),
                )
                .show(ctx, |ui| {
                    sidebar::show_compact(
                        ui,
                        self.view,
                        &self.scan_status,
                        self.busy,
                        self.remote.is_some(),
                        &mut actions,
                    );
                });
        } else {
            egui::SidePanel::left("sidebar")
                .resizable(false)
                .exact_width(210.0)
                .frame(egui::Frame::none().fill(theme::BG_SIDEBAR).inner_margin(Margin::same(12.0)))
                .show(ctx, |ui| {
                    sidebar::show(
                        ui,
                        self.view,
                        &self.scan_status,
                        self.busy,
                        self.remote.is_some(),
                        &mut actions,
                    );
                });
        }

        // Barre de lecture (bas) — masquée en vue « En lecture » : le grand lecteur (disque)
        // a ses propres contrôles + volume, le mini-lecteur du bas ferait doublon.
        if self.view != View::NowPlaying {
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
        }

        // Vue centrale
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(theme::BG_APP).inner_margin(Margin::same(12.0)))
            .show(ctx, |ui| match self.view {
                View::Library => {
                    let changed = library::show(
                        ui,
                        self.library_mode,
                        self.selected_album.as_deref(),
                        &self.tracks,
                        &self.albums,
                        current_id.as_ref(),
                        &mut self.search_query,
                        &mut self.artwork,
                        &mut actions,
                    );
                    if changed && self.library_mode == LibraryMode::Tracks {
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
                        angle: self.turntable_angle,
                        volume,
                    };
                    now_playing::show(ui, &np, &mut actions);
                }
                View::YouTube => {
                    youtube::show(
                        ui,
                        &mut self.yt_query,
                        &self.yt_results,
                        self.yt_busy,
                        &mut actions,
                    );
                }
            });

        // Fenêtre d'édition des métadonnées (clic droit → « Modifier… »).
        let mut keep_open = true;
        let mut submit = false;
        let mut cancel = false;
        if let Some(ed) = &mut self.editing {
            // Pour un album (plusieurs pistes), le champ « Titre » de piste n'a pas de sens.
            let is_album = ed.ids.len() > 1;
            egui::Window::new(&ed.heading)
                .collapsible(false)
                .resizable(false)
                .open(&mut keep_open)
                .show(ctx, |ui| {
                    egui::Grid::new("edit").num_columns(2).show(ui, |ui| {
                        if !is_album {
                            ui.label("Titre");
                            ui.text_edit_singleline(&mut ed.title);
                            ui.end_row();
                        }
                        ui.label("Artiste");
                        ui.text_edit_singleline(&mut ed.artist);
                        ui.end_row();
                        ui.label("Album");
                        ui.text_edit_singleline(&mut ed.album);
                        ui.end_row();
                        ui.label("N° piste");
                        ui.text_edit_singleline(&mut ed.track_number);
                        ui.end_row();
                        ui.label("Année");
                        ui.text_edit_singleline(&mut ed.year);
                        ui.end_row();
                        ui.label("Genre");
                        ui.text_edit_singleline(&mut ed.genre);
                        ui.end_row();
                    });
                    ui.horizontal(|ui| {
                        if ui.button("Enregistrer").clicked() {
                            submit = true;
                        }
                        if ui.button("Annuler").clicked() {
                            cancel = true;
                        }
                    });
                });
        }
        if submit {
            if let Some(ed) = self.editing.take() {
                // Pour un album, ne pas propager le champ « Titre » de piste.
                let title = if ed.ids.len() > 1 { None } else { non_empty(ed.title) };
                let ov = TrackOverride {
                    title,
                    artist: non_empty(ed.artist),
                    album: non_empty(ed.album),
                    track_number: ed.track_number.trim().parse().ok(),
                    year: ed.year.trim().parse().ok(),
                    genre: non_empty(ed.genre),
                };
                actions.push(Action::SaveOverride { ids: ed.ids, ov });
            }
        } else if !keep_open || cancel {
            self.editing = None;
        }

        // Fenêtre de confirmation de suppression durable (clic droit → « Supprimer »).
        let mut del_keep_open = true;
        let mut del_confirm = false;
        let mut del_cancel = false;
        if let Some(cd) = &self.confirm_delete {
            egui::Window::new("Supprimer de la bibliothèque")
                .collapsible(false)
                .resizable(false)
                .open(&mut del_keep_open)
                .show(ctx, |ui| {
                    ui.label(format!(
                        "Supprimer « {} » de la bibliothèque ? Le fichier est conservé.",
                        cd.label
                    ));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Supprimer").clicked() {
                            del_confirm = true;
                        }
                        if ui.button("Annuler").clicked() {
                            del_cancel = true;
                        }
                    });
                });
        }
        if del_confirm {
            if let Some(cd) = self.confirm_delete.take() {
                actions.push(Action::DeleteTracks(cd.ids));
            }
        } else if !del_keep_open || del_cancel {
            self.confirm_delete = None;
        }

        // Application des actions (après rendu)
        for action in actions {
            self.apply(action);
        }

        // Contrôles média OS : appliquer les événements clavier (▶⏸⏭⏮), comme les actions.
        if let Some(media) = &mut self.media {
            for a in media.poll() {
                let mut p = self.player.write().unwrap();
                let _ = match a {
                    MediaAction::Toggle | MediaAction::Play | MediaAction::Pause => {
                        p.toggle_play_pause()
                    }
                    MediaAction::Next => p.skip_to_next(),
                    MediaAction::Previous => p.previous(),
                    MediaAction::Stop => p.stop(),
                };
            }
        }

        // Pousser les métadonnées vers l'overlay OS quand la piste ou le statut change.
        if (current_id.clone(), status) != self.last_published {
            if let Some(media) = &mut self.media {
                if let Some(t) = current_track.as_ref() {
                    media.set_now_playing(
                        &t.title,
                        &t.artist,
                        &t.album,
                        status == PlaybackStatus::Playing,
                    );
                }
            }
            self.last_published = (current_id.clone(), status);
        }

        if status == PlaybackStatus::Playing && self.view == View::Library {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }
}
