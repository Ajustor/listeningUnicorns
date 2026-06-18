//! Sélecteurs de fichiers/dossiers natifs.
//!
//! Sur desktop, ils s'appuient sur `rfd`. Sur Android, `rfd` n'est pas
//! disponible : on expose la même API publique mais chaque fonction renvoie
//! `None` (l'import de fichiers passera par un autre mécanisme plus tard).

use std::path::PathBuf;

/// Extensions audio reconnues pour le filtre de dialogue (miroir du scanner).
#[allow(dead_code)] // non utilisé sur la cible android (branches no-op).
const AUDIO_EXTS: &[&str] = &["mp3", "flac", "ogg", "wav", "m4a", "aac", "opus", "wma", "ape", "mpc"];

#[cfg(not(target_os = "android"))]
pub fn pick_folder() -> Option<PathBuf> {
    rfd::FileDialog::new().pick_folder()
}

#[cfg(not(target_os = "android"))]
pub fn pick_audio_files() -> Option<Vec<PathBuf>> {
    rfd::FileDialog::new().add_filter("Audio", AUDIO_EXTS).pick_files()
}

#[cfg(not(target_os = "android"))]
pub fn pick_playlist() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .add_filter("Playlist", &["m3u", "m3u8", "pls"])
        .pick_file()
}

#[cfg(not(target_os = "android"))]
pub fn pick_image() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .add_filter("Image", &["jpg", "jpeg", "png"])
        .pick_file()
}

#[cfg(target_os = "android")]
pub fn pick_folder() -> Option<PathBuf> {
    None
}

#[cfg(target_os = "android")]
pub fn pick_audio_files() -> Option<Vec<PathBuf>> {
    None
}

#[cfg(target_os = "android")]
pub fn pick_playlist() -> Option<PathBuf> {
    None
}

#[cfg(target_os = "android")]
pub fn pick_image() -> Option<PathBuf> {
    None
}
