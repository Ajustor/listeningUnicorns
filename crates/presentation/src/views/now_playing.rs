use std::time::Duration;

use domain::entities::player_state::PlaybackStatus;
use eframe::egui::{self, Color32, RichText, Sense, TextureHandle};
use egui_phosphor::regular;

use crate::action::Action;
use crate::theme;
use crate::widgets::turntable;

pub struct NowPlaying {
    pub status: PlaybackStatus,
    pub title: Option<(String, String, String)>, // (titre, artiste, album)
    pub cover: Option<TextureHandle>,
    pub position: Duration,
    pub duration: Duration,
    pub angle: f32,
}

fn fmt(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}", s / 60, s % 60)
}

pub fn show(ui: &mut egui::Ui, np: &NowPlaying, actions: &mut Vec<Action>) {
    ui.vertical_centered(|ui| {
        ui.add_space(16.0);

        // Platine
        let side = ui.available_width().min(360.0);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(side, side), Sense::hover());
        let playing = np.status == PlaybackStatus::Playing;
        let angle = np.angle;
        turntable::draw(ui, rect, np.cover.as_ref(), angle, playing);

        ui.add_space(16.0);
        match &np.title {
            Some((t, artist, album)) => {
                ui.label(RichText::new(t).size(22.0).strong().color(theme::TEXT));
                ui.label(RichText::new(format!("{artist} — {album}")).size(14.0).color(theme::TEXT_DIM));
            }
            None => {
                ui.label(RichText::new("Aucune piste en cours").size(18.0).color(theme::TEXT_DIM));
            }
        }

        ui.add_space(16.0);
        // Progression
        let bar_w = side;
        ui.horizontal(|ui| {
            let pad = ((ui.available_width() - bar_w) / 2.0).max(0.0);
            ui.add_space(pad);
            ui.label(RichText::new(fmt(np.position)).size(12.0).color(theme::TEXT_DIM));
            let avail = bar_w - 90.0;
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(avail, 8.0), Sense::click_and_drag());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 4.0, Color32::from_rgb(70, 70, 70));
            let dur = np.duration.as_secs_f32().max(1.0);
            let ratio = (np.position.as_secs_f32() / dur).clamp(0.0, 1.0);
            let filled = rect.width() * ratio;
            if filled > 0.0 {
                painter.rect_filled(
                    egui::Rect::from_min_size(rect.min, egui::vec2(filled, rect.height())),
                    4.0,
                    theme::ACCENT,
                );
            }
            if resp.clicked() || resp.dragged() {
                if let Some(p) = resp.interact_pointer_pos() {
                    let r = ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
                    actions.push(Action::Seek(Duration::from_secs_f32(r * dur)));
                }
            }
            ui.label(RichText::new(fmt(np.duration)).size(12.0).color(theme::TEXT_DIM));
        });

        ui.add_space(16.0);
        // Gros contrôles
        ui.horizontal(|ui| {
            let pad = ((ui.available_width() - 200.0) / 2.0).max(0.0);
            ui.add_space(pad);
            if ui.add_sized([48.0, 40.0], egui::Button::new(RichText::new(regular::SKIP_BACK).size(22.0))).clicked() {
                actions.push(Action::Prev);
            }
            let play_lbl = if playing { regular::PAUSE } else { regular::PLAY };
            if ui.add_sized([56.0, 44.0], egui::Button::new(RichText::new(play_lbl).size(24.0))).clicked() {
                actions.push(Action::TogglePlay);
            }
            if ui.add_sized([48.0, 40.0], egui::Button::new(RichText::new(regular::SKIP_FORWARD).size(22.0))).clicked() {
                actions.push(Action::Next);
            }
        });

        if ui.button(format!("{}  Bibliothèque", regular::ARROW_LEFT)).clicked() {
            actions.push(Action::Show(crate::action::View::Library));
        }
    });

    // Animation fluide pendant la lecture
    if np.status == PlaybackStatus::Playing {
        ui.ctx().request_repaint();
    }
}
