use domain::entities::album::Album;
use domain::entities::track::TrackId;
use eframe::egui::{self, Color32, RichText, Sense};
use egui_phosphor::regular;

use crate::action::Action;
use crate::artwork::ArtworkCache;
use crate::theme;

const CARD_W: f32 = 150.0;

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() > max {
        let cut: String = s.chars().take(max.saturating_sub(1)).collect();
        format!("{cut}…")
    } else {
        s.to_string()
    }
}

fn paint_cover(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    rect: egui::Rect,
    artwork: &mut ArtworkCache,
    album: &Album,
    placeholder_size: f32,
) {
    let rep = album
        .tracks
        .iter()
        .find(|t| t.has_artwork)
        .or_else(|| album.tracks.first());
    let tex = rep.and_then(|t| artwork.texture(ui.ctx(), t));
    match tex {
        Some(t) => {
            let mut mesh = egui::Mesh::with_texture(t.id());
            mesh.add_rect_with_uv(
                rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
            painter.add(mesh);
        }
        None => {
            painter.rect_filled(rect, 4.0, theme::BG_ELEV);
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                regular::MUSIC_NOTE,
                egui::FontId::proportional(placeholder_size),
                theme::TEXT_DIM,
            );
        }
    }
}

/// Grille de cartes d'albums. Clic → `OpenAlbum`.
pub fn grid(
    ui: &mut egui::Ui,
    albums: &[&Album],
    artwork: &mut ArtworkCache,
    actions: &mut Vec<Action>,
) {
    egui::ScrollArea::vertical()
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for album in albums {
                    let card_h = CARD_W + 44.0;
                    let (rect, resp) =
                        ui.allocate_exact_size(egui::vec2(CARD_W, card_h), Sense::click());
                    if ui.is_rect_visible(rect) {
                        let painter = ui.painter_at(rect);
                        if resp.hovered() {
                            painter.rect_filled(rect, theme::ROUND, theme::BG_ROW_HOVER);
                        }
                        let cover = egui::Rect::from_min_size(
                            rect.min + egui::vec2(6.0, 6.0),
                            egui::vec2(CARD_W - 12.0, CARD_W - 12.0),
                        );
                        paint_cover(ui, &painter, cover, artwork, album, 40.0);
                        let tx = rect.left() + 6.0;
                        painter.text(
                            egui::pos2(tx, cover.bottom() + 10.0),
                            egui::Align2::LEFT_TOP,
                            truncate(&album.title, 18),
                            egui::FontId::proportional(13.0),
                            theme::TEXT,
                        );
                        painter.text(
                            egui::pos2(tx, cover.bottom() + 28.0),
                            egui::Align2::LEFT_TOP,
                            truncate(&album.artist, 22),
                            egui::FontId::proportional(11.0),
                            theme::TEXT_DIM,
                        );
                    }
                    if resp.clicked() {
                        actions.push(Action::OpenAlbum(album.title.clone()));
                    }
                    resp.context_menu(|ui| {
                        if ui.button("Lire").clicked() {
                            let ids: Vec<TrackId> =
                                album.tracks.iter().map(|t| t.id.clone()).collect();
                            actions.push(Action::PlayTracks { ids, index: 0 });
                            ui.close_menu();
                        }
                        if ui.button("Modifier l'album…").clicked() {
                            actions.push(Action::EditAlbum(album.title.clone()));
                            ui.close_menu();
                        }
                        if ui.button("Changer la pochette…").clicked() {
                            if let Some(dir) = album.tracks.first().and_then(|t| t.path.parent()) {
                                actions.push(Action::PickAlbumCover(dir.to_path_buf()));
                            }
                            ui.close_menu();
                        }
                        if ui.button("Supprimer l'album").clicked() {
                            let ids: Vec<TrackId> =
                                album.tracks.iter().map(|t| t.id.clone()).collect();
                            actions.push(Action::RequestDelete {
                                ids,
                                label: album.title.clone(),
                            });
                            ui.close_menu();
                        }
                    });
                }
            });
        });
}

