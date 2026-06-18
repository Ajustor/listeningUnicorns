use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use eframe::egui::{self, Color32, RichText, Sense, Stroke};
use application::usecases::library_usecase::LibraryUseCase;
use application::usecases::player_usecase::PlayerUseCase;
use domain::entities::player_state::{PlaybackStatus, RepeatMode};
use domain::entities::track::{Track, TrackId};

const ACCENT: Color32 = Color32::from_rgb(29, 185, 84);
const TEXT_DIM: Color32 = Color32::from_rgb(160, 160, 160);
const BG_PANEL: Color32 = Color32::from_rgb(24, 24, 24);
const BG_ROW_EVEN: Color32 = Color32::from_rgb(30, 30, 30);
const BG_ROW_ACTIVE: Color32 = Color32::from_rgb(28, 48, 28);
const BG_TOP: Color32 = Color32::from_rgb(18, 18, 18);
const BG_BOTTOM: Color32 = Color32::from_rgb(20, 20, 20);

pub struct MusicPlayerApp {
    player: Arc<RwLock<PlayerUseCase>>,
    library: Arc<LibraryUseCase>,
    tracks: Vec<Track>,
    search_query: String,
    music_dir: String,
    scan_status: String,
    last_tick: std::time::Instant,
}

impl MusicPlayerApp {
    pub fn new(
        player: Arc<RwLock<PlayerUseCase>>,
        library: Arc<LibraryUseCase>,
        default_music_dir: PathBuf,
    ) -> Self {
        let mut app = Self {
            player,
            library,
            tracks: Vec::new(),
            search_query: String::new(),
            music_dir: default_music_dir.to_string_lossy().to_string(),
            scan_status: String::new(),
            last_tick: std::time::Instant::now(),
        };
        app.refresh_tracks(); // recharge la bibliothèque persistée
        if app.tracks.is_empty() && default_music_dir.exists() {
            app.do_scan(); // premier lancement : scan du dossier par défaut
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
        self.player.write().unwrap().set_queue(ids);
    }

    fn play_at(&self, index: usize) {
        let _ = self.player.write().unwrap().play_queue_at(index);
    }

    fn fmt_duration(d: Duration) -> String {
        let s = d.as_secs();
        format!("{}:{:02}", s / 60, s % 60)
    }
}

impl eframe::App for MusicPlayerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Tick at ~4 Hz to sync playback position
        if self.last_tick.elapsed() > Duration::from_millis(250) {
            self.player.write().unwrap().tick();
            self.last_tick = std::time::Instant::now();
        }

        // Snapshot state once per frame to avoid lock contention in closures
        let (status, current_id, position, total_dur, volume, shuffle, repeat) = {
            let p = self.player.read().unwrap();
            let s = p.get_state();
            (
                s.status,
                s.current_track_id.clone(),
                s.position,
                s.duration,
                s.volume,
                s.shuffle,
                s.repeat,
            )
        };

        let current_title = current_id
            .as_ref()
            .and_then(|id| self.tracks.iter().find(|t| &t.id == id))
            .map(|t| format!("{} — {} — {}", t.title, t.artist, t.album))
            .unwrap_or_else(|| "Aucune piste en cours".to_string());

        ctx.set_visuals(egui::Visuals::dark());

