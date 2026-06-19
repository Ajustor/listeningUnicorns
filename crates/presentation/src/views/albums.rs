use domain::entities::album::Album;
use domain::entities::track::TrackId;
use eframe::egui::{self, Color32, RichText, Sense};
use egui_phosphor::regular;

use crate::action::Action;
use crate::artwork::ArtworkCache;
use crate::theme;

/// Largeur d'une carte d'album dans la grille.
const CARD_W: f32 = 168.0;
/// Marge intérieure de la carte (la pochette respire dans la carte).
const CARD_PAD: f32 = 10.0;
/// Côté de la pochette dans une carte.
const COVER: f32 = CARD_W - CARD_PAD * 2.0;
/// Réserve verticale sous la pochette pour le titre + l'artiste.
const TEXT_H: f32 = 52.0;

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() > max {
        let cut: String = s.chars().take(max.saturating_sub(1)).collect();
        format!("{cut}…")
    } else {
        s.to_string()
    }
}

/// Ombre portée douce sous une pochette carrée : plusieurs rectangles arrondis noirs à
/// faible alpha, du plus large/diffus au plus serré, légèrement biaisés vers le bas pour
/// « poser » la pochette (même langage que l'ombre du vinyle de Now Playing).
fn soft_shadow(painter: &egui::Painter, cover: egui::Rect, rounding: f32) {
    let drop = (cover.width() * 0.06).clamp(3.0, 10.0);
    for k in 0..6 {
        let t = k as f32 / 5.0; // 0 large/diffus -> 1 serré/dense
        let grow = drop * (1.0 - t) * 1.4;
        let a = (8.0 + 14.0 * t) as u8; // 8..22
        let r = cover
            .translate(egui::vec2(0.0, drop * 0.55))
            .expand(grow);
        painter.rect_filled(
            r,
            egui::Rounding::same(rounding + grow * 0.5),
            Color32::from_black_alpha(a),
        );
    }
}

/// Masque les quatre coins d'une pochette texturée carrée avec la couleur du fond `surface`
/// pour SIMULER des coins arrondis (egui 0.27 ne sait ni arrondir un mesh texturé ni clipper
/// en arrondi). On peint, dans chaque coin, l'aire « carré moins quart de disque » de couleur
/// `surface`, de sorte que la texture semble s'arrêter sur l'arc. C'est le moyen fiable d'avoir
/// un coin net sans liseré arrondi flottant au-dessus de pixels carrés.
fn mask_rounded_corners(painter: &egui::Painter, rect: egui::Rect, r: f32, surface: Color32) {
    if r <= 0.5 {
        return;
    }
    const SEG: usize = 6; // segments par coin (suffisant à cette échelle)
    // Centres des arcs (intérieur du rect, décalés de `r`).
    let corners = [
        (egui::pos2(rect.left() + r, rect.top() + r), std::f32::consts::PI, 1.5 * std::f32::consts::PI),
        (egui::pos2(rect.right() - r, rect.top() + r), 1.5 * std::f32::consts::PI, std::f32::consts::TAU),
        (egui::pos2(rect.right() - r, rect.bottom() - r), 0.0, 0.5 * std::f32::consts::PI),
        (egui::pos2(rect.left() + r, rect.bottom() - r), 0.5 * std::f32::consts::PI, std::f32::consts::PI),
    ];
    let outer = [
        rect.left_top(),
        rect.right_top(),
        rect.right_bottom(),
        rect.left_bottom(),
    ];
    for (k, (c, a0, a1)) in corners.iter().enumerate() {
        // Triangle fan : sommet au coin extérieur (carré), bord = arc -> remplit la zone
        // entre le coin carré et l'arc avec la couleur du fond.
        let mut mesh = egui::Mesh::default();
        let apex = outer[k];
        mesh.colored_vertex(apex, surface);
        for i in 0..=SEG {
            let t = i as f32 / SEG as f32;
            let phi = a0 + (a1 - a0) * t;
            let p = *c + r * egui::vec2(phi.cos(), phi.sin());
            mesh.colored_vertex(p, surface);
        }
        for i in 0..SEG {
            mesh.add_triangle(0, 1 + i as u32, 2 + i as u32);
        }
        painter.add(mesh);
    }
}

