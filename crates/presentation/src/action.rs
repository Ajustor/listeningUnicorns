use std::time::Duration;

use domain::entities::track::{TrackId, TrackOverride};

/// Vues principales de l'application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Library,
    NowPlaying,
    YouTube,
}

/// Mode d'affichage de la bibliothèque.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryMode {
    Albums,
    Tracks,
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
    SetLibraryMode(LibraryMode),
    OpenAlbum(String),
    CloseAlbum,
    PlayTracks { ids: Vec<TrackId>, index: usize },
    EditTrack(TrackId),
    EditAlbum(String),
    PickAlbumCover(std::path::PathBuf),
    SaveOverride { ids: Vec<TrackId>, ov: TrackOverride },
    /// Demande la confirmation de suppression durable (non destructive) de pistes.
    RequestDelete { ids: Vec<TrackId>, label: String },
    /// Supprime durablement les pistes de la bibliothèque (liste d'exclusion).
    DeleteTracks(Vec<TrackId>),
    /// Lance une recherche YouTube Music (exécutée en thread de fond).
    YtSearch(String),
    /// Joue le résultat YouTube à l'index donné (téléchargé puis lu en thread de fond).
    YtPlay(usize),
}
