use eframe::egui::{self, Color32};
use egui_phosphor;

// Palette — sombre, profonde, avec un vert « lecture » comme accent.
pub const ACCENT: Color32 = Color32::from_rgb(29, 185, 84);
pub const ACCENT_HOVER: Color32 = Color32::from_rgb(46, 204, 102);
pub const TEXT: Color32 = Color32::from_rgb(238, 238, 240);
pub const TEXT_DIM: Color32 = Color32::from_rgb(162, 162, 168);
pub const BG_APP: Color32 = Color32::from_rgb(16, 16, 18);
pub const BG_PANEL: Color32 = Color32::from_rgb(23, 23, 26);
pub const BG_SIDEBAR: Color32 = Color32::from_rgb(11, 11, 13);
pub const BG_ELEV: Color32 = Color32::from_rgb(34, 34, 38);
pub const BG_ROW_HOVER: Color32 = Color32::from_rgb(42, 42, 47);
pub const BG_ROW_ACTIVE: Color32 = Color32::from_rgb(27, 50, 34);
/// Bordure discrète pour séparer les surfaces élevées.
pub const STROKE: Color32 = Color32::from_rgb(48, 48, 54);

pub const ROUND: f32 = 10.0;

/// Applique un style sombre homogène (couleurs, arrondis, espacements, états des widgets).
pub fn apply(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    ctx.set_fonts(fonts);

    let mut style = (*ctx.style()).clone();
    let mut v = egui::Visuals::dark();

    // Surfaces
    v.panel_fill = BG_APP;
    v.window_fill = BG_PANEL;
    v.window_stroke = egui::Stroke::new(1.0, STROKE);
    v.window_rounding = egui::Rounding::same(12.0);
    v.extreme_bg_color = Color32::from_rgb(13, 13, 15); // fond des champs de saisie
    v.faint_bg_color = Color32::from_rgb(30, 30, 34);
    v.override_text_color = Some(TEXT);
    v.popup_shadow = egui::epaint::Shadow {
        offset: egui::vec2(0.0, 4.0),
        blur: 16.0,
        spread: 0.0,
        color: Color32::from_black_alpha(120),
    };

    // Sélection (texte + selectable_label) à l'accent.
    v.selection.bg_fill = ACCENT.linear_multiply(0.45);
    v.selection.stroke = egui::Stroke::new(1.0, ACCENT);
    v.hyperlink_color = ACCENT;

    let rounding = egui::Rounding::same(ROUND);
    let w = &mut v.widgets;

    // Au repos : surfaces neutres, texte clair, pas de bordure dure.
    w.noninteractive.rounding = rounding;
    w.noninteractive.bg_stroke = egui::Stroke::new(1.0, STROKE);
    w.noninteractive.fg_stroke = egui::Stroke::new(1.0, TEXT_DIM);

    w.inactive.rounding = rounding;
    w.inactive.bg_fill = BG_ELEV;
    w.inactive.weak_bg_fill = BG_ELEV;
    w.inactive.bg_stroke = egui::Stroke::NONE;
    w.inactive.fg_stroke = egui::Stroke::new(1.0, TEXT);

    // Survol : surface légèrement plus claire + léger liseré.
    w.hovered.rounding = rounding;
    w.hovered.bg_fill = BG_ROW_HOVER;
    w.hovered.weak_bg_fill = BG_ROW_HOVER;
    w.hovered.bg_stroke = egui::Stroke::new(1.0, STROKE);
    w.hovered.fg_stroke = egui::Stroke::new(1.0, TEXT);
    w.hovered.expansion = 1.0;

    // Pressé / actif : teinté accent.
    w.active.rounding = rounding;
    w.active.bg_fill = ACCENT.linear_multiply(0.30);
    w.active.weak_bg_fill = ACCENT.linear_multiply(0.30);
    w.active.bg_stroke = egui::Stroke::new(1.0, ACCENT);
    w.active.fg_stroke = egui::Stroke::new(1.5, TEXT);

    // Coché / ouvert.
    w.open.rounding = rounding;
    w.open.bg_fill = BG_ELEV;
    w.open.weak_bg_fill = BG_ELEV;

    style.visuals = v;

    // Espacements — un peu plus généreux pour aérer.
    style.spacing.item_spacing = egui::vec2(9.0, 9.0);
    style.spacing.button_padding = egui::vec2(12.0, 7.0);
    style.spacing.menu_margin = egui::Margin::same(6.0);
    style.spacing.scroll = egui::style::ScrollStyle {
        bar_width: 8.0,
        floating: true,
        ..egui::style::ScrollStyle::solid()
    };

    // Lisibilité : corps de texte légèrement agrandi.
    use egui::{FontFamily, FontId, TextStyle};
    style.text_styles = [
        (TextStyle::Heading, FontId::new(20.0, FontFamily::Proportional)),
        (TextStyle::Body, FontId::new(14.5, FontFamily::Proportional)),
        (TextStyle::Button, FontId::new(14.0, FontFamily::Proportional)),
        (TextStyle::Small, FontId::new(11.0, FontFamily::Proportional)),
        (TextStyle::Monospace, FontId::new(13.0, FontFamily::Monospace)),
    ]
    .into();

    ctx.set_style(style);
}
