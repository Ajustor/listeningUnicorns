use eframe::egui::{self, RichText};

use crate::action::{Action, View};
use crate::theme;

/// Dessine la sidebar de navigation + actions d'import. Pousse des `Action`.
pub fn show(ui: &mut egui::Ui, current: View, scan_status: &str, busy: bool, actions: &mut Vec<Action>) {
    ui.add_space(10.0);
    ui.label(RichText::new("🎵 Music Player").size(18.0).strong().color(theme::TEXT));
    ui.add_space(16.0);

    nav_item(ui, "📚  Bibliothèque", current == View::Library, || {
        actions.push(Action::Show(View::Library));
    });
    nav_item(ui, "💿  En lecture", current == View::NowPlaying, || {
        actions.push(Action::Show(View::NowPlaying));
    });

    ui.add_space(18.0);
    ui.label(RichText::new("IMPORT").size(11.0).color(theme::TEXT_DIM));
    ui.add_space(4.0);

    if ui.add_enabled(!busy, egui::Button::new("📂  Choisir un dossier…")).clicked() {
        actions.push(Action::PickFolderAndScan);
    }
    if ui.add_enabled(!busy, egui::Button::new("➕  Ajouter des fichiers…")).clicked() {
        actions.push(Action::PickFilesAndAdd);
    }
    if ui.add_enabled(!busy, egui::Button::new("📥  Importer (copie)…")).clicked() {
        actions.push(Action::PickFolderAndImportCopy);
    }
    if ui.add_enabled(!busy, egui::Button::new("📀  Importer un dossier comme album…")).clicked() {
        actions.push(Action::PickFolderAsAlbum);
    }
    if ui.add_enabled(!busy, egui::Button::new("🎶  Importer une playlist…")).clicked() {
        actions.push(Action::PickPlaylist);
    }

    ui.add_space(18.0);
    ui.label(RichText::new("SOURCES").size(11.0).color(theme::TEXT_DIM));
    ui.add_space(4.0);
    ui.label(RichText::new("• Local").color(theme::TEXT));
    ui.label(RichText::new("• YouTube Music — bientôt").color(theme::TEXT_DIM));

    if !scan_status.is_empty() {
        ui.add_space(12.0);
        ui.label(RichText::new(scan_status).size(11.0).color(theme::TEXT_DIM));
    }
}

fn nav_item(ui: &mut egui::Ui, label: &str, active: bool, mut on_click: impl FnMut()) {
    let color = if active { theme::ACCENT } else { theme::TEXT };
    let resp = ui.add(
        egui::Button::new(RichText::new(label).size(14.0).color(color))
            .frame(false)
            .min_size(egui::vec2(180.0, 26.0)),
    );
    if resp.clicked() {
        on_click();
    }
}
