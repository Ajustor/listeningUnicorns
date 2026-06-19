use std::time::Duration;

use domain::entities::player_state::PlaybackStatus;
use eframe::egui::{self, RichText, Sense, TextureHandle};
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
    pub volume: f32,
}

fn fmt(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}", s / 60, s % 60)
}

pub fn show(ui: &mut egui::Ui, np: &NowPlaying, actions: &mut Vec<Action>) {
    let playing = np.status == PlaybackStatus::Playing;
    let angle = np.angle;

    // ── Géométrie ────────────────────────────────────────────────────────────────
    // On calcule d'abord le côté du disque et la hauteur estimée du bloc complet
    // (disque + titres + barre + contrôles + retour), pour CENTRER verticalement
    // (vertical_centered ne centre qu'en horizontal) et peindre le halo SOUS le bloc.
    let avail_w = ui.available_width();
    let avail_h = ui.available_height();
    // Disque : grand mais borné par la largeur ET la hauteur dispo (jamais d'overflow).
    let side = avail_w.min(340.0).min(avail_h * 0.46).max(160.0);

    // Espacements verticaux du bloc (réutilisés pour l'estimation de hauteur).
    const SP_AFTER_DISC: f32 = 26.0;
    const SP_AFTER_TITLE: f32 = 24.0;
    const SP_AFTER_BAR: f32 = 26.0;
    const SP_AFTER_CTRL: f32 = 20.0;
    const SP_AFTER_VOL: f32 = 16.0;
    // Hauteurs estimées des éléments texte/contrôles.
    let titles_h = 30.0 + 4.0 + 22.0; // titre + interligne + sous-titre (idem état vide)
    let bar_h = 18.0;
    let ctrl_h = 64.0;
    let vol_h = 18.0;
    let back_h = 30.0;
    // egui insère un item_spacing.y entre CHAQUE élément empilé : on l'ajoute pour un
    // centrage réellement optique (sinon le bloc remonte d'environ 6 px par interstice).
    let isp = ui.spacing().item_spacing.y;
    let block_h = side
        + SP_AFTER_DISC
        + titles_h
        + SP_AFTER_TITLE
        + bar_h
        + SP_AFTER_BAR
        + ctrl_h
        + SP_AFTER_CTRL
        + vol_h
        + SP_AFTER_VOL
        + back_h
        + isp * 10.0;

    // Marge haute pour centrer verticalement (jamais collé tout en haut).
    let top_pad = ((avail_h - block_h) * 0.5).max(8.0);

    // ── Halo ambiant en fond ──────────────────────────────────────────────────────
    // Rempli toute la zone et descend vers le bas : l'espace autour du disque n'est plus
    // du noir mort mais un dégradé teinté accent. Centré légèrement sous le disque pour
    // habiter aussi le bas (titres/contrôles). Doux au repos, présent en lecture.
    let area = ui.max_rect();
    let glow_center = egui::pos2(area.center().x, area.top() + top_pad + side * 0.70);
    let intensity = if playing { 1.0 } else { 0.5 };
    turntable::draw_ambient(ui, area, glow_center, intensity);

    // ── Bloc centré ───────────────────────────────────────────────────────────────
    ui.vertical_centered(|ui| {
        ui.add_space(top_pad);

        // Platine (vinyle + pochette tournante).
        let (rect, _) = ui.allocate_exact_size(egui::vec2(side, side), Sense::hover());
        turntable::draw(ui, rect, np.cover.as_ref(), angle, playing);

        ui.add_space(SP_AFTER_DISC);

        // Titres, ou état vide élégant (deux lignes, même rythme vertical).
        match &np.title {
            Some((t, artist, album)) => {
                ui.label(RichText::new(t).size(24.0).strong().color(theme::TEXT));
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!("{artist} — {album}"))
                        .size(14.0)
                        .color(theme::TEXT_DIM),
                );
            }
            None => {
                ui.label(
                    RichText::new("Aucune piste en cours")
                        .size(20.0)
                        .strong()
                        .color(theme::TEXT),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Choisissez un morceau dans la bibliothèque")
                        .size(13.0)
                        .color(theme::TEXT_DIM),
                );
            }
        }

        ui.add_space(SP_AFTER_TITLE);

        // Barre de progression (largeur alignée sur le disque).
        progress_bar(ui, np, side, actions);

        ui.add_space(SP_AFTER_BAR);

        // Contrôles centrés : précédent / lecture-pause (helper partagé) / suivant.
        let play_d = 64.0;
        let skip_d = 48.0;
        let gap = 18.0;
        let group_w = play_d + 2.0 * skip_d + 2.0 * gap;
        ui.horizontal(|ui| {
            let pad = ((ui.available_width() - group_w) * 0.5).max(0.0);
            ui.add_space(pad);

            if skip_button(ui, regular::SKIP_BACK, skip_d, play_d).clicked() {
                actions.push(Action::Prev);
            }
            ui.add_space(gap);
            // Bouton vert circulaire lecture/pause — helper partagé (contrat).
            if crate::widgets::player_bar::play_button(ui, playing, play_d).clicked() {
                actions.push(Action::TogglePlay);
            }
            ui.add_space(gap);
            if skip_button(ui, regular::SKIP_FORWARD, skip_d, play_d).clicked() {
                actions.push(Action::Next);
            }
        });

        ui.add_space(SP_AFTER_CTRL);

        // Réglage du volume (la barre du bas est masquée dans cette vue).
        volume_control(ui, np.volume, actions);

        ui.add_space(SP_AFTER_VOL);

        // Retour bibliothèque, discret (sans cadre).
        if ui
            .add(
                egui::Button::new(
                    RichText::new(format!("{}  Bibliothèque", regular::ARROW_LEFT))
                        .size(13.0)
                        .color(theme::TEXT_DIM),
                )
                .frame(false),
            )
            .clicked()
        {
            actions.push(Action::Show(crate::action::View::Library));
        }
    });

    // Animation fluide pendant la lecture (rotation du disque + halo vivant).
    if playing {
        ui.ctx().request_repaint();
    }
}

