use std::time::Duration;

/// Vues principales de l'application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Library,
    NowPlaying,
}

/// Intentions produites par les vues/widgets pendant le rendu, appliquées après coup par `app.rs`.
#[derive(Debug, Clone)]
pub enum Action {
    PlayIndex(usize),
    TogglePlay,
    Next,
    Prev,
    Seek(Duration),
    SetVolume(f32),
    ToggleShuffle,
    CycleRepeat,
    Show(View),
    PickFolderAndScan,
    PickFilesAndAdd,
    PickFolderAndImportCopy,
    PickFolderAsAlbum,
    PickPlaylist,
}
