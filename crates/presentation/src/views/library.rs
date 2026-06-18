use domain::entities::track::{Track, TrackId};
use eframe::egui::{self, Color32, Sense};

use crate::action::Action;
use crate::artwork::ArtworkCache;
use crate::theme;

/// Affiche la barre de recherche + la liste. Renvoie `true` si la recherche a changé.
pub fn show(
    ui: &mut egui::Ui,
    tracks: &[Track],
    current_id: Option<&TrackId>,
    search: &mut String,
    artwork: &mut ArtworkCache,
    actions: &mut Vec<Action>,
) -> bool {
    let search_changed = ui
        .add(
            egui::TextEdit::singleline(search)
                .hint_text("Rechercher titres, artistes, albums…")
                .desired_width(f32::INFINITY),
        )
        .changed();
    ui.add_space(6.0);

    egui::ScrollArea::vertical()
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            for (idx, track) in tracks.iter().enumerate() {
                let is_current = current_id == Some(&track.id);
                let (rect, resp) =
                    ui.allocate_exact_size(egui::vec2(ui.available_width(), 52.0), Sense::click());
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                let painter = ui.painter_at(rect);
                let bg = if is_current {
                    theme::BG_ROW_ACTIVE
                } else if resp.hovered() {
                    theme::BG_ROW_HOVER
                } else {
                    theme::BG_PANEL
                };
                painter.rect_filled(rect, theme::ROUND, bg);

                // Vignette
                let thumb = egui::Rect::from_min_size(
                    rect.left_top() + egui::vec2(6.0, 6.0),
                    egui::vec2(40.0, 40.0),
                );
                match artwork.texture(ui.ctx(), track) {
                    Some(tex) => {
                        let mut mesh = egui::Mesh::with_texture(tex.id());
                        mesh.add_rect_with_uv(
                            thumb,
                            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                        painter.add(mesh);
                    }
                    None => {
                        painter.rect_filled(thumb, 4.0, theme::BG_ELEV);
                        painter.text(thumb.center(), egui::Align2::CENTER_CENTER, "♪",
                            egui::FontId::proportional(18.0), theme::TEXT_DIM);
                    }
                }

                let text_color = if is_current { theme::ACCENT } else { theme::TEXT };
                let x = thumb.right() + 10.0;
                painter.text(
                    egui::pos2(x, rect.center().y - 8.0),
                    egui::Align2::LEFT_CENTER,
                    &track.title,
                    egui::FontId::proportional(14.0),
                    text_color,
                );
                painter.text(
                    egui::pos2(x, rect.center().y + 10.0),
                    egui::Align2::LEFT_CENTER,
                    format!("{} — {}", track.artist, track.album),
                    egui::FontId::proportional(12.0),
                    theme::TEXT_DIM,
                );
                painter.text(
                    egui::pos2(rect.right() - 10.0, rect.center().y),
                    egui::Align2::RIGHT_CENTER,
                    track.duration_str(),
                    egui::FontId::proportional(12.0),
                    theme::TEXT_DIM,
                );

                if resp.double_clicked() {
                    actions.push(Action::PlayIndex(idx));
                }
                ui.add_space(4.0);
            }
        });

    search_changed
}