/// Peint une pochette carrée (texture si dispo, sinon placeholder élégant : surface élevée
/// arrondie + note de musique). `surface` = couleur du fond derrière la pochette : sert à
/// masquer les coins de la texture pour obtenir des angles réellement arrondis (pas un liseré
/// arrondi flottant sur un carré). Ne touche pas à `ui` : sûr sous un painter emprunté.
#[allow(clippy::too_many_arguments)]
fn paint_cover(
    ui: &egui::Ui,
    painter: &egui::Painter,
    rect: egui::Rect,
    artwork: &mut ArtworkCache,
    album: &Album,
    placeholder_size: f32,
    rounding: f32,
    surface: Color32,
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
            // Coins arrondis : on recouvre les angles carrés de la texture avec le fond.
            mask_rounded_corners(painter, rect, rounding, surface);
            // Fin liseré interne pour détacher la pochette du fond, comme le galbe du vinyle.
            painter.rect_stroke(
                rect,
                egui::Rounding::same(rounding),
                egui::Stroke::new(1.0, Color32::from_black_alpha(60)),
            );
        }
        None => {
            painter.rect_filled(rect, egui::Rounding::same(rounding), theme::BG_ELEV);
            painter.rect_stroke(
                rect,
                egui::Rounding::same(rounding),
                egui::Stroke::new(1.0, theme::STROKE),
            );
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

/// Pastille verte « lecture » peinte à la main sur une pochette (PAS player_bar::play_button :
/// celui-ci alloue de la place). Cercle accent + glyphe PLAY sombre, légère ombre douce.
fn paint_play_overlay(painter: &egui::Painter, center: egui::Pos2, diameter: f32, hovered: bool) {
    let r = diameter * 0.5;
    // Halo doux derrière la pastille.
    painter.circle_filled(center, r + 4.0, Color32::from_black_alpha(60));
    let fill = if hovered { theme::ACCENT_HOVER } else { theme::ACCENT };
    painter.circle_filled(center, r, fill);
    painter.text(
        // Léger recentrage optique du triangle PLAY.
        center + egui::vec2(r * 0.06, 0.0),
        egui::Align2::CENTER_CENTER,
        regular::PLAY,
        egui::FontId::proportional(diameter * 0.5),
        Color32::from_rgb(8, 10, 9),
    );
}

/// Menu contextuel d'une carte d'album dans la grille.
fn album_context_menu(resp: &egui::Response, album: &Album, actions: &mut Vec<Action>) {
    resp.context_menu(|ui| {
        if ui.button("Lire").clicked() {
            let ids: Vec<TrackId> = album.tracks.iter().map(|t| t.id.clone()).collect();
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
            let ids: Vec<TrackId> = album.tracks.iter().map(|t| t.id.clone()).collect();
            actions.push(Action::RequestDelete {
                ids,
                label: album.title.clone(),
            });
            ui.close_menu();
        }
    });
}

/// Grille de cartes d'albums.
///
/// - Clic sur le corps de la carte → `OpenAlbum` (ouvre le détail).
/// - Survol → carte légèrement élevée + pastille verte « lecture » peinte sur la pochette.
/// - Clic sur cette pastille → `PlayTracks { index: 0 }` (joue l'album sans l'ouvrir).
/// - Clic droit → menu (Lire / Modifier / Changer la pochette / Supprimer).
pub fn grid(
    ui: &mut egui::Ui,
    albums: &[&Album],
    artwork: &mut ArtworkCache,
    actions: &mut Vec<Action>,
) {
    egui::ScrollArea::vertical()
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            // Un peu d'air entre les cartes, sans devenir clairsemé.
            ui.spacing_mut().item_spacing = egui::vec2(14.0, 14.0);
            ui.horizontal_wrapped(|ui| {
                for album in albums {
                    let card_h = COVER + TEXT_H + CARD_PAD * 2.0;
                    let (rect, resp) =
                        ui.allocate_exact_size(egui::vec2(CARD_W, card_h), Sense::click());

                    // Zone de la pochette (sert au survol ET à viser la pastille de lecture).
                    let cover = egui::Rect::from_min_size(
                        rect.min + egui::vec2(CARD_PAD, CARD_PAD),
                        egui::vec2(COVER, COVER),
                    );

                    // Pastille « lecture » : coin bas-droit de la pochette, façon Spotify.
                    let play_d = 44.0;
                    let play_center =
                        egui::pos2(cover.right() - play_d * 0.5 - 6.0, cover.bottom() - play_d * 0.5 - 6.0);
                    // Réagit-on au survol précis de la pastille ? (priorité au clic « lecture »)
                    let on_play = resp
                        .hover_pos()
                        .map(|p| p.distance(play_center) <= play_d * 0.5)
                        .unwrap_or(false);

                    if ui.is_rect_visible(rect) {
                        let painter = ui.painter_at(rect);
                        let hovered = resp.hovered();

                        // Fond de carte : surface panel au repos, élevée au survol => « lift ».
                        let bg = if hovered { theme::BG_ELEV } else { theme::BG_PANEL };
                        let card_round = egui::Rounding::same(theme::ROUND + 2.0);
                        if hovered {
                            // Ombre douce sous la carte entière (légère élévation).
                            painter.rect_filled(
                                rect.translate(egui::vec2(0.0, 3.0)).expand(2.0),
                                card_round,
                                Color32::from_black_alpha(45),
                            );
                        }
                        painter.rect_filled(rect, card_round, bg);
                        painter.rect_stroke(
                            rect,
                            card_round,
                            egui::Stroke::new(1.0, if hovered { theme::STROKE } else { theme::BG_ELEV }),
                        );

                        // Ombre portée + pochette (coins masqués avec le fond de carte).
                        soft_shadow(&painter, cover, theme::ROUND - 2.0);
                        paint_cover(
                            ui,
                            &painter,
                            cover,
                            artwork,
                            album,
                            COVER * 0.3,
                            theme::ROUND - 2.0,
                            bg,
                        );

                        // Pastille de lecture, uniquement au survol de la carte.
                        if hovered {
                            paint_play_overlay(&painter, play_center, play_d, on_play);
                        }

                        // Hiérarchie texte : titre (TEXT) + artiste (TEXT_DIM). Clippé à la
                        // largeur de la carte (en plus de la troncature) pour rester net.
                        let tx = rect.left() + CARD_PAD;
                        let text_clip = egui::Rect::from_min_max(
                            egui::pos2(tx, cover.bottom() + 8.0),
                            egui::pos2(rect.right() - CARD_PAD, rect.bottom()),
                        )
                        .intersect(rect);
                        let tp = painter.with_clip_rect(text_clip);
                        tp.text(
                            egui::pos2(tx, cover.bottom() + 12.0),
                            egui::Align2::LEFT_TOP,
                            truncate(&album.title, 22),
                            egui::FontId::proportional(14.0),
                            theme::TEXT,
                        );
                        tp.text(
                            egui::pos2(tx, cover.bottom() + 32.0),
                            egui::Align2::LEFT_TOP,
                            truncate(&album.artist, 26),
                            egui::FontId::proportional(12.0),
                            theme::TEXT_DIM,
                        );
                    }

                    // Interactions (hors painter) : la pastille « lecture » prime sur l'ouverture.
                    if resp.clicked() {
                        if on_play {
                            let ids: Vec<TrackId> =
                                album.tracks.iter().map(|t| t.id.clone()).collect();
                            actions.push(Action::PlayTracks { ids, index: 0 });
                        } else {
                            actions.push(Action::OpenAlbum(album.title.clone()));
                        }
                    }
                    album_context_menu(&resp, album, actions);
                }
            });
        });
}

