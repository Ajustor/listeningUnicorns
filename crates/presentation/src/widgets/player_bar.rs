use std::time::Duration;

use domain::entities::player_state::{PlaybackStatus, RepeatMode};
use eframe::egui::{self, Color32, RichText, Sense, TextureHandle};
use egui_phosphor::regular;

use crate::action::{Action, View};
use crate::theme;

pub struct PlayerBarState {
    pub status: PlaybackStatus,
    pub title: Option<(String, String)>, // (titre, "artiste — album")
    pub cover: Option<TextureHandle>,
    pub position: Duration,
    pub duration: Duration,
    pub volume: f32,
    pub shuffle: bool,
    pub repeat: RepeatMode,
}

fn fmt(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}", s / 60, s % 60)
}

pub fn show(ui: &mut egui::Ui, st: &PlayerBarState, actions: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        // Mini-pochette cliquable -> Now Playing
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(48.0, 48.0), Sense::click());
        let painter = ui.painter_at(rect);
        match &st.cover {
            Some(tex) => {
                let mut mesh = egui::Mesh::with_texture(tex.id());
                mesh.add_rect_with_uv(
                    rect,
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
                painter.add(mesh);
            }
            None => {
                painter.rect_filled(rect, theme::ROUND, theme::BG_ELEV);
                painter.text(rect.center(), egui::Align2::CENTER_CENTER, regular::MUSIC_NOTE,
                    egui::FontId::proportional(20.0), theme::TEXT_DIM);
            }
        }
        if resp.clicked() {
            actions.push(Action::Show(View::NowPlaying));
        }

        ui.add_space(8.0);
        ui.vertical(|ui| {
            match &st.title {
                Some((t, sub)) => {
                    ui.label(RichText::new(t).size(13.0).strong().color(theme::TEXT));
                    ui.label(RichText::new(sub).size(11.0).color(theme::TEXT_DIM));
                }
                None => {
                    ui.label(RichText::new("— Aucune piste —").size(13.0).color(theme::TEXT_DIM));
                }
            }
        });

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // Volume
            let mut vol = st.volume;
            if ui.add_sized([90.0, 18.0], egui::Slider::new(&mut vol, 0.0..=1.0).show_value(false)).changed() {
                actions.push(Action::SetVolume(vol));
            }
            ui.label(RichText::new(regular::SPEAKER_HIGH).color(theme::TEXT_DIM));
            ui.add_space(8.0);

            let rep_color = if st.repeat != RepeatMode::None { theme::ACCENT } else { theme::TEXT_DIM };
            if icon(ui, if st.repeat == RepeatMode::One { regular::REPEAT_ONCE } else { regular::REPEAT }, rep_color).clicked() {
                actions.push(Action::CycleRepeat);
            }
            if icon(ui, regular::SKIP_FORWARD, theme::TEXT).clicked() {
                actions.push(Action::Next);
            }
            let play_lbl = if st.status == PlaybackStatus::Playing { regular::PAUSE } else { regular::PLAY };
            if ui.add_sized([36.0, 28.0], egui::Button::new(RichText::new(play_lbl).size(16.0))).clicked() {
                actions.push(Action::TogglePlay);
            }
            if icon(ui, regular::SKIP_BACK, theme::TEXT).clicked() {
                actions.push(Action::Prev);
            }
            let sh_color = if st.shuffle { theme::ACCENT } else { theme::TEXT_DIM };
            if icon(ui, regular::SHUFFLE, sh_color).clicked() {
                actions.push(Action::ToggleShuffle);
            }
        });
    });

    // Barre de progression
    ui.horizontal(|ui| {
        ui.label(RichText::new(fmt(st.position)).size(11.0).color(theme::TEXT_DIM));
        let avail = ui.available_width() - 48.0;
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(avail, 6.0), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 3.0, Color32::from_rgb(70, 70, 70));
        let dur = st.duration.as_secs_f32().max(1.0);
        let ratio = (st.position.as_secs_f32() / dur).clamp(0.0, 1.0);
        let filled = rect.width() * ratio;
        if filled > 0.0 {
            painter.rect_filled(
                egui::Rect::from_min_size(rect.min, egui::vec2(filled, rect.height())),
                3.0,
                theme::ACCENT,
            );
        }
        if resp.clicked() || resp.dragged() {
            if let Some(p) = resp.interact_pointer_pos() {
                let r = ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
                actions.push(Action::Seek(Duration::from_secs_f32(r * dur)));
            }
        }
        ui.label(RichText::new(fmt(st.duration)).size(11.0).color(theme::TEXT_DIM));
    });
}

fn icon(ui: &mut egui::Ui, label: &str, color: Color32) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(label).size(16.0).color(color)).frame(false))
}
