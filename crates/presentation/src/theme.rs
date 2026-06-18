use eframe::egui::{self, Color32};
use egui_phosphor;

pub const ACCENT: Color32 = Color32::from_rgb(29, 185, 84);
pub const TEXT: Color32 = Color32::from_rgb(235, 235, 235);
pub const TEXT_DIM: Color32 = Color32::from_rgb(160, 160, 160);
pub const BG_APP: Color32 = Color32::from_rgb(18, 18, 18);
pub const BG_PANEL: Color32 = Color32::from_rgb(24, 24, 24);
pub const BG_SIDEBAR: Color32 = Color32::from_rgb(12, 12, 12);
pub const BG_ELEV: Color32 = Color32::from_rgb(32, 32, 32);
pub const BG_ROW_HOVER: Color32 = Color32::from_rgb(40, 40, 40);
pub const BG_ROW_ACTIVE: Color32 = Color32::from_rgb(28, 48, 28);
pub const ROUND: f32 = 8.0;

/// Applique un style sombre homogène (arrondis, espacements).
pub fn apply(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    ctx.set_fonts(fonts);

    let mut style = (*ctx.style()).clone();
    style.visuals = egui::Visuals::dark();
    style.visuals.panel_fill = BG_APP;
    style.visuals.window_fill = BG_PANEL;
    style.visuals.override_text_color = Some(TEXT);
    style.visuals.widgets.inactive.rounding = egui::Rounding::same(ROUND);
    style.visuals.widgets.hovered.rounding = egui::Rounding::same(ROUND);
    style.visuals.widgets.active.rounding = egui::Rounding::same(ROUND);
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(10.0, 6.0);
    ctx.set_style(style);
}
