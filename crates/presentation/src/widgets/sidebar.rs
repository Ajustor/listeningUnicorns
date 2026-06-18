use eframe::egui::{self, RichText};
use egui_phosphor::regular;

use crate::action::{Action, View};
use crate::theme;

/// Dessine la sidebar de navigation + actions d'import. Pousse des `Action`.
pub fn show(
    ui: &mut egui::Ui,
    current: View,
    scan_status: &str,
    busy: bool,
    youtube_available: bool,
    actions: &mut Vec<Action>,
) {
    ui.add_space(10.0);
    ui.label(RichText::new(format!("{}  Music Player", regular::MUSIC_NOTES)).size(18.0).strong().color(theme::TEXT));
    ui.add_space(16.0);

    nav_item(ui, &format!("{}  Bibliothèque", regular::MUSIC_NOTES), current == View::Library, || {
        actions.push(Action::Show(View::Library));
    });
    nav_item(ui, &format!("{}  En lecture", regular::VINYL_RECORD), current == View::NowPlaying, || {
        actions.push(Action::Show(View::NowPlaying));
    });
    if youtube_available {
        nav_item(ui, &format!("{}  YouTube Music", regular::YOUTUBE_LOGO), current == View::YouTube, || {
            actions.push(Action::Show(View::YouTube));
        });
    }

    ui.add_space(18.0);
    ui.label(RichText::new("IMPORT").size(11.0).color(theme::TEXT_DIM));
    ui.add_space(4.0);

    if ui.add_enabled(!busy, egui::Button::new(format!("{}  Choisir un dossier…", regular::FOLDER_OPEN))).clicked() {
        actions.push(Action::PickFolderAndScan);
    }
    if ui.add_enabled(!busy, egui::Button::new(format!("{}  Ajouter des fichiers…", regular::FILE_PLUS))).clicked() {
        actions.push(Action::PickFilesAndAdd);
    }
    if ui.add_enabled(!busy, egui::Button::new(format!("{}  Importer (copie)…", regular::COPY))).clicked() {
        actions.push(Action::PickFolderAndImportCopy);
    }
    if ui.add_enabled(!busy, egui::Button::new(format!("{}  Importer un dossier comme album…", regular::DISC))).clicked() {
        actions.push(Action::PickFolderAsAlbum);
    }
    if ui.add_enabled(!busy, egui::Button::new(format!("{}  Importer une playlist…", regular::PLAYLIST))).clicked() {
        actions.push(Action::PickPlaylist);
    }

    ui.add_space(18.0);
    ui.label(RichText::new("SOURCES").size(11.0).color(theme::TEXT_DIM));
    ui.add_space(4.0);
    ui.label(RichText::new("• Local").color(theme::TEXT));
    if youtube_available {
        ui.label(RichText::new("• YouTube Music").color(theme::TEXT));
    } else {
        ui.label(RichText::new("• YouTube Music — indisponible").color(theme::TEXT_DIM));
    }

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