        // ── Top bar ────────────────────────────────────────────────────────────
        egui::TopBottomPanel::top("topbar")
            .frame(egui::Frame::none().fill(BG_TOP).inner_margin(egui::Margin::same(8.0)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("🎵 Music Player")
                            .size(16.0)
                            .strong()
                            .color(Color32::WHITE),
                    );
                    ui.separator();
                    ui.label(RichText::new(&current_title).size(13.0).color(TEXT_DIM));

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Scanner").clicked() {
                            self.do_scan();
                        }
                        ui.add(
                            egui::TextEdit::singleline(&mut self.music_dir)
                                .hint_text("Répertoire…")
                                .desired_width(240.0),
                        );
                        if !self.scan_status.is_empty() {
                            ui.label(RichText::new(&self.scan_status).size(11.0).color(TEXT_DIM));
                        }
                    });
                });
            });

        // ── Bottom: player controls ────────────────────────────────────────────
        // Collect interactions first, then mutate state
        let mut seek_to: Option<Duration> = None;
        let mut toggle_play = false;
        let mut do_next = false;
        let mut do_prev = false;
        let mut new_volume: Option<f32> = None;
        let mut toggle_shuffle = false;
        let mut cycle_repeat = false;

        egui::TopBottomPanel::bottom("controls")
            .frame(
                egui::Frame::none()
                    .fill(BG_BOTTOM)
                    .inner_margin(egui::Margin { left: 16.0, right: 16.0, top: 8.0, bottom: 8.0 })
                    .stroke(Stroke::new(1.0, Color32::from_rgb(45, 45, 45))),
            )
            .min_height(100.0)
            .show(ctx, |ui| {
                // ── Track info ─────────────────────────────────────────────────
                ui.vertical_centered(|ui| {
                    if let Some(id) = &current_id {
                        if let Some(t) = self.tracks.iter().find(|t| &t.id == id) {
                            ui.label(
                                RichText::new(&t.title).size(14.0).strong().color(Color32::WHITE),
                            );
                            ui.label(
                                RichText::new(format!("{} — {}", t.artist, t.album))
                                    .size(11.0)
                                    .color(TEXT_DIM),
                            );
                        }
                    } else {
                        ui.label(RichText::new("— Aucune piste —").size(13.0).color(TEXT_DIM));
                        ui.add_space(14.0);
                    }
                });

                ui.add_space(6.0);

                // ── Progress bar ───────────────────────────────────────────────
                let pos_f = position.as_secs_f32();
                let dur_f = total_dur.as_secs_f32().max(1.0);

                let seek_result = ui.horizontal(|ui| -> Option<Duration> {
                    ui.label(
                        RichText::new(Self::fmt_duration(position))
                            .size(11.0)
                            .color(TEXT_DIM),
                    );
                    let avail = ui.available_width() - 52.0;
                    let (rect, resp) = ui.allocate_exact_size(
                        egui::vec2(avail, 6.0),
                        Sense::click_and_drag(),
                    );

                    // Background track
                    ui.painter()
                        .rect_filled(rect, 3.0, Color32::from_rgb(70, 70, 70));
                    // Filled portion
                    let ratio = (pos_f / dur_f).clamp(0.0, 1.0);
                    let filled = rect.width() * ratio;
                    if filled > 0.0 {
                        ui.painter().rect_filled(
                            egui::Rect::from_min_size(rect.min, egui::vec2(filled, rect.height())),
                            3.0,
                            ACCENT,
                        );
                    }
                    // Thumb
                    if status != PlaybackStatus::Stopped {
                        ui.painter().circle_filled(
                            egui::pos2(rect.left() + filled, rect.center().y),
                            5.0,
                            Color32::WHITE,
                        );
                    }

                    ui.label(
                        RichText::new(Self::fmt_duration(total_dur))
                            .size(11.0)
                            .color(TEXT_DIM),
                    );

                    if resp.clicked() || resp.dragged() {
                        if let Some(ptr) = resp.interact_pointer_pos() {
                            let r = ((ptr.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
                            return Some(Duration::from_secs_f32(r * dur_f));
                        }
                    }
                    None
                });
                seek_to = seek_result.inner;

                ui.add_space(4.0);

                // ── Buttons row ────────────────────────────────────────────────
                let btns = ui.horizontal(|ui| {
                    let avail = ui.available_width();
                    let btn_zone = 220.0_f32;
                    let pad = ((avail - btn_zone) / 2.0).max(0.0);
                    ui.add_space(pad);

                    let shuffle_color = if shuffle { ACCENT } else { TEXT_DIM };
                    let sh = icon_btn(ui, "⇄", 32.0, shuffle_color);

                    ui.add_space(4.0);
                    let pr = icon_btn(ui, "⏮", 32.0, Color32::WHITE);
                    ui.add_space(4.0);

                    let play_lbl = if status == PlaybackStatus::Playing { "⏸" } else { "▶" };
                    let pl = ui.add_sized(
                        [38.0, 30.0],
                        egui::Button::new(RichText::new(play_lbl).size(18.0).color(Color32::WHITE))
                            .fill(Color32::from_rgb(60, 60, 60))
                            .rounding(egui::Rounding::same(15.0)),
                    );
                    ui.add_space(4.0);

                    let nx = icon_btn(ui, "⏭", 32.0, Color32::WHITE);
                    ui.add_space(4.0);

                    let rep_color = if repeat != RepeatMode::None { ACCENT } else { TEXT_DIM };
                    let rep_lbl = match repeat {
                        RepeatMode::None => "↻",
                        RepeatMode::All => "↻",
                        RepeatMode::One => "↺",
                    };
                    let rp = icon_btn(ui, rep_lbl, 32.0, rep_color);

                    ui.add_space(16.0);

                    // Volume
                    ui.label(RichText::new("🔊").size(13.0).color(TEXT_DIM));
                    let mut vol = volume;
                    let vol_resp = ui.add_sized(
                        [90.0, 20.0],
                        egui::Slider::new(&mut vol, 0.0_f32..=1.0_f32).show_value(false),
                    );
                    let new_vol = if vol_resp.changed() { Some(vol) } else { None };

                    (sh.clicked(), pr.clicked(), pl.clicked(), nx.clicked(), rp.clicked(), new_vol)
                });

                let (sh, pr, pl, nx, rp, nv) = btns.inner;
                toggle_shuffle = sh;
                do_prev = pr;
                toggle_play = pl;
                do_next = nx;
                cycle_repeat = rp;
                new_volume = nv;
            });

        // Apply player mutations after panels (no lock contention)
        if let Some(pos) = seek_to {
            let _ = self.player.write().unwrap().seek(pos);
        }
        if toggle_play {
            let _ = self.player.write().unwrap().toggle_play_pause();
        }
        if do_next {
            let _ = self.player.write().unwrap().skip_to_next();
        }
        if do_prev {
            let _ = self.player.write().unwrap().previous();
        }
        if toggle_shuffle {
            self.player.write().unwrap().toggle_shuffle();
        }
        if cycle_repeat {
            self.player.write().unwrap().cycle_repeat();
        }
        if let Some(v) = new_volume {
            let _ = self.player.write().unwrap().set_volume(v);
        }

        // ── Central panel: library ─────────────────────────────────────────────
        let mut play_idx: Option<usize> = None;
        let mut search_changed = false;

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(BG_PANEL).inner_margin(egui::Margin::same(8.0)))
            .show(ctx, |ui| {
                // Search bar
                let sr = ui.add(
                    egui::TextEdit::singleline(&mut self.search_query)
                        .hint_text("Rechercher titres, artistes, albums…")
                        .desired_width(f32::INFINITY),
                );
                search_changed = sr.changed();
                ui.add_space(4.0);

                // Header
                ui.horizontal(|ui| {
                    ui.add_sized([28.0, 16.0], egui::Label::new(RichText::new("#").color(TEXT_DIM).small()));
                    let w = ui.available_width();
                    ui.add_sized([w * 0.42, 16.0], egui::Label::new(RichText::new("Titre").color(TEXT_DIM).small()));
                    ui.add_sized([w * 0.32, 16.0], egui::Label::new(RichText::new("Artiste — Album").color(TEXT_DIM).small()));
                    ui.label(RichText::new("Durée").color(TEXT_DIM).small());
                });
                ui.separator();

                // Track rows
                let tracks = self.tracks.clone();
                let mut clicked_idx: Option<usize> = None;

                egui::ScrollArea::vertical()
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        for (idx, track) in tracks.iter().enumerate() {
                            let is_current = current_id.as_ref() == Some(&track.id);

                            let row_w = ui.available_width();
                            let (row_rect, row_resp) =
                                ui.allocate_exact_size(egui::vec2(row_w, 24.0), Sense::click());

                            if ui.is_rect_visible(row_rect) {
                                let bg = if is_current {
                                    BG_ROW_ACTIVE
                                } else if row_resp.hovered() {
                                    Color32::from_rgb(38, 38, 38)
                                } else if idx % 2 == 0 {
                                    BG_ROW_EVEN
                                } else {
                                    BG_PANEL
                                };
                                ui.painter().rect_filled(row_rect, 0.0, bg);

                                let text_color =
                                    if is_current { ACCENT } else { Color32::WHITE };
                                let font = egui::FontId::proportional(13.0);
                                let small = egui::FontId::proportional(12.0);

                                // #
                                let num = if is_current {
                                    "▶".to_string()
                                } else {
                                    track
                                        .track_number
                                        .map(|n| n.to_string())
                                        .unwrap_or_else(|| (idx + 1).to_string())
                                };
                                ui.painter().text(
                                    egui::pos2(row_rect.left() + 4.0, row_rect.center().y),
                                    egui::Align2::LEFT_CENTER,
                                    &num,
                                    small.clone(),
                                    if is_current { ACCENT } else { TEXT_DIM },
                                );

                                // Title
                                let col1_x = row_rect.left() + 32.0;
                                let col2_x = row_rect.left() + row_w * 0.47;
                                let col3_x = row_rect.right() - 6.0;

                                ui.painter().text(
                                    egui::pos2(col1_x, row_rect.center().y),
                                    egui::Align2::LEFT_CENTER,
                                    &track.title,
                                    font,
                                    text_color,
                                );

                                // Artist — Album
                                let meta = format!("{} — {}", track.artist, track.album);
                                ui.painter().text(
                                    egui::pos2(col2_x, row_rect.center().y),
                                    egui::Align2::LEFT_CENTER,
                                    &meta,
                                    small.clone(),
                                    TEXT_DIM,
                                );

                                // Duration
                                ui.painter().text(
                                    egui::pos2(col3_x, row_rect.center().y),
                                    egui::Align2::RIGHT_CENTER,
                                    track.duration_str(),
                                    small,
                                    TEXT_DIM,
                                );
                            }

                            if row_resp.double_clicked() {
                                clicked_idx = Some(idx);
                            }
                        }
                    });

                play_idx = clicked_idx;
            });

        if search_changed {
            self.refresh_tracks();
        }
        if let Some(idx) = play_idx {
            self.play_at(idx);
        }

        // Keep repainting while playing for smooth progress bar
        if status == PlaybackStatus::Playing {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }
}

fn icon_btn(ui: &mut egui::Ui, label: &str, width: f32, color: Color32) -> egui::Response {
    ui.add_sized(
        [width, 28.0],
        egui::Button::new(RichText::new(label).size(14.0).color(color)).frame(false),
    )
}