/// Barre de progression : temps écoulé | piste pilule arrondie (rail + remplissage accent
/// + pastille déplaçable, visible au survol/drag) | durée totale. Largeur totale ≈ `width`.
fn progress_bar(ui: &mut egui::Ui, np: &NowPlaying, width: f32, actions: &mut Vec<Action>) {
    let dur = np.duration.as_secs_f32().max(1.0);
    let ratio = (np.position.as_secs_f32() / dur).clamp(0.0, 1.0);

    ui.horizontal(|ui| {
        // Centre la rangée de largeur fixe dans l'espace dispo.
        let pad = ((ui.available_width() - width) * 0.5).max(0.0);
        ui.add_space(pad);

        ui.spacing_mut().item_spacing.x = 10.0;
        ui.label(RichText::new(fmt(np.position)).size(12.0).color(theme::TEXT_DIM));

        // Piste interactive. On réserve un peu de hauteur pour la pastille au survol.
        let track_w = (width - 96.0).max(40.0);
        let h = 16.0;
        let (rect, resp) =
            ui.allocate_exact_size(egui::vec2(track_w, h), Sense::click_and_drag());
        let painter = ui.painter_at(rect);

        // Rail : pilule arrondie centrée verticalement.
        let track_h = 6.0;
        let track = egui::Rect::from_center_size(rect.center(), egui::vec2(rect.width(), track_h));
        let pill = egui::Rounding::same(track_h * 0.5);
        painter.rect_filled(track, pill, theme::BG_ELEV);

        // Remplissage accent (au moins la hauteur du rail pour que la calotte ronde apparaisse).
        let filled_w = track.width() * ratio;
        if filled_w > 0.5 {
            painter.rect_filled(
                egui::Rect::from_min_size(track.min, egui::vec2(filled_w.max(track_h), track_h)),
                pill,
                theme::ACCENT,
            );
        }

        // Pastille au point de lecture, visible au survol/drag (état au repos épuré).
        let hot = resp.hovered() || resp.dragged();
        if hot {
            let knob_r = 7.0;
            // Clamp pour que la pastille ne déborde jamais des extrémités du rail.
            let knob_x = (track.left() + filled_w).clamp(track.left() + knob_r, track.right() - knob_r);
            let knob_c = egui::pos2(knob_x, track.center().y);
            painter.circle_filled(knob_c, knob_r + 3.0, theme::ACCENT.gamma_multiply(0.25));
            painter.circle_filled(knob_c, knob_r, theme::TEXT);
            painter.circle_stroke(knob_c, knob_r, egui::Stroke::new(1.0, theme::ACCENT));
        }

        // Seek au clic / drag.
        if resp.clicked() || resp.dragged() {
            if let Some(p) = resp.interact_pointer_pos() {
                let rr = ((p.x - track.left()) / track.width()).clamp(0.0, 1.0);
                actions.push(Action::Seek(Duration::from_secs_f32(rr * dur)));
            }
        }

        ui.label(RichText::new(fmt(np.duration)).size(12.0).color(theme::TEXT_DIM));
    });
}

