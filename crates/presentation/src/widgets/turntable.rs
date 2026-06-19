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

/// Dégradé radial « faux » via un éventail de triangles : 1 sommet central de couleur
/// `inner` + N sommets de bord de couleur `edge`. La couleur est interpolée par sommet
/// (egui n'a pas de gradient natif). Sert au corps mat du vinyle, au halo de fond
/// (`draw_ambient`) et au placeholder de pochette.
///
/// Important : pour un fondu vers le « rien », passer `edge = Color32::TRANSPARENT`.
/// egui interpole en couleur prémultipliée ; un `from_rgba_unmultiplied(r,g,b,0)` garderait
/// le RGB et laisserait fuir une teinte sur le bord (faux liseré). `TRANSPARENT` (0,0,0,0)
/// est déjà prémultiplié et se fond proprement.
fn draw_radial(painter: &egui::Painter, center: Pos2, radius: f32, inner: Color32, edge: Color32) {
    const N: usize = 96; // assez de segments pour un cercle/halo lisse, sans facettes visibles
    let mut mesh = Mesh::default(); // texture par défaut (blanche) : couleur pure par sommet
    mesh.vertices.push(Vertex {
        pos: center,
        uv: egui::epaint::WHITE_UV,
        color: inner,
    });
    for i in 0..N {
        let phi = i as f32 / N as f32 * std::f32::consts::TAU;
        let p = center + radius * egui::vec2(phi.cos(), phi.sin());
        mesh.vertices.push(Vertex {
            pos: p,
            uv: egui::epaint::WHITE_UV,
            color: edge,
        });
    }
    for i in 0..N {
        mesh.add_triangle(0, 1 + i as u32, 1 + ((i + 1) % N) as u32);
    }
    painter.add(mesh);
}

/// Halo ambiant teinté accent, peint sur toute la zone `area`, centré sur `center`
/// (le centre du disque). `intensity` (0..1) module l'opacité : fort en lecture, doux au
/// repos. Rempli l'espace autour du disque au lieu de laisser du noir mort, ce qui équilibre
/// la composition verticalement. Appelé par la vue AVANT `draw`.
///
/// Le centre est teinté accent ; le bord est TRANSPARENT (fondu propre, sans liseré vert).
pub fn draw_ambient(ui: &egui::Ui, area: Rect, center: Pos2, intensity: f32) {
    let painter = ui.painter_at(area);
    let i = intensity.clamp(0.0, 1.0);
    let (r, g, b) = (theme::ACCENT.r(), theme::ACCENT.g(), theme::ACCENT.b());
    let glow_r = area.width().max(area.height()) * 0.95;

    // Couche large et très diffuse.
    draw_radial(
        &painter,
        center,
        glow_r,
        Color32::from_rgba_unmultiplied(r, g, b, (24.0 * i) as u8),
        Color32::TRANSPARENT,
    );
    // Couche resserrée, plus dense : un cœur lumineux.
    draw_radial(
        &painter,
        center,
        glow_r * 0.55,
        Color32::from_rgba_unmultiplied(r, g, b, (40.0 * i) as u8),
        Color32::TRANSPARENT,
    );
}