/// Vue détail d'un album : en-tête « héros » (grande pochette posée sur une ombre douce,
/// gros titre, artiste, « N pistes », bouton vert pilule « Lire l'album ») puis une liste de
/// pistes numérotée, raffinée (survol + état « en cours » à l'accent).
///
/// - Retour → `CloseAlbum`.
/// - « Lire l'album » → `PlayTracks { index: 0 }`.
/// - Double-clic d'une ligne → `PlayTracks { index: i }`.
/// - Clic droit d'une ligne → menu (Lire / Modifier / Changer la pochette / Supprimer).
pub fn detail(
    ui: &mut egui::Ui,
    album: &Album,
    current_id: Option<&TrackId>,
    artwork: &mut ArtworkCache,
    actions: &mut Vec<Action>,
) {
    // Bouton retour discret, sans cadre (cohérent avec le « retour » de Now Playing).
    if ui
        .add(
            egui::Button::new(
                RichText::new(format!("{}  Albums", regular::ARROW_LEFT))
                    .size(13.0)
                    .color(theme::TEXT_DIM),
            )
            .frame(false),
        )
        .clicked()
    {
        actions.push(Action::CloseAlbum);
    }
    ui.add_space(10.0);

    let ids: Vec<TrackId> = album.tracks.iter().map(|t| t.id.clone()).collect();

    // ── En-tête héros ─────────────────────────────────────────────────────────────
    let hero = 168.0;
    ui.horizontal(|ui| {
        // Pochette + ombre portée douce. On réserve un peu de marge pour l'ombre.
        let margin = 12.0;
        let (slot, _) =
            ui.allocate_exact_size(egui::vec2(hero + margin, hero + margin), Sense::hover());
        if ui.is_rect_visible(slot) {
            let painter = ui.painter_at(slot);
            let cover = egui::Rect::from_center_size(slot.center(), egui::vec2(hero, hero));
            // Lueur accent douce et basse derrière la pochette héros : écho discret du halo
            // ambiant de Now Playing, juste assez pour relier les deux vues sans crier.
            painter.circle_filled(
                cover.center() + egui::vec2(0.0, hero * 0.10),
                hero * 0.62,
                theme::ACCENT.gamma_multiply(0.05),
            );
            painter.circle_filled(
                cover.center() + egui::vec2(0.0, hero * 0.10),
                hero * 0.42,
                theme::ACCENT.gamma_multiply(0.06),
            );
            soft_shadow(&painter, cover, theme::ROUND);
            // Le fond derrière la pochette héros est le fond d'application.
            paint_cover(ui, &painter, cover, artwork, album, hero * 0.32, theme::ROUND, theme::BG_APP);
        }

        ui.add_space(18.0);
        ui.vertical(|ui| {
            // Petit espace pour aligner optiquement le texte avec le haut de la pochette.
            ui.add_space(8.0);
            ui.label(
                RichText::new("ALBUM")
                    .size(11.0)
                    .color(theme::TEXT_DIM),
            );
            ui.add_space(2.0);
            ui.label(
                RichText::new(&album.title)
                    .size(28.0)
                    .strong()
                    .color(theme::TEXT),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new(&album.artist)
                    .size(15.0)
                    .color(theme::TEXT),
            );
            ui.add_space(2.0);
            ui.label(
                RichText::new(format!("{} pistes", album.tracks.len()))
                    .size(12.0)
                    .color(theme::TEXT_DIM),
            );
            ui.add_space(14.0);
            // Bouton vert pilule « Lire l'album », proéminent (même vert que le bouton play).
            if play_album_button(ui).clicked() {
                actions.push(Action::PlayTracks {
                    ids: ids.clone(),
                    index: 0,
                });
            }
        });
    });

    ui.add_space(14.0);
    // Séparateur fin et discret.
    {
        let (sep, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), Sense::hover());
        ui.painter().rect_filled(sep, 0.0, theme::STROKE);
    }
    ui.add_space(6.0);

    // ── Liste de pistes numérotée ───────────────────────────────────────────────────
    egui::ScrollArea::vertical()
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            for (i, t) in album.tracks.iter().enumerate() {
                let is_current = current_id == Some(&t.id);
                let (rect, resp) =
                    ui.allocate_exact_size(egui::vec2(ui.available_width(), 40.0), Sense::click());

                // Double-clic enregistré MÊME si la ligne est hors écran (contrat).
                if !ui.is_rect_visible(rect) {
                    if resp.double_clicked() {
                        actions.push(Action::PlayTracks {
                            ids: ids.clone(),
                            index: i,
                        });
                    }
                    detail_row_menu(&resp, t, &ids, i, actions);
                    ui.add_space(2.0);
                    continue;
                }

                let painter = ui.painter_at(rect);
                let round = egui::Rounding::same(theme::ROUND - 2.0);
                if is_current {
                    painter.rect_filled(rect, round, theme::BG_ROW_ACTIVE);
                } else if resp.hovered() {
                    painter.rect_filled(rect, round, theme::BG_ROW_HOVER);
                }

                let accent = is_current;
                let title_col = if accent { theme::ACCENT } else { theme::TEXT };
                let hovered = resp.hovered();

                // Numéro de piste ; glyphe lecture si « en cours », ou au survol (affordance).
                let num = t
                    .track_number
                    .map(|n| n.to_string())
                    .unwrap_or_else(|| (i + 1).to_string());
                let num_box = egui::Rect::from_min_size(
                    rect.left_top() + egui::vec2(0.0, 0.0),
                    egui::vec2(34.0, rect.height()),
                );
                if accent {
                    painter.text(
                        num_box.center(),
                        egui::Align2::CENTER_CENTER,
                        regular::MUSIC_NOTE,
                        egui::FontId::proportional(14.0),
                        theme::ACCENT,
                    );
                } else if hovered {
                    painter.text(
                        num_box.center(),
                        egui::Align2::CENTER_CENTER,
                        regular::PLAY,
                        egui::FontId::proportional(13.0),
                        theme::TEXT,
                    );
                } else {
                    painter.text(
                        num_box.center(),
                        egui::Align2::CENTER_CENTER,
                        num,
                        egui::FontId::proportional(13.0),
                        theme::TEXT_DIM,
                    );
                }

                // Durée à droite (mesurée), puis colonne de texte clippée pour éviter le
                // chevauchement titre/durée sur les titres longs.
                let dur_galley = painter.layout_no_wrap(
                    t.duration_str(),
                    egui::FontId::proportional(12.0),
                    theme::TEXT_DIM,
                );
                let dur_w = dur_galley.size().x;
                painter.text(
                    egui::pos2(rect.right() - 12.0, rect.center().y),
                    egui::Align2::RIGHT_CENTER,
                    t.duration_str(),
                    egui::FontId::proportional(12.0),
                    theme::TEXT_DIM,
                );

                let x = num_box.right() + 6.0;
                let text_right = rect.right() - 12.0 - dur_w - 12.0;
                let text_clip = egui::Rect::from_min_max(
                    egui::pos2(x, rect.top()),
                    egui::pos2(text_right.max(x + 1.0), rect.bottom()),
                )
                .intersect(rect);
                let tp = painter.with_clip_rect(text_clip);

                // Titre (gauche) + artiste discret en dessous si différent de l'artiste album.
                let show_sub = !t.artist.is_empty() && t.artist != album.artist;
                if show_sub {
                    tp.text(
                        egui::pos2(x, rect.center().y - 8.0),
                        egui::Align2::LEFT_CENTER,
                        &t.title,
                        egui::FontId::proportional(14.0),
                        title_col,
                    );
                    tp.text(
                        egui::pos2(x, rect.center().y + 9.0),
                        egui::Align2::LEFT_CENTER,
                        &t.artist,
                        egui::FontId::proportional(11.5),
                        theme::TEXT_DIM,
                    );
                } else {
                    tp.text(
                        egui::pos2(x, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        &t.title,
                        egui::FontId::proportional(14.0),
                        title_col,
                    );
                }

                if resp.double_clicked() {
                    actions.push(Action::PlayTracks {
                        ids: ids.clone(),
                        index: i,
                    });
                }
                detail_row_menu(&resp, t, &ids, i, actions);
                ui.add_space(2.0);
            }
        });
}

