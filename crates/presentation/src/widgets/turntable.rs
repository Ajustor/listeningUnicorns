use std::time::Duration;

use eframe::egui::epaint::{Mesh, Vertex};
use eframe::egui::{self, Color32, Pos2, Rect, Stroke, TextureHandle};

use crate::theme;

/// Angle de rotation (radians) pour un temps de lecture écoulé et une vitesse en tours/min.
/// `position` gèle naturellement en pause (l'audio ne progresse plus) => la platine se fige.
pub fn rotation_angle(elapsed: Duration, rpm: f32) -> f32 {
    let revs = elapsed.as_secs_f32() * (rpm / 60.0);
    (revs * std::f32::consts::TAU).rem_euclid(std::f32::consts::TAU)
}

/// Dessine la platine (vinyle + pochette ronde tournante) dans `rect`.
/// `cover` = texture de la pochette ; `angle` = rotation courante (radians).
pub fn draw(ui: &egui::Ui, rect: Rect, cover: Option<&TextureHandle>, angle: f32, playing: bool) {
    let painter = ui.painter_at(rect);
    let center = rect.center();
    let radius = rect.width().min(rect.height()) * 0.5;

    // Corps du vinyle
    painter.circle_filled(center, radius, Color32::from_rgb(15, 15, 15));
    // Sillons concentriques
    for i in 1..=7 {
        let r = radius * (0.45 + 0.07 * i as f32);
        if r < radius {
            painter.circle_stroke(center, r, Stroke::new(1.0, Color32::from_rgb(30, 30, 30)));
        }
    }

    // Pochette ronde au centre (label), tournante
    let label_r = radius * 0.42;
    match cover {
        Some(tex) => draw_rotated_disc(&painter, center, label_r, tex, angle),
        None => {
            painter.circle_filled(center, label_r, theme::BG_ELEV);
            painter.text(
                center,
                egui::Align2::CENTER_CENTER,
                "♪",
                egui::FontId::proportional(label_r),
                theme::TEXT_DIM,
            );
        }
    }
    // Trou central
    painter.circle_filled(center, radius * 0.03, Color32::from_rgb(5, 5, 5));

    // Repère tournant (rend la rotation visible même sans pochette)
    let marker = center + radius * 0.62 * egui::vec2(angle.cos(), angle.sin());
    let marker_color = if playing { theme::ACCENT } else { theme::TEXT_DIM };
    painter.circle_filled(marker, radius * 0.02, marker_color);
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
    use std::time::Duration;

    #[test]
    fn rotation_angle_half_turn_at_60rpm_half_second() {
        let a = rotation_angle(Duration::from_millis(500), 60.0);
        assert!((a - std::f32::consts::PI).abs() < 1e-3, "got {a}");
    }

    #[test]
    fn rotation_angle_wraps_full_turn_to_zero() {
        let a = rotation_angle(Duration::from_secs(1), 60.0); // 1 tour
        assert!(a < 1e-3, "got {a}");
    }
}