/// Dessine la platine (vinyle mat + pochette ronde tournante) dans `rect`.
///
/// Corrige les défauts diagnostiqués :
/// - DISQUE INVISIBLE : le corps du vinyle est un dégradé radial gris (cœur rgb(40,40,46)
///   -> bord rgb(28,28,33)), nettement au-dessus de `BG_APP` rgb(16,16,18), posé sur une
///   ombre douce et ceinturé d'un liseré net : il se lit comme un objet solide.
/// - LIGNE PARASITE : supprimée. La rotation est rendue par la pochette (ou la note au
///   repos) et, en lecture, par un reflet doux balayant le bord (fondu en cloche).
/// - VIDE : combiné à `draw_ambient` (appelé par la vue), l'espace alentour est habité.
pub fn draw(ui: &egui::Ui, rect: Rect, cover: Option<&TextureHandle>, angle: f32, playing: bool) {
    let painter = ui.painter_at(rect);
    let center = rect.center();
    // Rayon RÉDUIT pour que l'ombre portée (jusqu'à 1,13·rayon) tienne ENTIÈREMENT dans le
    // rect : `ui.painter_at(rect)` clippe au rect, donc un disque trop grand voyait son ombre
    // coupée en carré (arcs/cassures visibles). 0,42·côté laisse la place à l'ombre.
    let radius = rect.width().min(rect.height()) * 0.42;
    // Pochette généreuse : presque la moitié du disque (sans cacher les sillons).
    let label_r = radius * 0.46;

    // 1) Ombre portée douce : nombreuses couches fines (anneau 1,0·R → 1,13·R), alpha qui
    //    s'accumule vers le bord du disque. Beaucoup de couches => fondu lisse, sans bandes.
    //    Léger biais vers le bas (lumière zénithale) pour « poser » le disque.
    const SHADOW_LAYERS: usize = 20;
    for k in 0..SHADOW_LAYERS {
        let t = k as f32 / (SHADOW_LAYERS - 1) as f32; // 0 (large/diffus) -> 1 (serré/dense)
        let r = radius * (1.13 - 0.13 * t);
        let a = (3.0 + 8.0 * t) as u8; // 3..11 : empilement doux, pas de marche visible
        painter.circle_filled(
            center + egui::vec2(0.0, radius * 0.035),
            r,
            Color32::from_black_alpha(a),
        );
    }

    // 2) Corps mat du vinyle : dégradé radial gris, cœur clair -> bord sombre.
    //    Le bord (28,28,33) reste clairement au-dessus de BG_APP même sans le liseré.
    draw_radial(
        &painter,
        center,
        radius,
        Color32::from_rgb(40, 40, 46),
        Color32::from_rgb(28, 28, 33),
    );

    // 3) Sillons concentriques fins, du label au bord. Alternance d'alpha => grain « vinyle ».
    let groove_start = label_r + radius * 0.04;
    let groove_end = radius * 0.97;
    const GROOVES: usize = 22;
    for i in 0..GROOVES {
        let t = i as f32 / (GROOVES - 1) as f32;
        let r = groove_start + (groove_end - groove_start) * t;
        let a = if i % 2 == 0 { 13 } else { 7 };
        painter.circle_stroke(center, r, Stroke::new(1.0, Color32::from_white_alpha(a)));
    }

    // 4) Reflet doux balayant le bord (uniquement en lecture) : court arc clair fondu en
    //    cloche => intentionnel, ne peut jamais se lire comme une ligne fixe.
    if playing {
        draw_sheen(&painter, center, groove_start, groove_end, angle);
    }

    // 5) Liseré net du disque (clair) + fin liseré sombre interne => galbe d'objet solide.
    painter.circle_stroke(center, radius, Stroke::new(1.5, Color32::from_rgb(60, 62, 70)));
    painter.circle_stroke(center, radius - 1.5, Stroke::new(1.0, Color32::from_black_alpha(90)));

    // 6) Pochette ronde au centre (le label), tournante.
    match cover {
        Some(tex) => draw_rotated_disc(&painter, center, label_r, tex, angle),
        None => {
            // État vide élégant : dégradé radial doux + note de musique centrée.
            draw_radial(
                &painter,
                center,
                label_r,
                Color32::from_rgb(48, 48, 54),
                Color32::from_rgb(30, 30, 34),
            );
            painter.text(
                center,
                egui::Align2::CENTER_CENTER,
                regular::MUSIC_NOTE,
                egui::FontId::proportional(label_r * 0.8),
                theme::TEXT_DIM,
            );
        }
    }

    // 7) Cadre du label : anneau sombre (cache la jointure) + fin liseré clair interne ;
    //    halo accent doux en lecture (cohérent avec le glow de fond).
    painter.circle_stroke(center, label_r + 3.0, Stroke::new(6.0, Color32::from_rgb(18, 18, 21)));
    painter.circle_stroke(center, label_r, Stroke::new(1.5, Color32::from_white_alpha(16)));
    if playing {
        painter.circle_stroke(
            center,
            label_r + 7.0,
            Stroke::new(2.0, theme::ACCENT.gamma_multiply(0.32)),
        );
    }

    // 8) Broche / trou central, avec un fin contour clair pour le relief.
    let spindle = radius * 0.03;
    painter.circle_filled(center, spindle, Color32::from_rgb(8, 8, 10));
    painter.circle_stroke(center, spindle, Stroke::new(1.0, Color32::from_white_alpha(22)));
}

/// Reflet doux balayant le bord du vinyle : un ruban (quad-strip) le long d'un court arc,
/// dont l'opacité suit une cloche sinusoïdale (0 aux extrémités, max au centre). Donne
/// l'impression d'un reflet lumineux qui tourne, sans jamais ressembler à une ligne fixe.
fn draw_sheen(painter: &egui::Painter, center: Pos2, r_in: f32, r_out: f32, angle: f32) {
    const N: usize = 18; // segments de l'arc
    let half_span = 0.55_f32; // demi-largeur angulaire de l'arc (radians)
    let peak_alpha = 40.0_f32; // intensité max (sur 255) : perceptible mais discrète
    let mut mesh = Mesh::default();

    for i in 0..=N {
        let t = i as f32 / N as f32; // 0..1 le long de l'arc
        let phi = angle - half_span + t * (2.0 * half_span);
        let fade = (std::f32::consts::PI * t).sin(); // cloche : 0 -> 1 -> 0
        let dir = egui::vec2(phi.cos(), phi.sin());
        // Reflet plus marqué vers l'extérieur (bord brillant) qu'à l'intérieur.
        let a_out = (peak_alpha * fade) as u8;
        let a_in = (peak_alpha * fade * 0.30) as u8;
        mesh.vertices.push(Vertex {
            pos: center + r_in * dir,
            uv: egui::epaint::WHITE_UV,
            color: Color32::from_white_alpha(a_in),
        });
        mesh.vertices.push(Vertex {
            pos: center + r_out * dir,
            uv: egui::epaint::WHITE_UV,
            color: Color32::from_white_alpha(a_out),
        });
    }
    for i in 0..N {
        let base = (i * 2) as u32;
        mesh.add_triangle(base, base + 1, base + 2);
        mesh.add_triangle(base + 1, base + 3, base + 2);
    }
    painter.add(mesh);
}

/// Dessine un disque texturé en faisant tourner la texture (UV fixes, positions pivotées).
fn draw_rotated_disc(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    tex: &TextureHandle,
    angle: f32,
) {
    const N: usize = 64;
    let mut mesh = Mesh::with_texture(tex.id());
    // Sommet central.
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