/// Menu contextuel d'une ligne dans le détail (Lire utilise `PlayTracks { index: i }`).
fn detail_row_menu(
    resp: &egui::Response,
    t: &domain::entities::track::Track,
    ids: &[TrackId],
    i: usize,
    actions: &mut Vec<Action>,
) {
    resp.context_menu(|ui| {
        if ui.button("Lire").clicked() {
            actions.push(Action::PlayTracks {
                ids: ids.to_vec(),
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

/// Bouton « Lire l'album » : pilule verte pleine peinte à la main (glyphe PLAY + texte),
/// proéminente comme le bouton play circulaire de Now Playing.
fn play_album_button(ui: &mut egui::Ui) -> egui::Response {
    let size = egui::vec2(150.0, 40.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter_at(rect);
        let fill = if resp.hovered() { theme::ACCENT_HOVER } else { theme::ACCENT };
        let r = rect.expand(if resp.hovered() { 1.0 } else { 0.0 });
        painter.rect_filled(r, egui::Rounding::same(rect.height() * 0.5), fill);
        let fg = Color32::from_rgb(8, 10, 9);

        // Glyphe + libellé mesurés puis centrés en bloc (pas d'offsets magiques) : on calcule
        // la largeur réelle de chaque galley et on dispose le groupe au centre de la pilule.
        let icon_fid = egui::FontId::proportional(16.0);
        let txt_fid = egui::FontId::proportional(14.0);
        let label = "Lire l'album";
        let gap = 8.0;
        let icon_galley =
            painter.layout_no_wrap(regular::PLAY.to_string(), icon_fid.clone(), fg);
        let txt_galley = painter.layout_no_wrap(label.to_string(), txt_fid.clone(), fg);
        let total_w = icon_galley.size().x + gap + txt_galley.size().x;
        let cy = rect.center().y;
        let start_x = rect.center().x - total_w * 0.5;
        painter.text(
            egui::pos2(start_x, cy),
            egui::Align2::LEFT_CENTER,
            regular::PLAY,
            icon_fid,
            fg,
        );
        painter.text(
            egui::pos2(start_x + icon_galley.size().x + gap, cy),
            egui::Align2::LEFT_CENTER,
            label,
            txt_fid,
            fg,
        );
    }
    resp
}
