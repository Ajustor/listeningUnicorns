use eframe::egui::{self, Color32, RichText, Sense};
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

/// Navigation compacte pour écran étroit (mobile) : onglets « pastille » + menu « Importer ».
/// Destinée à un `TopBottomPanel::top`. Pousse exactement les mêmes `Action` que `show`.
pub fn show_compact(
    ui: &mut egui::Ui,
    current: View,
    scan_status: &str,
    busy: bool,
    youtube_available: bool,
    actions: &mut Vec<Action>,
) {
    ui.horizontal_wrapped(|ui| {
        if compact_nav(ui, &format!("{}  Bibliothèque", regular::MUSIC_NOTES), current == View::Library) {
            actions.push(Action::Show(View::Library));
        }
        if compact_nav(ui, &format!("{}  Lecture", regular::VINYL_RECORD), current == View::NowPlaying) {
            actions.push(Action::Show(View::NowPlaying));
        }
        if youtube_available
            && compact_nav(ui, &format!("{}  YouTube", regular::YOUTUBE_LOGO), current == View::YouTube)
        {
            actions.push(Action::Show(View::YouTube));
        }

        // Menu « Importer » aligné à droite (regroupe les 5 actions d'import).
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.menu_button(format!("{}  Importer", regular::FOLDER_OPEN), |ui| {
                ui.set_min_width(230.0);
                if menu_item(ui, busy, &format!("{}  Choisir un dossier…", regular::FOLDER_OPEN)) {
                    actions.push(Action::PickFolderAndScan);
                    ui.close_menu();
                }
                if menu_item(ui, busy, &format!("{}  Ajouter des fichiers…", regular::FILE_PLUS)) {
                    actions.push(Action::PickFilesAndAdd);
                    ui.close_menu();
                }
                if menu_item(ui, busy, &format!("{}  Importer (copie)…", regular::COPY)) {
                    actions.push(Action::PickFolderAndImportCopy);
                    ui.close_menu();
                }
                if menu_item(ui, busy, &format!("{}  Importer comme album…", regular::DISC)) {
                    actions.push(Action::PickFolderAsAlbum);
                    ui.close_menu();
                }
                if menu_item(ui, busy, &format!("{}  Importer une playlist…", regular::PLAYLIST)) {
                    actions.push(Action::PickPlaylist);
                    ui.close_menu();
                }
            });
        });
    });

    if !scan_status.is_empty() {
        ui.label(RichText::new(scan_status).size(11.0).color(theme::TEXT_DIM));
    }
}

/// Onglet de nav compact en « pastille » (actif = accent), hauteur tactile (34 px).
fn compact_nav(ui: &mut egui::Ui, label: &str, active: bool) -> bool {
    let (fill, text) = if active {
        (theme::ACCENT, Color32::from_rgb(8, 10, 9))
    } else {
        (theme::BG_ELEV, theme::TEXT_DIM)
    };
    ui.add(
        egui::Button::new(RichText::new(label).size(13.5).color(text))
            .fill(fill)
            .rounding(egui::Rounding::same(17.0))
            .min_size(egui::vec2(0.0, 34.0)),
    )
    .clicked()
}

/// Élément de menu « Importer », désactivé pendant une tâche. Renvoie `true` si cliqué.
fn menu_item(ui: &mut egui::Ui, busy: bool, label: &str) -> bool {
    ui.add_enabled(
        !busy,
        egui::Button::new(RichText::new(label).size(13.5)).frame(false),
    )
    .clicked()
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