/// Vue détail d'un album : pochette + infos + pistes. Lecture → `PlayTracks`.
pub fn detail(
    ui: &mut egui::Ui,
    album: &Album,
    current_id: Option<&TrackId>,
    artwork: &mut ArtworkCache,
    actions: &mut Vec<Action>,
) {
    if ui.button(format!("{}  Albums", regular::ARROW_LEFT)).clicked() {
        actions.push(Action::CloseAlbum);
    }
    ui.add_space(8.0);

    let ids: Vec<TrackId> = album.tracks.iter().map(|t| t.id.clone()).collect();

    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(120.0, 120.0), Sense::hover());
        let painter = ui.painter_at(rect);
        paint_cover(ui, &painter, rect, artwork, album, 48.0);
        ui.add_space(12.0);
        ui.vertical(|ui| {
            ui.label(
                RichText::new(&album.title)
                    .size(20.0)
                    .strong()
                    .color(theme::TEXT),
            );
            ui.label(RichText::new(&album.artist).size(13.0).color(theme::TEXT_DIM));
            ui.label(
                RichText::new(format!("{} pistes", album.tracks.len()))
                    .size(11.0)
                    .color(theme::TEXT_DIM),
            );
            ui.add_space(6.0);
            if ui.button(format!("{}  Lire l'album", regular::PLAY)).clicked() {
                actions.push(Action::PlayTracks {
                    ids: ids.clone(),
                    index: 0,
                });
            }
        });
    });

    ui.separator();

    egui::ScrollArea::vertical()
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            for (i, t) in album.tracks.iter().enumerate() {
                let is_current = current_id == Some(&t.id);
                let (rect, resp) =
                    ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), Sense::click());
                if ui.is_rect_visible(rect) {
                    let painter = ui.painter_at(rect);
                    if is_current {
                        painter.rect_filled(rect, 0.0, theme::BG_ROW_ACTIVE);
                    } else if resp.hovered() {
                        painter.rect_filled(rect, 0.0, theme::BG_ROW_HOVER);
                    }
                    let color = if is_current { theme::ACCENT } else { theme::TEXT };
                    let num = t
                        .track_number
                        .map(|n| n.to_string())
                        .unwrap_or_else(|| (i + 1).to_string());
                    painter.text(
                        egui::pos2(rect.left() + 6.0, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        num,
                        egui::FontId::proportional(12.0),
                        theme::TEXT_DIM,
                    );
                    painter.text(
                        egui::pos2(rect.left() + 36.0, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        &t.title,
                        egui::FontId::proportional(13.0),
                        color,
                    );
                    painter.text(
                        egui::pos2(rect.right() - 6.0, rect.center().y),
                        egui::Align2::RIGHT_CENTER,
                        t.duration_str(),
                        egui::FontId::proportional(12.0),
                        theme::TEXT_DIM,
                    );
                }
                if resp.double_clicked() {
                    actions.push(Action::PlayTracks {
                        ids: ids.clone(),
                        index: i,
                    });
                }
                resp.context_menu(|ui| {
                    if ui.button("Lire").clicked() {
                        actions.push(Action::PlayTracks {
                            ids: ids.clone(),
                            index: i,
                        });
                        ui.close_menu();
                    }
                    if ui.button("Modifier les infos…").clicked() {
                        actions.push(Action::EditTrack(t.id.clone()));
                        ui.close_menu();
                    }
                    if ui.button("Changer la pochette de l'album…").clicked() {
                        if let Some(dir) = t.path.parent() {
                            actions.push(Action::PickAlbumCover(dir.to_path_buf()));
                        }
                        ui.close_menu();
                    }
                    if ui.button("Supprimer").clicked() {
                        actions.push(Action::RequestDelete {
                            ids: vec![t.id.clone()],
                            label: t.title.clone(),
                        });
                        ui.close_menu();
                    }
                });
            }
        });
}
