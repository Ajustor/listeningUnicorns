use eframe::egui::epaint::{Mesh, Vertex};
use eframe::egui::{self, Color32, Pos2, Rect, Stroke, TextureHandle};
use egui_phosphor::regular;

use crate::theme;

/// Fait avancer l'angle (radians) de `dt` secondes à `rpm` tours/min, avec wrap modulo 2π.
/// Appelée par frame uniquement en lecture => rotation fluide ; gel naturel en pause (pas d'appel).
pub fn advance_angle(angle: f32, dt: f32, rpm: f32) -> f32 {
    let delta = dt * (rpm / 60.0) * std::f32::consts::TAU;
    (angle + delta).rem_euclid(std::f32::consts::TAU)
}

/// Dessine la platine (vinyle + pochette ronde tournante) dans `rect`.
pub fn draw(ui: &egui::Ui, rect: Rect, cover: Option<&TextureHandle>, angle: f32, playing: bool) {
    let painter = ui.painter_at(rect);
    let center = rect.center();
    let radius = rect.width().min(rect.height()) * 0.5;
    let label_r = radius * 0.42;
    let dir = egui::vec2(angle.cos(), angle.sin());

    // Corps du vinyle
    painter.circle_filled(center, radius, Color32::from_rgb(15, 15, 15));
    // Sillons concentriques
    for i in 1..=7 {
        let r = radius * (0.45 + 0.07 * i as f32);
        if r < radius {
            painter.circle_stroke(center, r, Stroke::new(1.0, Color32::from_rgb(30, 30, 30)));
        }
    }
    // Reflet radial tournant sur le vinyle (rend la rotation visible même sans pochette)
    painter.line_segment(
        [center + label_r * dir, center + radius * 0.97 * dir],
        Stroke::new(2.0, Color32::from_white_alpha(26)),
    );

    // Pochette ronde au centre (label), tournante
    match cover {
        Some(tex) => draw_rotated_disc(&painter, center, label_r, tex, angle),
        None => {
            painter.circle_filled(center, label_r, theme::BG_ELEV);
            painter.text(
                center,
                egui::Align2::CENTER_CENTER,
                regular::MUSIC_NOTE,
                egui::FontId::proportional(label_r),
                theme::TEXT_DIM,
            );
        }
    }
    // Anneau net autour du label (ancre le centre qui tourne avec le disque)
    painter.circle_stroke(center, label_r, Stroke::new(1.5, Color32::from_rgb(55, 55, 55)));
    // Trou central
    painter.circle_filled(center, radius * 0.03, Color32::from_rgb(5, 5, 5));
    // Glint tournant au bord (repère net de rotation)
    let glint = center + radius * 0.82 * dir;
    let glint_color = if playing { theme::ACCENT } else { theme::TEXT_DIM };
    painter.circle_filled(glint, radius * 0.02, glint_color);
}

/// Dessine un disque texturé en faisant tourner la texture (UV fixes, positions pivotées).
fn draw_rotated_disc(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    tex: &TextureHandle,
    angle: f32,
) {
    const N: usize = 48;
    let mut mesh = Mesh::with_texture(tex.id());
    // Sommet central
    mesh.vertices.push(Vertex {
        pos: center,
        uv: egui::pos2(0.5, 0.5),
        color: Color32::WHITE,
    });
    for i in 0..N {
        let phi = i as f32 / N as f32 * std::f32::consts::TAU;
        // UV fixé au matériau (phi) ; position pivotée de `angle` => l'image tourne.
        let uv = egui::pos2(0.5 + 0.5 * phi.cos(), 0.5 + 0.5 * phi.sin());
        let p = center + radius * egui::vec2((phi + angle).cos(), (phi + angle).sin());
        mesh.vertices.push(Vertex { pos: p, uv, color: Color32::WHITE });
    }
    for i in 0..N {
        let a = 0u32;
        let b = 1 + i as u32;
        let c = 1 + ((i + 1) % N) as u32;
        mesh.add_triangle(a, b, c);
    }
    painter.add(mesh);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advance_angle_zero_dt_unchanged() {
        assert_eq!(advance_angle(1.2, 0.0, 33.3), 1.2);
    }

    #[test]
    fn advance_angle_accumulates_half_turn() {
        // 60 rpm = 1 tour/s ; 0,5 s => π
        let a = advance_angle(0.0, 0.5, 60.0);
        assert!((a - std::f32::consts::PI).abs() < 1e-3, "got {a}");
    }

    #[test]
    fn advance_angle_wraps_full_turn() {
        let a = advance_angle(0.0, 1.0, 60.0); // un tour complet => ~0
        assert!(a < 1e-3, "got {a}");
    }
}
