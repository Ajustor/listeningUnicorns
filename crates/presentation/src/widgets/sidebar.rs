use eframe::egui::{self, RichText, Sense};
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

    if import_btn(ui, busy, &format!("{}  Choisir un dossier…", regular::FOLDER_OPEN)) {
        actions.push(Action::PickFolderAndScan);
    }
    if import_btn(ui, busy, &format!("{}  Ajouter des fichiers…", regular::FILE_PLUS)) {
        actions.push(Action::PickFilesAndAdd);
    }
    if import_btn(ui, busy, &format!("{}  Importer (copie)…", regular::COPY)) {
        actions.push(Action::PickFolderAndImportCopy);
    }
    if import_btn(ui, busy, &format!("{}  Importer comme album…", regular::DISC)) {
        actions.push(Action::PickFolderAsAlbum);
    }
    if import_btn(ui, busy, &format!("{}  Importer une playlist…", regular::PLAYLIST)) {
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

/// Bouton d'import pleine largeur, désactivé pendant une tâche. Renvoie `true` si cliqué.
fn import_btn(ui: &mut egui::Ui, busy: bool, label: &str) -> bool {
    let w = ui.available_width();
    ui.add_enabled(
        !busy,
        egui::Button::new(RichText::new(label).size(13.0))
            .min_size(egui::vec2(w, 32.0)),
    )
    .clicked()
}

fn nav_item(ui: &mut egui::Ui, label: &str, active: bool, mut on_click: impl FnMut()) {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), Sense::click());
    let painter = ui.painter_at(rect);
    if active {
        painter.rect_filled(rect, theme::ROUND, theme::ACCENT.linear_multiply(0.16));
    } else if resp.hovered() {
        painter.rect_filled(rect, theme::ROUND, theme::BG_ROW_HOVER);
    }
    let color = if active {
        theme::ACCENT
    } else if resp.hovered() {
        theme::TEXT
    } else {
        theme::TEXT_DIM
    };
    painter.text(
        rect.left_center() + egui::vec2(12.0, 0.0),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(14.5),
        color,
    );
    if resp.clicked() {
        on_click();
    }
    ui.add_space(2.0);
}
