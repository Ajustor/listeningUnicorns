use domain::entities::album::Album;
use domain::entities::track::{Track, TrackId};
use eframe::egui::{self, Color32, RichText, Sense};
use egui_phosphor::regular;

use crate::action::{Action, LibraryMode};
use crate::artwork::ArtworkCache;
use crate::theme;
use crate::views::albums;

/// En-tête (bascule segmentée + recherche) puis routage Albums/Titres. Renvoie `true` si la
/// recherche a changé (l'appelant ne rafraîchit qu'en mode Titres).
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
        // Bascule segmentée façon « pilule » (Albums / Titres).
        segmented_switch(ui, mode, actions);

        // Champ de recherche occupant le reste de la largeur, avec affordance loupe.
        search_changed = search_field(ui, search);
    });
    ui.add_space(10.0);

    match mode {
        LibraryMode::Tracks => track_list(ui, tracks, current_id, artwork, actions),
        LibraryMode::Albums => {
            match selected_album.and_then(|t| all_albums.iter().find(|a| a.title == t)) {
                Some(album) => albums::detail(ui, album, current_id, artwork, actions),
                None => {
                    // Filtre insensible à la casse sur titre + artiste (contrat conservé).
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

/// Bascule segmentée (pilule) : un fond élevé arrondi contenant deux onglets ; l'onglet actif
/// est teinté accent. Peint à la main pour le « feel » premium, mais conserve EXACTEMENT les
/// actions `SetLibraryMode(Albums/Tracks)` au clic.
fn segmented_switch(ui: &mut egui::Ui, mode: LibraryMode, actions: &mut Vec<Action>) {
    let seg_w = 88.0;
    let h = 32.0;
    let total = egui::vec2(seg_w * 2.0, h);
    let (rect, _) = ui.allocate_exact_size(total, Sense::hover());

    // Deux moitiés cliquables, allouées dans la zone réservée.
    let left = egui::Rect::from_min_size(rect.min, egui::vec2(seg_w, h));
    let right = egui::Rect::from_min_size(rect.min + egui::vec2(seg_w, 0.0), egui::vec2(seg_w, h));
    let r_left = ui.interact(left, ui.id().with("seg_albums"), Sense::click());
    let r_right = ui.interact(right, ui.id().with("seg_tracks"), Sense::click());

    if ui.is_rect_visible(rect) {
        let painter = ui.painter_at(rect);
        let pill = egui::Rounding::same(h * 0.5);
        // Piste de fond.
        painter.rect_filled(rect, pill, theme::BG_ELEV);
        painter.rect_stroke(rect, pill, egui::Stroke::new(1.0, theme::STROKE));

        // Curseur accent sous l'onglet actif.
        let active_rect = if mode == LibraryMode::Albums { left } else { right };
        painter.rect_filled(
            active_rect.shrink(3.0),
            egui::Rounding::same((h - 6.0) * 0.5),
            theme::ACCENT,
        );

        // Libellés : l'actif en sombre (sur l'accent), l'inactif en TEXT_DIM (clair au survol).
        let albums_active = mode == LibraryMode::Albums;
        let albums_col = if albums_active {
            Color32::from_rgb(8, 10, 9)
        } else if r_left.hovered() {
            theme::TEXT
        } else {
            theme::TEXT_DIM
        };
        let tracks_active = mode == LibraryMode::Tracks;
        let tracks_col = if tracks_active {
            Color32::from_rgb(8, 10, 9)
        } else if r_right.hovered() {
            theme::TEXT
        } else {
            theme::TEXT_DIM
        };
        painter.text(
            left.center(),
            egui::Align2::CENTER_CENTER,
            "Albums",
            egui::FontId::proportional(13.5),
            albums_col,
        );
        painter.text(
            right.center(),
            egui::Align2::CENTER_CENTER,
            "Titres",
            egui::FontId::proportional(13.5),
            tracks_col,
        );
    }

    if r_left.clicked() {
        actions.push(Action::SetLibraryMode(LibraryMode::Albums));
    }
    if r_right.clicked() {
        actions.push(Action::SetLibraryMode(LibraryMode::Tracks));
    }
}

/// Champ de recherche : pastille arrondie avec une loupe à gauche puis le TextEdit (sans cadre)
/// occupant le reste. Renvoie `.changed()` du TextEdit (contrat). On peint le fond nous-mêmes
/// pour intégrer l'icône de façon homogène avec le reste de l'UI.
fn search_field(ui: &mut egui::Ui, search: &mut String) -> bool {
    let h = 32.0;
    let mut changed = false;
    egui::Frame::none()
        .fill(Color32::from_rgb(13, 13, 15))
        .rounding(egui::Rounding::same(h * 0.5))
        .stroke(egui::Stroke::new(1.0, theme::STROKE))
        .inner_margin(egui::Margin::symmetric(12.0, 0.0))
        .show(ui, |ui| {
            ui.set_height(h);
            ui.horizontal_centered(|ui| {
                ui.label(
                    RichText::new(regular::MAGNIFYING_GLASS)
                        .size(15.0)
                        .color(theme::TEXT_DIM),
                );
                ui.add_space(6.0);
                changed = ui
                    .add(
                        egui::TextEdit::singleline(search)
                            .hint_text("Rechercher un titre, un artiste…")
                            .frame(false)
                            .desired_width(f32::INFINITY),
                    )
                    .changed();
            });
        });
    changed
}

/// Liste à plat des pistes (mode Titres), rangées raffinées sur deux lignes.
/// Double-clic → `PlayIndex` (file = liste visible). Le double-clic reste enregistré même
/// pour les lignes hors écran (cullées).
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
                    ui.allocate_exact_size(egui::vec2(ui.available_width(), 56.0), Sense::click());

                // Double-clic enregistré MÊME hors écran (contrat).
                if !ui.is_rect_visible(rect) {
                    if resp.double_clicked() {
                        actions.push(Action::PlayIndex(idx));
                    }
                    track_context_menu(&resp, track, idx, actions);
                    ui.add_space(3.0);
                    continue;
                }

                let painter = ui.painter_at(rect);
                let round = egui::Rounding::same(theme::ROUND);
                // Fond de ligne : actif (accent), survol (élevé), sinon transparent (panel).
                if is_current {
                    painter.rect_filled(rect, round, theme::BG_ROW_ACTIVE);
                } else if resp.hovered() {
                    painter.rect_filled(rect, round, theme::BG_ROW_HOVER);
                }

                // Vignette carrée arrondie (texture ou placeholder), avec liseré discret.
                let thumb = egui::Rect::from_min_size(
                    rect.left_top() + egui::vec2(8.0, 8.0),
                    egui::vec2(40.0, 40.0),
                );
                let thumb_round = egui::Rounding::same(6.0);
                match artwork.texture(ui.ctx(), track) {
                    Some(tex) => {
                        let mut mesh = egui::Mesh::with_texture(tex.id());
                        mesh.add_rect_with_uv(
                            thumb,
                            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                        painter.add(mesh);
                        painter.rect_stroke(
                            thumb,
                            thumb_round,
                            egui::Stroke::new(1.0, Color32::from_black_alpha(60)),
                        );
                    }
                    None => {
                        painter.rect_filled(thumb, thumb_round, theme::BG_ELEV);
                        painter.rect_stroke(
                            thumb,
                            thumb_round,
                            egui::Stroke::new(1.0, theme::STROKE),
                        );
                        painter.text(
                            thumb.center(),
                            egui::Align2::CENTER_CENTER,
                            regular::MUSIC_NOTE,
                            egui::FontId::proportional(18.0),
                            theme::TEXT_DIM,
                        );
                    }
                }

                // Durée à droite, peinte d'abord pour connaître sa largeur et réserver une
                // colonne : le texte de gauche est ensuite clippé pour ne jamais la chevaucher.
                let dur_galley = painter.layout_no_wrap(
                    track.duration_str(),
                    egui::FontId::proportional(12.5),
                    theme::TEXT_DIM,
                );
                let dur_w = dur_galley.size().x;
                painter.text(
                    egui::pos2(rect.right() - 14.0, rect.center().y),
                    egui::Align2::RIGHT_CENTER,
                    track.duration_str(),
                    egui::FontId::proportional(12.5),
                    theme::TEXT_DIM,
                );

                // Texte : titre (ou accent si en cours) + « artiste — album » discret. On clippe
                // la zone de texte juste avant la durée pour éviter tout chevauchement.
                let title_col = if is_current { theme::ACCENT } else { theme::TEXT };
                let x = thumb.right() + 12.0;
                let text_right = rect.right() - 14.0 - dur_w - 12.0;
                let text_clip = egui::Rect::from_min_max(
                    egui::pos2(x, rect.top()),
                    egui::pos2(text_right.max(x + 1.0), rect.bottom()),
                );
                let tpainter = painter.with_clip_rect(text_clip.intersect(rect));
                tpainter.text(
                    egui::pos2(x, rect.center().y - 9.0),
                    egui::Align2::LEFT_CENTER,
                    &track.title,
                    egui::FontId::proportional(14.5),
                    title_col,
                );
                tpainter.text(
                    egui::pos2(x, rect.center().y + 10.0),
                    egui::Align2::LEFT_CENTER,
                    format!("{} — {}", track.artist, track.album),
                    egui::FontId::proportional(12.0),
                    theme::TEXT_DIM,
                );

                if resp.double_clicked() {
                    actions.push(Action::PlayIndex(idx));
                }
                track_context_menu(&resp, track, idx, actions);
                ui.add_space(3.0);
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
