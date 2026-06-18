use application::ports::remote_source_port::RemoteTrack;
use eframe::egui::{self, Sense};
use egui_phosphor::regular;

use crate::action::Action;
use crate::theme;

/// Formate une durée en `m:ss`.
fn duration_str(d: std::time::Duration) -> String {
    let secs = d.as_secs();
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// Vue « YouTube Music » : barre de recherche + liste de résultats.
/// Tout appel réseau est délégué à `app.rs` (threads de fond) via les `Action`.
pub fn show(
    ui: &mut egui::Ui,
    query: &mut String,
    results: &[RemoteTrack],
    busy: bool,
    actions: &mut Vec<Action>,
) {
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(format!("{}  YouTube Music", regular::YOUTUBE_LOGO))
                .size(18.0)
                .strong()
                .color(theme::TEXT),
        );
    });
    ui.add_space(6.0);

    let mut submit = false;
    ui.horizontal(|ui| {
        let response = ui.add(
            egui::TextEdit::singleline(query)
                .hint_text("Rechercher sur YouTube Music…")
                .desired_width(f32::INFINITY),
        );
        if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            submit = true;
        }
        if ui.button("Rechercher").clicked() {
            submit = true;
        }
    });
    if submit && !query.trim().is_empty() {
        actions.push(Action::YtSearch(query.clone()));
    }

    ui.add_space(6.0);

    if busy {
        ui.label(
            egui::RichText::new(format!("{}  Recherche/chargement…", regular::SPINNER))
                .color(theme::TEXT_DIM),
        );
        ui.add_space(6.0);
    }

    result_list(ui, results, actions);
}

/// Liste scrollable des résultats. Double-clic ou bouton ▶ → `YtPlay(index)`.
fn result_list(ui: &mut egui::Ui, results: &[RemoteTrack], actions: &mut Vec<Action>) {
    egui::ScrollArea::vertical()
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            for (idx, track) in results.iter().enumerate() {
                let (rect, resp) =
                    ui.allocate_exact_size(egui::vec2(ui.available_width(), 52.0), Sense::click());
                if !ui.is_rect_visible(rect) {
                    if resp.double_clicked() {
                        actions.push(Action::YtPlay(idx));
                    }
                    continue;
                }
                let painter = ui.painter_at(rect);
                let bg = if resp.hovered() {
                    theme::BG_ROW_HOVER
                } else {
                    theme::BG_PANEL
                };
                painter.rect_filled(rect, theme::ROUND, bg);

                // Bouton ▶ (zone gauche cliquable).
                let play_rect = egui::Rect::from_min_size(
                    rect.left_top() + egui::vec2(8.0, 8.0),
                    egui::vec2(36.0, 36.0),
                );
                let play_resp = ui.interact(
                    play_rect,
                    resp.id.with("play"),
                    Sense::click(),
                );
                painter.rect_filled(
                    play_rect,
                    4.0,
                    if play_resp.hovered() { theme::BG_ELEV } else { theme::BG_PANEL },
                );
                painter.text(
                    play_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    regular::PLAY,
                    egui::FontId::proportional(16.0),
                    theme::ACCENT,
                );
                if play_resp.clicked() {
                    actions.push(Action::YtPlay(idx));
                }

                let x = play_rect.right() + 10.0;
                painter.text(
                    egui::pos2(x, rect.center().y - 8.0),
                    egui::Align2::LEFT_CENTER,
                    &track.title,
                    egui::FontId::proportional(14.0),
                    theme::TEXT,
                );
                painter.text(
                    egui::pos2(x, rect.center().y + 10.0),
                    egui::Align2::LEFT_CENTER,
                    format!("— {}", track.artist),
                    egui::FontId::proportional(12.0),
                    theme::TEXT_DIM,
                );
                painter.text(
                    egui::pos2(rect.right() - 10.0, rect.center().y),
                    egui::Align2::RIGHT_CENTER,
                    duration_str(track.duration),
                    egui::FontId::proportional(12.0),
                    theme::TEXT_DIM,
                );

                if resp.double_clicked() {
                    actions.push(Action::YtPlay(idx));
                }
                ui.add_space(4.0);
            }
        });
}