/// Bouton « saut » circulaire discret (précédent / suivant), assorti au bouton play central.
/// Un fond rond apparaît au survol => affordance claire, sans encombrer l'état au repos.
/// Réglage du volume sur l'écran lecteur : icône haut-parleur (selon le niveau) + piste pilule
/// avec remplissage accent et pastille au survol/glisser (même langage que la barre de
/// progression). Clic/glisser → `Action::SetVolume(0..1)`.
fn volume_control(ui: &mut egui::Ui, volume: f32, actions: &mut Vec<Action>) {
    let v = volume.clamp(0.0, 1.0);
    let glyph = if v <= 0.001 {
        regular::SPEAKER_X
    } else if v < 0.5 {
        regular::SPEAKER_LOW
    } else {
        regular::SPEAKER_HIGH
    };
    let icon_w = 22.0;
    let gap = 8.0;
    let slider_w = 170.0;
    let total = icon_w + gap + slider_w;

    ui.horizontal(|ui| {
        let pad = ((ui.available_width() - total) * 0.5).max(0.0);
        ui.add_space(pad);

        // Icône haut-parleur (indicateur de niveau).
        let (ir, _) = ui.allocate_exact_size(egui::vec2(icon_w, 18.0), Sense::hover());
        ui.painter_at(ir).text(
            ir.center(),
            egui::Align2::CENTER_CENTER,
            glyph,
            egui::FontId::proportional(16.0),
            theme::TEXT_DIM,
        );
        ui.add_space(gap);

        // Piste interactive (pilule).
        let (rect, resp) =
            ui.allocate_exact_size(egui::vec2(slider_w, 18.0), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        let track_h = 6.0;
        let track = egui::Rect::from_center_size(rect.center(), egui::vec2(rect.width(), track_h));
        let pill = egui::Rounding::same(track_h * 0.5);
        painter.rect_filled(track, pill, theme::BG_ELEV);

        let filled_w = track.width() * v;
        if filled_w > 0.5 {
            painter.rect_filled(
                egui::Rect::from_min_size(track.min, egui::vec2(filled_w.max(track_h), track_h)),
                pill,
                theme::ACCENT,
            );
        }

        if resp.hovered() || resp.dragged() {
            let knob_r = 7.0;
            let knob_x =
                (track.left() + filled_w).clamp(track.left() + knob_r, track.right() - knob_r);
            let kc = egui::pos2(knob_x, track.center().y);
            painter.circle_filled(kc, knob_r + 3.0, theme::ACCENT.gamma_multiply(0.25));
            painter.circle_filled(kc, knob_r, theme::TEXT);
            painter.circle_stroke(kc, knob_r, egui::Stroke::new(1.0, theme::ACCENT));
        }

        if resp.clicked() || resp.dragged() {
            if let Some(p) = resp.interact_pointer_pos() {
                let nv = ((p.x - track.left()) / track.width()).clamp(0.0, 1.0);
                actions.push(Action::SetVolume(nv));
            }
        }
    });
}

fn skip_button(ui: &mut egui::Ui, glyph: &str, diameter: f32, row_h: f32) -> egui::Response {
    // Hauteur de boîte = hauteur de la rangée (= bouton play) : dans une rangée horizontale egui
    // ne recentre pas les items déjà posés quand un item plus grand l'agrandit. Des hauteurs
    // identiques garantissent un alignement vertical parfait des trois contrôles.
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(diameter, row_h), Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter_at(rect);
        if resp.hovered() {
            painter.circle_filled(rect.center(), diameter * 0.5, theme::BG_ELEV);
        }
        let col = if resp.hovered() { theme::TEXT } else { theme::TEXT_DIM };
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            glyph,
            egui::FontId::proportional(22.0),
            col,
        );
    }
    resp
}
