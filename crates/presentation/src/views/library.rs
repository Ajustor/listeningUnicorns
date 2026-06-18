use domain::entities::album::Album;
use domain::entities::track::{Track, TrackId};
use eframe::egui::{self, Color32, Sense};
use egui_phosphor::regular;

use crate::action::{Action, LibraryMode};
use crate::artwork::ArtworkCache;
use crate::theme;
use crate::views::albums;

/// En-tête (bascule + recherche) puis routage Albums/Titres. Renvoie `true` si la recherche a
/// changé (l'appelant ne rafraîchit qu'en mode Titres).
#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut egui::Ui,
    mode: LibraryMode,
    selected_album: Option<&str>,
    tracks: &[Track],
    all_albums: &[Album],
    current_id: Option<&TrackId>,
    search: &mut String,
    artwork: &mut ArtworkCache,
    actions: &mut Vec<Action>,
) -> bool {
    let mut search_changed = false;
    ui.horizontal(|ui| {
        if ui
            .selectable_label(mode == LibraryMode::Albums, "Albums")
            .clicked()
        {
            actions.push(Action::SetLibraryMode(LibraryMode::Albums));
        }
        if ui
            .selectable_label(mode == LibraryMode::Tracks, "Titres")
            .clicked()
        {
            actions.push(Action::SetLibraryMode(LibraryMode::Tracks));
        }
        search_changed = ui
            .add(
                egui::TextEdit::singleline(search)
                    .hint_text("Rechercher…")
                    .desired_width(f32::INFINITY),
            )
            .changed();
    });
    ui.add_space(6.0);

    match mode {
        LibraryMode::Tracks => track_list(ui, tracks, current_id, artwork, actions),
        LibraryMode::Albums => {
            match selected_album.and_then(|t| all_albums.iter().find(|a| a.title == t)) {
                Some(album) => albums::detail(ui, album, current_id, artwork, actions),
                None => {
                    let q = search.to_lowercase();
                    let filtered: Vec<&Album> = all_albums
                        .iter()
                        .filter(|a| {
                            q.is_empty()
                                || a.title.to_lowercase().contains(&q)
                                || a.artist.to_lowercase().contains(&q)
                        })
                        .collect();
                    albums::grid(ui, &filtered, artwork, actions);
                }
            }
        }
    }

    search_changed
}

/// Liste à plat des pistes (mode Titres). Double-clic → `PlayIndex` (file = liste visible).
fn track_list(
    ui: &mut egui::Ui,
    tracks: &[Track],
    current_id: Option<&TrackId>,
    artwork: &mut ArtworkCache,
    actions: &mut Vec<Action>,
) {
    egui::ScrollArea::vertical()
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            for (idx, track) in tracks.iter().enumerate() {
                let is_current = current_id == Some(&track.id);
                let (rect, resp) =
                    ui.allocate_exact_size(egui::vec2(ui.available_width(), 52.0), Sense::click());
                if !ui.is_rect_visible(rect) {
                    if resp.double_clicked() {
                        actions.push(Action::PlayIndex(idx));
                    }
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
                        painter.text(
                            thumb.center(),
                            egui::Align2::CENTER_CENTER,
                            regular::MUSIC_NOTE,
                            egui::FontId::proportional(18.0),
                            theme::TEXT_DIM,
                        );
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
                track_context_menu(&resp, track, idx, actions);
                ui.add_space(4.0);
            }
        });
}

/// Menu contextuel (clic droit) d'une ligne de piste dans la liste à plat.
fn track_context_menu(resp: &egui::Response, track: &Track, idx: usize, actions: &mut Vec<Action>) {
    resp.context_menu(|ui| {
        if ui.button("Lire").clicked() {
            actions.push(Action::PlayIndex(idx));
            ui.close_menu();
        }
        if ui.button("Modifier les infos…").clicked() {
            actions.push(Action::EditTrack(track.id.clone()));
            ui.close_menu();
        }
        if ui.button("Changer la pochette de l'album…").clicked() {
            if let Some(dir) = track.path.parent() {
                actions.push(Action::PickAlbumCover(dir.to_path_buf()));
            }
            ui.close_menu();
        }
        if ui.button("Supprimer").clicked() {
            actions.push(Action::RequestDelete {
                ids: vec![track.id.clone()],
                label: track.title.clone(),
            });
            ui.close_menu();
        }
    });
}
