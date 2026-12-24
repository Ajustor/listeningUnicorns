//! Application state and the glue to the application layer (use cases).
//!
//! Slow work (library scan, artwork extraction) runs on background threads and
//! reports back through channels drained in [`poll`]; the UI never blocks.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, RwLock};
use std::time::Duration;

use application::cast::SwitchableAudio;
use application::catalog;
use application::layered_repository::RemoteTracks;
use application::offline_path;
use application::ports::library_port::LibraryIndexPort;
use application::ports::music_source_port::MusicSourcePort;
use application::catalog::saved_catalog;
use application::usecases::download_usecase::{DownloadEvent, DownloadUseCase, JobId};
use application::usecases::{library_usecase::LibraryUseCase, player_usecase::PlayerUseCase};
use domain::entities::cast::{CastDevice, DeviceKind};
use domain::entities::player_state::{PlaybackStatus, RepeatMode};
use domain::entities::source::{
    RemoteAlbum, RemoteArtist, RemoteRef, RemoteTrack, SearchResults, Source, SourceId, SourceKind,
};
use domain::entities::track::{Track, TrackId};
use domain::errors::SourceError;
use domain::repositories::track_repository::TrackRepository;
use infrastructure::persistence::cast_store::TrustedDevice;
use infrastructure::persistence::catalog_store::{Catalog, CatalogStore};
use infrastructure::persistence::download_index::DownloadIndex;
use infrastructure::persistence::library_index::JsonLibraryIndex;
use infrastructure::persistence::source_store::SourceStore;
use infrastructure::persistence::playback_store::PlaybackStore;
use crate::resume::{self, Saver};
pub use crate::playlists::{NamePurpose, NameSheet, TrackMenu};
use domain::entities::playlist::{PlaylistId, Playlists};
use infrastructure::persistence::playlist_store::PlaylistStore;
use infrastructure::persistence::saved_albums_store::SavedAlbumsStore;
use infrastructure::remote::bandcamp::{self, BandcampClient};
use infrastructure::remote::internet_archive::{self, ArchiveClient};
use infrastructure::remote::ytmusic::YtMusicClient;
use infrastructure::remote::jamendo::{self, JamendoClient};
use infrastructure::remote::stream_cache::StreamCache;
use infrastructure::remote::subsonic::SubsonicClient;
use rune::{Image, ImageCache, TextEdit, Tx, Waker};

use crate::album_artists::{ALBUM_ARTISTS_FILE, AlbumArtists};
use crate::cast::{CastHub, PairAsk};
use crate::folder_tree::{self, FolderNode};

/// The library index, in the configuration folder.
const LIBRARY_INDEX_FILE: &str = "library-index.json";
/// The library filter, in the configuration folder (`"all"` or `"local"`).
const LIBRARY_FILTER_FILE: &str = "library-filter";
/// A server's catalog is synced again after this long.
const SYNC_EVERY: Duration = Duration::from_secs(6 * 3600);
/// Without network, a sync is tried again after this long.
const OFFLINE_RETRY: Duration = Duration::from_secs(120);
use crate::folders::Browser;
use crate::platform::{self, Access};
use crate::session;
use crate::update::{self, UpdateState};

// ── Services (shared with background threads) ────────────────────────────────

pub struct Services {
    pub player: Mutex<PlayerUseCase>,
    /// The player's output: local, or a device cast to.
    pub audio: Arc<SwitchableAudio>,
    /// The library's tracks (the cast looks titles up by file).
    pub repository: Arc<RwLock<dyn TrackRepository>>,
    pub library: Arc<LibraryUseCase>,
    pub downloads: Arc<DownloadUseCase>,
    pub default_dir: PathBuf,
    /// The servers' titles shown in the library, by id: the player finds
    /// them here (see `LayeredRepository`).
    pub remote_tracks: RemoteTracks,
    /// The files of the titles played from a server.
    pub stream_cache: Arc<StreamCache>,
    /// The cover of each of the servers' titles (source, cover id), for the
    /// media notification (see `session`). Kept like `remote_tracks`.
    pub remote_covers: RemoteCovers,
}

/// A server's title → its source and the server's cover id.
pub type RemoteCovers = Arc<RwLock<HashMap<TrackId, (SourceId, String)>>>;

static SERVICES: OnceLock<Services> = OnceLock::new();

pub fn install(services: Services) {
    let _ = SERVICES.set(services);
}

pub fn services() -> &'static Services {
    SERVICES
        .get()
        .expect("services installed before the UI starts")
}

/// The services, if they are installed (JNI callbacks must never panic).
pub fn try_services() -> Option<&'static Services> {
    SERVICES.get()
}

// ── Download events (from the queue's worker thread to the UI) ───────────────

/// Where the queue's callback delivers its events: the running app's
/// channel and bookkeeping. Filled by `setup`.
static DOWNLOAD_SINK: Mutex<Option<(Sender<Msg>, SharedBook)>> = Mutex::new(None);
/// Wakes the UI loop; filled by `setup`.
static DOWNLOAD_WAKER: OnceLock<Waker> = OnceLock::new();

/// The `DownloadUseCase` callback, on the thread that reports the event: does
/// the bookkeeping, then hands the event to the UI and wakes it.
pub fn download_event(event: DownloadEvent) {
    let sink = DOWNLOAD_SINK
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    if let Some((tx, book)) = sink {
        let _ = tx.send(book_event(&book, event));
    }
    if let Some(wake) = DOWNLOAD_WAKER.get() {
        wake();
    }
}

/// Download bookkeeping done where the queue reports (its worker thread),
/// not in the UI's poll: Android does not run the poll while the app is in
/// the background, and the downloads go on there.
pub(crate) struct Book {
    pub(crate) index: DownloadIndex,
    /// Jobs queued and not settled, oldest first: (id, title).
    pub(crate) pending: Vec<(JobId, String)>,
    /// Jobs queued / settled since the queue was last idle (the foreground
    /// notification's "n/total").
    pub(crate) total: u32,
    pub(crate) done: u32,
    /// Sources deleted while their downloads were on the way: what still
    /// lands for them is deleted.
    removed: HashSet<SourceId>,
}

pub(crate) type SharedBook = Arc<Mutex<Book>>;

impl Book {
    fn new(index: DownloadIndex) -> Self {
        Self {
            index,
            pending: Vec::new(),
            total: 0,
            done: 0,
            removed: HashSet::new(),
        }
    }
}

fn lock_book(book: &Mutex<Book>) -> MutexGuard<'_, Book> {
    book.lock().unwrap_or_else(|e| e.into_inner())
}

/// What became of a finished download.
#[derive(Debug, PartialEq)]
pub(crate) enum Landed {
    /// In the library and the download index.
    Indexed,
    /// Its source was deleted meanwhile: the file is gone.
    Dropped,
    /// On disk, but it could not be read.
    Failed(String),
}

/// Applies a queue event to the bookkeeping (index, notification) and
/// returns what the UI is told. Platform calls are made without the lock.
fn book_event(book: &Mutex<Book>, event: DownloadEvent) -> Msg {
    match event {
        DownloadEvent::Queued { id, ref title } => {
            let (first, done, total) = {
                let mut b = lock_book(book);
                let first = b.total == 0;
                b.total += 1;
                b.pending.push((id, title.clone()));
                (first, b.done, b.total)
            };
            if first {
                platform::downloads_started();
            }
            platform::downloads_progress(done, total, title);
            Msg::Download(event)
        }
        DownloadEvent::Finished { id, path, r#ref } => {
            settle_book(book, id);
            let landed = land(book, &path, r#ref);
            Msg::Landed { id, landed }
        }
        DownloadEvent::FinishedAlbum { id, files } => {
            settle_book(book, id);
            Msg::Landed {
                id,
                landed: land_album(book, files),
            }
        }
        DownloadEvent::Failed { id, .. } | DownloadEvent::Cancelled { id } => {
            settle_book(book, id);
            Msg::Download(event)
        }
        DownloadEvent::Idle => {
            // Idle can come after a new job was queued: stop only when none is left.
            let stop = {
                let mut b = lock_book(book);
                let stop = b.pending.is_empty();
                if stop {
                    b.total = 0;
                    b.done = 0;
                }
                stop
            };
            if stop {
                platform::downloads_stopped();
            }
            Msg::Download(event)
        }
        DownloadEvent::Progress { .. } => Msg::Download(event),
    }
}

/// The folder of an album under `root` (see `offline_path::album_dir`), claimed
/// with its marker file so that another album of the same name goes elsewhere.
fn claim_album_dir(root: &Path, title: &str, key: &str) -> PathBuf {
    use offline_path::{Holder, ALBUM_MARKER};
    let dir = offline_path::album_dir(root, title, &|d| {
        match std::fs::read_to_string(d.join(ALBUM_MARKER)) {
            Ok(k) if k == key => Holder::This,
            Ok(_) => Holder::Other,
            Err(_) if d.symlink_metadata().is_ok() => Holder::Other,
            Err(_) => Holder::Nobody,
        }
    });
    let marker = dir.join(ALBUM_MARKER);
    if marker.symlink_metadata().is_err() {
        // Without it the download still works; the name is just not reserved.
        let _ = std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&marker, key));
    }
    dir
}

/// A job is over: reports the batch's progress (the next job's title, or
/// this one's when none is left).
fn settle_book(book: &Mutex<Book>, id: JobId) {
    let (done, total, title) = {
        let mut b = lock_book(book);
        let Some(i) = b.pending.iter().position(|(j, _)| *j == id) else {
            return;
        };
        let (_, title) = b.pending.remove(i);
        b.done += 1;
        let current = b.pending.first().map_or(title, |(_, t)| t.clone());
        (b.done, b.total, current)
    };
    platform::downloads_progress(done, total, &title);
}

/// Reads a downloaded file into the library and the download index, unless
/// its source was deleted meanwhile (then the file is deleted).
fn land(book: &Mutex<Book>, path: &Path, r#ref: RemoteRef) -> Landed {
    let library = services().library.clone();
    let removed = |b: &Book| b.removed.contains(&r#ref.source);
    if removed(&lock_book(book)) {
        let _ = library.remove_file(path);
        return Landed::Dropped;
    }
    let indexed = library.index_file(path);
    let mut b = lock_book(book);
    if removed(&b) {
        drop(b);
        let _ = library.remove_file(path);
        return Landed::Dropped;
    }
    match indexed {
        Ok(_) => {
            b.index.insert(path.to_path_buf(), r#ref);
            let _ = b.index.save();
            Landed::Indexed
        }
        Err(e) => Landed::Failed(e.to_string()),
    }
}

/// Lands every file of an album (see `land`). One outcome for the album:
/// `Dropped` when its source was deleted meanwhile (every file is then
/// deleted, those already indexed too), else the first failure, else `Indexed`.
fn land_album(book: &Mutex<Book>, files: Vec<(PathBuf, RemoteRef)>) -> Landed {
    let mut indexed = Vec::new();
    let mut failed = None;
    let mut dropped = false;
    for (path, r#ref) in files {
        if dropped {
            let _ = services().library.remove_file(&path);
            continue;
        }
        match land(book, &path, r#ref) {
            Landed::Indexed => indexed.push(path),
            Landed::Dropped => dropped = true,
            Landed::Failed(e) => {
                failed.get_or_insert(e);
            }
        }
    }
    if !dropped {
        return failed.map_or(Landed::Indexed, Landed::Failed);
    }
    // The source went away between two files: the earlier ones go too.
    for path in &indexed {
        let _ = services().library.remove_file(path);
    }
    let mut b = lock_book(book);
    for path in &indexed {
        b.index.remove(path);
    }
    if !indexed.is_empty() {
        let _ = b.index.save();
    }
    Landed::Dropped
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DownloadState {
    Waiting,
    Running,
}

/// One line of the downloads panel.
#[derive(Clone, Debug)]
pub struct DownloadRow {
    pub id: JobId,
    pub title: String,
    pub done: u64,
    pub total: Option<u64>,
    pub state: DownloadState,
    /// Bytes per second, smoothed; `None` until a first second was measured.
    pub rate: Option<u64>,
    /// Start of the current measure: (when, bytes done then).
    pub mark: Option<(std::time::Instant, u64)>,
}

impl DownloadRow {
    pub fn new(id: JobId, title: String) -> Self {
        Self {
            id,
            title,
            done: 0,
            total: None,
            state: DownloadState::Waiting,
            rate: None,
            mark: None,
        }
    }

    /// Notes `done` bytes received at `now`: the rate is measured over a
    /// second or more and smoothed, so that it does not jump at each chunk.
    pub fn note_progress(&mut self, done: u64, now: std::time::Instant) {
        match self.mark {
            Some((at, from)) if done >= from => {
                let secs = now.saturating_duration_since(at).as_secs_f64();
                if secs >= 1.0 {
                    let measured = ((done - from) as f64 / secs) as u64;
                    self.rate = Some(match self.rate {
                        Some(r) => (r + measured) / 2,
                        None => measured,
                    });
                    self.mark = Some((now, done));
                }
            }
            _ => self.mark = Some((now, done)),
        }
        self.done = done;
    }

    /// Whole percent, when the size is known.
    pub fn percent(&self) -> Option<u64> {
        self.total
            .filter(|&t| t > 0)
            .map(|t| (self.done.min(t) * 100 / t).min(100))
    }
}

// ── Library model ────────────────────────────────────────────────────────────

pub struct Album {
    pub key: String,
    pub title: String,
    pub artist: String,
    pub year: Option<u32>,
    /// Indices into `App::tracks`, in disc order.
    pub tracks: Vec<usize>,
    /// At least one of its tracks is a file on the device.
    pub has_local: bool,
}

/// The sheet to choose the artist of a whole album.
pub struct AlbumArtistSheet {
    /// `Album::key` of the album (its index changes when the library is rebuilt).
    pub album: String,
    /// The artist typed in the field.
    pub name: TextEdit,
}

pub struct Artist {
    pub name: String,
    /// Indices into `App::albums`.
    pub albums: Vec<usize>,
    pub track_count: usize,
}

/// Order of the library lists.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sort {
    /// The folder tree on disk, file names in natural order ("2" before "10").
    Folders,
    Title,
    Artist,
    Album,
}

impl Sort {
    pub const ALL: [Sort; 4] = [Sort::Folders, Sort::Title, Sort::Artist, Sort::Album];

    pub fn label(self) -> &'static str {
        match self {
            Sort::Folders => "Dossiers",
            Sort::Title => "Titre",
            Sort::Artist => "Artiste",
            Sort::Album => "Album",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Sort::Folders => "folders",
            Sort::Title => "title",
            Sort::Artist => "artist",
            Sort::Album => "album",
        }
    }

    fn from_id(id: &str) -> Option<Sort> {
        Sort::ALL.into_iter().find(|s| s.id() == id.trim())
    }
}

/// What the library pages show: everything, or the files on the device only.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LibraryFilter {
    All,
    Local,
}

impl LibraryFilter {
    pub fn label(self) -> &'static str {
        match self {
            LibraryFilter::All => "Tout",
            LibraryFilter::Local => "Sur l'appareil",
        }
    }

    fn id(self) -> &'static str {
        match self {
            LibraryFilter::All => "all",
            LibraryFilter::Local => "local",
        }
    }

    fn from_id(id: &str) -> Option<LibraryFilter> {
        [LibraryFilter::All, LibraryFilter::Local]
            .into_iter()
            .find(|f| f.id() == id.trim())
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum View {
    Tracks,
    Albums,
    Artists,
    Settings,
    Album(usize),
    Artist(usize),
    /// A folder of the library, shown as an album of sub-albums.
    Folder(usize),
    /// A server's artists and search. Not a root: Back follows `history`.
    Remote(SourceId),
    /// The albums of one artist of a server.
    RemoteArtist(SourceId, RemoteRef),
    /// The titles of one album of a server.
    RemoteAlbum(SourceId, RemoteRef),
    /// The user's playlists.
    Playlists,
    /// One playlist's titles.
    Playlist(PlaylistId),
}

impl View {
    pub fn is_root(&self) -> bool {
        matches!(
            self,
            View::Tracks | View::Albums | View::Artists | View::Playlists | View::Settings
        )
    }

    /// A page of a server (what `App::remote` describes).
    pub fn is_remote(&self) -> bool {
        matches!(
            self,
            View::Remote(_) | View::RemoteArtist(..) | View::RemoteAlbum(..)
        )
    }
}

/// What the UI shows of the player, refreshed on every poll.
#[derive(Clone, PartialEq)]
pub struct PlayerSnap {
    pub status: PlaybackStatus,
    pub current: Option<TrackId>,
    pub position: f64,
    pub duration: f64,
    pub volume: f32,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub queue: Vec<TrackId>,
    pub queue_index: Option<usize>,
    /// Title and artist of a track cast here (not in the library).
    pub external: Option<(String, String)>,
    /// A server's title is being fetched: the bar says so instead of the position.
    pub loading: bool,
}

impl PlayerSnap {
    fn read() -> Self {
        let p = services().player.lock().unwrap();
        let s = p.get_state();
        Self {
            status: s.status,
            current: s.current_track_id.clone(),
            position: s.position.as_secs_f64(),
            duration: s.duration.as_secs_f64(),
            volume: s.volume,
            shuffle: s.shuffle,
            repeat: s.repeat,
            queue: p.queue().tracks().to_vec(),
            queue_index: p.queue().current_index(),
            external: p.external().map(|t| (t.title.clone(), t.artist.clone())),
            loading: s.loading,
        }
    }

    /// The volume the slider shows: the system's where the app follows it
    /// (Android, playing here), else the user's even while ducked.
    fn shown(mut self, ducked: Option<f32>) -> Self {
        let system = if services().audio.is_remote() {
            None
        } else {
            platform::system_volume()
        };
        if let Some(v) = system.or(ducked) {
            self.volume = v;
        }
        self
    }

    pub fn playing(&self) -> bool {
        self.status == PlaybackStatus::Playing
    }
}

pub enum Cover {
    Loading,
    Missing,
    Decoding(Image),
    Ready(Image),
}

/// The add / edit form of a source. The password is never prefilled and never
/// printed (see the hand-written `Debug`).
pub struct SourceForm {
    pub editing: Option<SourceId>,
    pub kind: SourceKind,
    /// Bandcamp: the download format's key (see `bandcamp::FORMATS`).
    pub format: String,
    /// Subsonic: the streaming quality's key in `Source.format` (`None`: Origine).
    pub quality: Option<String>,
    pub name: TextEdit,
    pub url: TextEdit,
    pub user: TextEdit,
    /// The password, or Bandcamp's `identity` cookie as pasted.
    pub password: TextEdit,
    pub testing: bool,
    pub result: Option<Result<(), String>>,
    /// Identifies this opening of the form: a late test result for another one is ignored.
    generation: u64,
    /// Scheme, host and port of the stored URL when editing.
    stored_origin: Option<String>,
}

/// `scheme://host:port` of a URL, lower-cased (the path is dropped).
fn origin(url: &str) -> String {
    let url = url.trim().to_ascii_lowercase();
    let (scheme, rest) = url.split_once("://").unwrap_or(("", &url));
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    format!("{scheme}://{host}")
}

/// Key of « Origine » in the quality selector (stored as `None`).
pub const QUALITY_RAW: &str = "raw";

/// The streaming qualities of a Subsonic source: key stored in `Source.format`
/// and label.
pub const STREAM_QUALITIES: [(&str, &str); 3] = [
    ("mp3-320", "MP3 320"),
    ("mp3-192", "MP3 192"),
    ("mp3-128", "MP3 128"),
];

/// Where Bandcamp sources point (there is no address to type).
const BANDCAMP_URL: &str = "https://bandcamp.com";
/// Where Jamendo and Internet Archive sources point.
const JAMENDO_URL: &str = "https://api.jamendo.com";
const ARCHIVE_URL: &str = "https://archive.org";
const YOUTUBE_MUSIC_URL: &str = "https://music.youtube.com";

/// The download formats (key, label) a kind of source offers; none when it
/// can only be listened to.
pub fn formats_of(kind: &SourceKind) -> Vec<(&'static str, &'static str)> {
    match kind {
        SourceKind::Jamendo => jamendo::FORMATS.iter().map(|(k, l, _)| (*k, *l)).collect(),
        SourceKind::InternetArchive => internet_archive::FORMATS.to_vec(),
        SourceKind::YouTubeMusic => Vec::new(),
        _ => bandcamp::FORMATS.iter().map(|(k, l, _)| (*k, *l)).collect(),
    }
}

impl SourceForm {
    fn new(editing: Option<&Source>, generation: u64) -> Self {
        let kind = editing.map_or(SourceKind::Subsonic, |s| s.kind.clone());
        Self::with_kind(editing, kind, generation)
    }

    fn with_kind(editing: Option<&Source>, kind: SourceKind, generation: u64) -> Self {
        let text =
            |f: fn(&Source) -> &String| TextEdit::new(editing.map(f).cloned().unwrap_or_default());
        let name = match (editing, &kind) {
            (None, SourceKind::Bandcamp) => TextEdit::new("Bandcamp"),
            (None, SourceKind::Jamendo) => TextEdit::new("Jamendo"),
            (None, SourceKind::InternetArchive) => TextEdit::new("Internet Archive"),
            (None, SourceKind::YouTubeMusic) => TextEdit::new("YouTube Music"),
            _ => text(|s| &s.name),
        };
        let format = editing
            .and_then(|s| s.format.clone())
            .or_else(|| formats_of(&kind).first().map(|(key, _)| key.to_string()))
            .unwrap_or_default();
        Self {
            editing: editing.map(|s| s.id.clone()),
            quality: editing
                .filter(|_| kind == SourceKind::Subsonic)
                .and_then(|s| s.format.clone()),
            kind,
            format,
            name,
            url: text(|s| &s.base_url),
            user: text(|s| &s.user),
            password: TextEdit::new("").secure(),
            testing: false,
            result: None,
            generation,
            stored_origin: editing.map(|s| origin(&s.base_url)),
        }
    }

    /// The stored password may only be reused for the server it was saved for:
    /// a new host needs the password typed again.
    fn password_required(&self) -> bool {
        match self.kind {
            SourceKind::Bandcamp | SourceKind::Jamendo => return self.editing.is_none(),
            SourceKind::InternetArchive | SourceKind::YouTubeMusic => return false,
            _ => {}
        }
        match &self.stored_origin {
            None => true,
            Some(stored) => *stored != origin(&self.url.text),
        }
    }

    /// The URL as typed, without spaces or a trailing slash.
    pub fn clean_url(&self) -> String {
        self.url.text.trim().trim_end_matches('/').to_string()
    }

    pub fn is_cleartext(&self) -> bool {
        self.url
            .text
            .trim()
            .to_ascii_lowercase()
            .starts_with("http://")
    }

    /// Why the URL cannot be used, if it cannot.
    fn url_error(&self) -> Option<&'static str> {
        let url = self.clean_url().to_ascii_lowercase();
        let Some(rest) = ["http://", "https://"]
            .iter()
            .find_map(|p| url.strip_prefix(p))
            .filter(|rest| !rest.is_empty())
        else {
            return Some("Adresse invalide");
        };
        // user:password@host would put a secret in the stored, shown URL.
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        if authority.contains('@') {
            return Some("Adresse invalide : retire l'identifiant de l'adresse");
        }
        None
    }
}

impl std::fmt::Debug for SourceForm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SourceForm")
            .field("editing", &self.editing)
            .field("kind", &self.kind)
            .field("format", &self.format)
            .field("quality", &self.quality)
            .field("name", &self.name.text)
            .field("url", &self.url.text)
            .field("user", &self.user.text)
            .field("password", &"…")
            .field("testing", &self.testing)
            .field("result", &self.result)
            .finish()
    }
}

/// What the server pages show: filled from a background thread, so
/// `loading` / `error` stand in for the lists until the answer is in.
/// The sections of a server's search results.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RemoteSection {
    Tracks,
    Albums,
    Artists,
}

impl RemoteSection {
    pub const ALL: [RemoteSection; 3] = [Self::Tracks, Self::Albums, Self::Artists];

    pub fn label(self) -> &'static str {
        match self {
            Self::Tracks => "Titres",
            Self::Albums => "Albums",
            Self::Artists => "Artistes",
        }
    }

    /// In keys and in the saved setting.
    pub fn id(self) -> &'static str {
        match self {
            Self::Tracks => "tracks",
            Self::Albums => "albums",
            Self::Artists => "artists",
        }
    }
}

pub struct RemoteState {
    pub loading: bool,
    pub error: Option<String>,
    pub artists: Vec<RemoteArtist>,
    pub albums: Vec<RemoteAlbum>,
    pub tracks: Vec<RemoteTrack>,
    /// The search box of the server page.
    pub query: TextEdit,
    /// The only section of the results shown; `None` shows them all.
    pub filter: Option<RemoteSection>,
    /// The sections folded in the results, kept from one launch to the next.
    pub folded: Vec<RemoteSection>,
}

impl RemoteState {
    fn new() -> Self {
        Self {
            loading: false,
            error: None,
            artists: Vec::new(),
            albums: Vec::new(),
            tracks: Vec::new(),
            query: TextEdit::new(""),
            filter: None,
            folded: load_setting("remote_folded")
                .map(|saved| {
                    RemoteSection::ALL
                        .into_iter()
                        .filter(|s| saved.split_whitespace().any(|id| id == s.id()))
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    /// How many results a section holds.
    pub fn count(&self, section: RemoteSection) -> usize {
        match section {
            RemoteSection::Tracks => self.tracks.len(),
            RemoteSection::Albums => self.albums.len(),
            RemoteSection::Artists => self.artists.len(),
        }
    }

    fn clear(&mut self) {
        self.error = None;
        self.artists.clear();
        self.albums.clear();
        self.tracks.clear();
    }
}

/// An answer of the server for the page being shown.
pub(crate) enum RemoteData {
    Artists(Vec<RemoteArtist>),
    Albums(Vec<RemoteAlbum>),
    Tracks(Vec<RemoteTrack>),
    Search(SearchResults),
    /// A discovery source's « Populaires ».
    Featured(Vec<RemoteAlbum>),
}

/// Where a fetched server cover goes.
enum CoverFor {
    /// A server page, by `source/cover id` (see `remote_cover`).
    Page(String),
    /// An album of the library that has no file on the device.
    Album(usize),
}

/// A cover to fetch: where it goes, the client to ask and the server's cover id.
type CoverRequest = (CoverFor, Arc<dyn MusicSourcePort>, String);

/// A download planned but not started yet (held while a scan runs).
enum Held {
    Track {
        source: Arc<dyn MusicSourcePort>,
        track: RemoteTrack,
        dest: PathBuf,
    },
    /// A whole album, extracted into `dir` (`skip`: titles already here).
    Album {
        source: Arc<dyn MusicSourcePort>,
        album: RemoteAlbum,
        skip: HashSet<RemoteRef>,
        dir: PathBuf,
    },
}

impl Held {
    /// The title's or the album's origin.
    fn origin(&self) -> &RemoteRef {
        match self {
            Held::Track { track, .. } => &track.r#ref,
            Held::Album { album, .. } => &album.r#ref,
        }
    }

    /// The title's file or the album's folder.
    fn dest(&self) -> &Path {
        match self {
            Held::Track { dest, .. } => dest,
            Held::Album { dir, .. } => dir,
        }
    }
}

/// What a source selling whole albums only has to resolve into albums first.
enum AlbumFetch {
    /// An album, and the artist whose page it was listed on, if any.
    Album(RemoteRef, Option<RemoteRef>),
    Artist(RemoteRef),
    /// The albums these titles belong to.
    Tracks(Vec<RemoteTrack>),
}

/// What "Tout télécharger" has to list on the server first.
enum Fetch {
    Album(RemoteRef),
    Artist(RemoteRef),
}

pub struct Toast {
    pub id: u64,
    pub text: String,
    pub until: f64,
}

pub(crate) enum Msg {
    /// A scan ended: the library as it now is (`None`: unchanged) and what
    /// went wrong, if anything (the downloads are indexed even then).
    Scanned {
        dir: PathBuf,
        tracks: Option<Vec<Track>>,
        error: Option<String>,
    },
    /// The library as indexed at the last scan, shown while the first scan
    /// of the session runs.
    Cached {
        dir: PathBuf,
        tracks: Vec<Track>,
    },
    Artwork(usize, Option<Vec<u8>>),
    Update(UpdateState),
    Download(DownloadEvent),
    /// Outcome of "Tester" in the source form.
    SourceTested(u64, Result<(), String>),
    /// The server's answer for the page of this generation (see `remote_gen`).
    Remote(u64, Result<RemoteData, String>),
    /// A cover fetched from a server (`None`: none or unreachable).
    RemoteCover(String, Option<Vec<u8>>),
    /// The titles "Tout télécharger" asked the server for.
    Fetched(SourceId, Result<Vec<RemoteTrack>, String>),
    /// The albums (and their titles) to download whole from a source selling
    /// whole albums only.
    AlbumsFetched(SourceId, Result<Vec<(RemoteAlbum, Vec<RemoteTrack>)>, String>),
    /// The offline folder was resolved off the UI thread: go on with the downloads.
    OfflineReady(PathBuf, SourceId, Vec<RemoteTrack>),
    /// A download finished and was booked by the queue's worker (in place of
    /// `Download(Finished)`).
    Landed {
        id: JobId,
        landed: Landed,
    },
    /// Casting to this device waits for its user to accept.
    CastWaiting { id: String, name: String },
    /// Playback moved to this device.
    CastStarted(String),
    /// Casting failed, for this reason.
    CastFailed(String),
    /// The device cast to stopped answering: back here, paused.
    CastLost(String),
    /// The device cast to plays another sender now: back here, paused.
    CastTakenOver(String),
    /// This title's file is not on this device: not cast, skipped.
    CastSkipped(String),
    /// A word about the cast, shown as is.
    CastToast(String),
    /// Casting ended by itself (nothing left to cast): back here, paused.
    CastStopped(String),
    /// A device asks to cast here; the answer goes to `reply`.
    PairAsked {
        id: String,
        name: String,
        reply: std::sync::mpsc::SyncSender<bool>,
    },
    /// The pairing request of this device expired unanswered.
    PairClosed(String),
    /// Playing what this device casts here.
    Receiving(String),
    /// Nothing is received any more.
    ReceivingEnded,
    /// A server's catalog as saved on the device (read at launch).
    CatalogLoaded(SourceId, Catalog),
    /// Every saved catalog was read: the launch syncs may start.
    CatalogsReady,
    /// The albums added from a discovery source, read at launch.
    SavedAlbumsLoaded(SourceId, Vec<RemoteAlbum>),
    /// The answer of a sync of a server's catalog, and why it could not be
    /// saved on the device, if so.
    CatalogSynced(SourceId, Result<Catalog, SourceError>, Option<String>),
    /// `playlists.json` could not be written.
    PlaylistsUnsaved,
}

// ── State ────────────────────────────────────────────────────────────────────

pub struct App {
    pub tracks: Vec<Track>,
    /// Lower-cased "title artist album" per track, for search.
    pub(crate) haystack: Vec<String>,
    pub by_id: HashMap<TrackId, usize>,
    /// Track index → album index.
    pub album_of: Vec<usize>,
    pub albums: Vec<Album>,
    /// The folder tree under `lib_root` (node 0 is `lib_root` itself).
    pub folders: Vec<FolderNode>,
    pub artists: Vec<Artist>,
    /// Track indices in the chosen `sort` order.
    pub order: Vec<usize>,
    /// Album and artist indices in the chosen order.
    album_order: Vec<usize>,
    artist_order: Vec<usize>,
    pub sort: Sort,
    /// Folder the library was scanned from (folder headers are relative to it).
    pub lib_root: PathBuf,

    pub search: TextEdit,
    filter_cache: RefCell<Option<(String, Rc<Vec<usize>>)>>,

    pub view: View,
    pub history: Vec<View>,
    pub now_playing: bool,
    pub show_queue: bool,

    pub player: PlayerSnap,
    /// Seek position while the user drags the progress bar.
    pub scrub: Option<f64>,
    pub eq_phase: u32,

    pub covers: HashMap<usize, Cover>,
    requested: Vec<bool>,

    pub music_dir: TextEdit,
    /// Folder browser sheet, when open.
    pub browser: Option<Browser>,
    /// Can the music files be read (Android permission)?
    pub access: Access,
    pub scanning: bool,
    pub loaded: bool,
    pub toasts: Vec<Toast>,
    next_toast: u64,
    pub update: UpdateState,
    /// The "update available" banner was closed for this session.
    pub update_dismissed: bool,
    /// Headless preview scenes: the player state is faked, not read.
    pub demo: bool,

    /// Downloads in progress or waiting, oldest first.
    pub downloads: Vec<DownloadRow>,
    pub show_downloads: bool,
    /// Download index and notification counters, shared with the queue's worker.
    book: SharedBook,
    /// No configuration folder: the settings live in memory (told once).
    warn_config: bool,
    /// Artist of whole albums, chosen by the user (`album_artists.json`).
    pub album_artists: AlbumArtists,
    album_artists_path: Option<PathBuf>,
    /// The library index (tracks and file fingerprints), when there is a
    /// configuration folder.
    library_index: Option<PathBuf>,
    pub album_artist_sheet: Option<AlbumArtistSheet>,
    /// The user's playlists (see `crate::playlists`).
    pub playlists: Playlists,
    /// Where they are kept (none without a configuration folder).
    pub(crate) playlist_store: Option<PlaylistStore>,
    /// The writer thread of `playlists.json` (started on the first change).
    pub(crate) playlist_tx: Option<Sender<Playlists>>,
    /// The failure to write them was told once.
    pub(crate) playlists_unsaved_told: bool,
    /// Told on the first poll (the clock is not known before).
    pub(crate) startup_notice: Option<String>,
    /// The menu of a title (long press / right click).
    pub track_menu: Option<TrackMenu>,
    /// Naming a playlist (create, rename, save the queue).
    pub name_sheet: Option<NameSheet>,
    /// The playlist the user is asked to confirm deleting.
    pub playlist_delete_ask: Option<PlaylistId>,
    pub sources: SourceStore,
    pub source_form: Option<SourceForm>,
    /// Counts form openings (see `SourceForm::generation`).
    form_generation: u64,
    /// A source being deleted that has downloaded files: (source, file count).
    pub pending_source_delete: Option<(SourceId, usize)>,
    /// What the server pages show.
    pub remote: RemoteState,
    /// Counts the server pages asked for: an older answer is dropped.
    remote_gen: u64,
    /// Covers of the server pages, by `source/cover id`.
    remote_covers: HashMap<String, Cover>,
    remote_art_tx: Option<Sender<CoverRequest>>,
    /// Bytes the streaming cache had received at the last look (see
    /// `on_stream_bytes`).
    stream_bytes: u64,
    /// Downloaded files the user is asked to confirm deleting.
    pending_remote_delete: Option<Vec<PathBuf>>,
    /// Where the downloads go (`platform::offline_root` when unset).
    offline_dir: Option<PathBuf>,
    /// A stand-in for the server clients (previews and tests).
    client_override: Option<Arc<dyn MusicSourcePort>>,
    /// Bandcamp clients, kept so that their collection cache survives.
    bandcamp_clients: Mutex<HashMap<SourceId, Arc<BandcampClient>>>,
    /// The queue the downloads go to.
    queue: Arc<DownloadUseCase>,
    /// Jobs handed to the queue and not settled: destination and origin.
    inflight: HashMap<JobId, (PathBuf, RemoteRef)>,
    /// Jobs kept back while a scan runs.
    held: Vec<Held>,
    /// Titles finished since the queue was last idle (one toast per batch).
    batch: Vec<String>,
    /// A rescan was asked for while downloads were running.
    scan_deferred: bool,

    pub(crate) tx: Sender<Msg>,
    rx: Receiver<Msg>,
    art_tx: Option<Sender<(usize, TrackId)>>,
    waker: Option<Waker>,
    images: Option<ImageCache>,
    /// The app icon, shown in the sidebar header.
    pub logo: Option<Image>,
    now: f64,

    /// Cast between devices (none in previews and tests).
    pub cast: Option<CastHub>,
    /// The « Diffuser sur… » sheet is open.
    pub cast_sheet: bool,
    /// Name of the device playback was cast to.
    pub casting_to: Option<String>,
    /// Name of the device casting here.
    pub receiving_from: Option<String>,
    /// A device waiting to be accepted.
    pub pair_ask: Option<PairAsk>,
    /// The device cast to that has not accepted yet (its id).
    pub cast_waiting: Option<String>,
    /// Devices listed without a hub (previews and tests).
    pub demo_devices: Vec<CastDevice>,
    /// The configuration folder, if there is one.
    pub(crate) config_dir: Option<PathBuf>,

    /// The servers' catalogs, as last synced.
    pub catalogs: HashMap<SourceId, Catalog>,
    /// Where the catalogs are saved (none without a configuration folder).
    catalog_store: Option<CatalogStore>,
    /// The albums added to the library from each discovery source.
    pub saved_albums: HashMap<SourceId, Vec<RemoteAlbum>>,
    /// Titles handed to the player that the library does not show (an album
    /// explored, or taken out of the library while it plays).
    explored: HashMap<TrackId, Track>,
    /// What the source gave for each explored title: kept with the queue.
    explored_refs: HashMap<TrackId, RemoteTrack>,
    /// Keeps the queue between launches (none without a configuration
    /// folder); shared with the playback thread (see `resume`).
    saver: Option<Arc<Mutex<Saver>>>,
    /// `restore_playback` ran (once per launch).
    pub(crate) restored: bool,
    /// Where the added albums are saved (none without a configuration folder).
    saved_store: Option<SavedAlbumsStore>,
    /// Sources whose catalog is being synced.
    pub syncing: HashSet<SourceId>,
    /// Syncs asked for with « Actualiser »: their failure is told.
    pub(crate) manual_sync: HashSet<SourceId>,
    /// Sources whose saved albums changed during a sync: its result is stale.
    resync: HashSet<SourceId>,
    /// When each source's last sync started.
    sync_started: HashMap<SourceId, std::time::Instant>,
    /// The saved catalogs are still being read (launch syncs wait for them).
    pub(crate) catalogs_loading: bool,
    /// The last sync reached its server (false: titles of servers cannot play).
    pub online: bool,
    pub library_filter: LibraryFilter,
    /// A server's title of the library → its catalog entry (source, index).
    remote_index: HashMap<TrackId, (SourceId, usize)>,
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

impl App {
    pub fn new() -> Self {
        let dir = setting_file("sources.json").and_then(|f| f.parent().map(Path::to_path_buf));
        Self::new_with_config(dir)
    }

    /// `new` with an explicit configuration folder (sources, secrets, download
    /// index): tests use a temporary one.
    pub fn new_with_config_dir(config: PathBuf) -> Self {
        Self::new_with_config(Some(config))
    }

    /// Without a configuration folder the sources and the download index
    /// stay in memory, and the user is told once.
    pub(crate) fn new_with_config(config: Option<PathBuf>) -> Self {
        let (index, sources) = match &config {
            Some(dir) => (
                DownloadIndex::load(dir.join("downloads.json")),
                SourceStore::load(dir.clone()),
            ),
            None => (DownloadIndex::in_memory(), SourceStore::in_memory()),
        };
        let album_artists_path = config.as_ref().map(|dir| dir.join(ALBUM_ARTISTS_FILE));
        let library_index = config.as_ref().map(|dir| dir.join(LIBRARY_INDEX_FILE));
        let catalog_store = config.as_ref().map(|dir| CatalogStore::new(dir.clone()));
        let saved_store = config.as_ref().map(|dir| SavedAlbumsStore::new(dir.clone()));
        let playlist_store = config.as_ref().map(|dir| PlaylistStore::new(dir.clone()));
        let (playlists, playlists_set_aside) =
            playlist_store.as_ref().map(PlaylistStore::load).unwrap_or_default();
        let library_filter = config
            .as_ref()
            .and_then(|dir| std::fs::read_to_string(dir.join(LIBRARY_FILTER_FILE)).ok())
            .and_then(|v| LibraryFilter::from_id(&v))
            .unwrap_or(LibraryFilter::All);
        let config_dir = config.clone();
        let album_artists = album_artists_path
            .as_deref()
            .map(AlbumArtists::load)
            .unwrap_or_default();
        crate::album_artists::publish(&album_artists);
        let (tx, rx) = channel();
        let dir = load_dir().unwrap_or_else(|| services().default_dir.clone());
        Self {
            tracks: Vec::new(),
            haystack: Vec::new(),
            by_id: HashMap::new(),
            album_of: Vec::new(),
            albums: Vec::new(),
            artists: Vec::new(),
            order: Vec::new(),
            album_order: Vec::new(),
            folders: Vec::new(),
            artist_order: Vec::new(),
            sort: load_setting("sort")
                .and_then(|v| Sort::from_id(&v))
                .unwrap_or(Sort::Folders),
            lib_root: dir.clone(),
            search: TextEdit::new(""),
            filter_cache: RefCell::new(None),
            view: View::Tracks,
            history: Vec::new(),
            now_playing: false,
            show_queue: false,
            player: PlayerSnap::read(),
            scrub: None,
            eq_phase: 0,
            covers: HashMap::new(),
            requested: Vec::new(),
            music_dir: TextEdit::new(dir.to_string_lossy().into_owned()),
            browser: None,
            access: platform::storage_access(),
            scanning: false,
            loaded: false,
            toasts: Vec::new(),
            next_toast: 0,
            demo: false,
            downloads: Vec::new(),
            show_downloads: false,
            book: Arc::new(Mutex::new(Book::new(index))),
            warn_config: config.is_none(),
            album_artists,
            album_artists_path,
            library_index,
            album_artist_sheet: None,
            playlists,
            playlist_store,
            playlist_tx: None,
            playlists_unsaved_told: false,
            startup_notice: playlists_set_aside.then(|| {
                "Fichier des playlists illisible : mis de côté (playlists.json.bad)".to_string()
            }),
            track_menu: None,
            name_sheet: None,
            playlist_delete_ask: None,
            sources,
            source_form: None,
            form_generation: 0,
            pending_source_delete: None,
            remote: RemoteState::new(),
            remote_gen: 0,
            remote_covers: HashMap::new(),
            remote_art_tx: None,
            stream_bytes: 0,
            pending_remote_delete: None,
            offline_dir: None,
            client_override: None,
            bandcamp_clients: Mutex::new(HashMap::new()),
            queue: services().downloads.clone(),
            inflight: HashMap::new(),
            held: Vec::new(),
            batch: Vec::new(),
            scan_deferred: false,
            update: UpdateState::Idle,
            update_dismissed: false,
            tx,
            rx,
            art_tx: None,
            waker: None,
            images: None,
            logo: None,
            now: 0.0,
            cast: None,
            cast_sheet: false,
            casting_to: None,
            receiving_from: None,
            pair_ask: None,
            cast_waiting: None,
            demo_devices: Vec::new(),
            config_dir,
            catalogs: HashMap::new(),
            catalog_store,
            saved_albums: HashMap::new(),
            saved_store,
            syncing: HashSet::new(),
            manual_sync: HashSet::new(),
            resync: HashSet::new(),
            explored: HashMap::new(),
            explored_refs: HashMap::new(),
            saver: config
                .as_ref()
                .map(|dir| Arc::new(Mutex::new(Saver::new(PlaybackStore::new(dir.clone()))))),
            restored: false,
            sync_started: HashMap::new(),
            catalogs_loading: false,
            online: true,
            library_filter,
            remote_index: HashMap::new(),
        }
    }

    // ── Derived data ──────────────────────────────────────────────────────────

    pub fn query(&self) -> String {
        normalize(self.search.text.trim())
    }

    /// Track indices matching the search, sorted by title (cached per query).
    pub fn filtered(&self) -> Rc<Vec<usize>> {
        let q = self.query();
        if let Some((key, list)) = self.filter_cache.borrow().as_ref()
            && *key == q
        {
            return list.clone();
        }
        let local = self.library_filter == LibraryFilter::Local;
        let list: Rc<Vec<usize>> = Rc::new(if q.is_empty() && !local {
            self.order.clone()
        } else {
            self.order
                .iter()
                .copied()
                .filter(|&i| !(local && self.is_remote(i)))
                .filter(|&i| q.is_empty() || self.haystack[i].contains(&q))
                .collect()
        });
        *self.filter_cache.borrow_mut() = Some((q, list.clone()));
        list
    }

    pub fn filtered_albums(&self) -> Vec<usize> {
        let q = self.query();
        self.album_order
            .iter()
            .copied()
            .filter(|&i| self.album_shown(i))
            .filter(|&i| {
                q.is_empty()
                    || normalize(&format!(
                        "{} {}",
                        self.albums[i].title, self.albums[i].artist
                    ))
                    .contains(&q)
            })
            .collect()
    }

    /// Sub-folders of `parent` matching the search (by name or by a track).
    pub fn filtered_folders(&self, parent: usize) -> Vec<usize> {
        let q = self.query();
        let Some(node) = self.folders.get(parent) else {
            return Vec::new();
        };
        node.children
            .iter()
            .copied()
            .filter(|&f| {
                q.is_empty()
                    || normalize(&self.folders[f].name).contains(&q)
                    || self.folders[f]
                        .all
                        .iter()
                        .any(|&t| self.haystack[t].contains(&q))
            })
            .collect()
    }

    pub fn filtered_artists(&self) -> Vec<usize> {
        let q = self.query();
        self.artist_order
            .iter()
            .copied()
            .filter(|&i| self.artists[i].albums.iter().any(|&a| self.album_shown(a)))
            .filter(|&i| q.is_empty() || normalize(&self.artists[i].name).contains(&q))
            .collect()
    }

    /// Does the library filter let this album show?
    pub fn album_shown(&self, album: usize) -> bool {
        self.library_filter == LibraryFilter::All || self.albums[album].has_local
    }

    /// Is this track a server's title (no file on the device)?
    pub fn is_remote(&self, track: usize) -> bool {
        self.tracks.get(track).is_some_and(|t| t.remote.is_some())
    }

    /// The catalog entry of a server's title of the library.
    pub fn remote_track(&self, track: usize) -> Option<&RemoteTrack> {
        let (source, i) = self.remote_index.get(&self.tracks.get(track)?.id)?;
        self.catalogs.get(source)?.tracks.get(*i)
    }

    /// Shows everything, or only what is on the device (remembered).
    pub fn set_library_filter(&mut self, filter: LibraryFilter) {
        if filter == self.library_filter {
            return;
        }
        self.library_filter = filter;
        *self.filter_cache.borrow_mut() = None;
        if !self.demo
            && let Some(dir) = &self.config_dir
        {
            let _ = std::fs::create_dir_all(dir);
            let _ = std::fs::write(dir.join(LIBRARY_FILTER_FILE), filter.id());
        }
    }

    pub fn current(&self) -> Option<usize> {
        self.player
            .current
            .as_ref()
            .and_then(|id| self.by_id.get(id).copied())
    }

    pub fn up_next(&self) -> Vec<usize> {
        let Some(i) = self.player.queue_index else {
            return Vec::new();
        };
        self.player
            .queue
            .iter()
            .skip(i + 1)
            .take(30)
            .filter_map(|id| self.by_id.get(id).copied())
            .collect()
    }

    /// The playing title: the library's, else one explored.
    pub fn now_track(&self) -> Option<&Track> {
        let id = self.player.current.as_ref()?;
        match self.by_id.get(id) {
            Some(&i) => self.tracks.get(i),
            None => self.explored.get(id),
        }
    }

    /// The titles after the playing one, library or not.
    pub fn up_next_tracks(&self) -> Vec<&Track> {
        let Some(i) = self.player.queue_index else {
            return Vec::new();
        };
        self.player
            .queue
            .iter()
            .skip(i + 1)
            .filter_map(|id| match self.by_id.get(id) {
                Some(&t) => self.tracks.get(t),
                None => self.explored.get(id),
            })
            .take(30)
            .collect()
    }

    /// The server cover of a title the library does not show.
    pub fn explored_cover(&self, id: &TrackId) -> Option<(SourceId, String)> {
        let covers = services().remote_covers.read().unwrap_or_else(|e| e.into_inner());
        covers.get(id).cloned()
    }

    pub fn shown_position(&self) -> f64 {
        self.scrub.unwrap_or(self.player.position)
    }

    pub fn duration(&self) -> f64 {
        if self.player.duration > 0.0 {
            return self.player.duration;
        }
        self.now_track()
            .and_then(|t| t.duration)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0)
    }

    /// Artwork of the album a track belongs to, requesting it if needed.
    pub fn cover_for_track(&self, track: usize) -> Option<&Image> {
        self.cover(*self.album_of.get(track)?)
    }

    pub fn cover(&self, album: usize) -> Option<&Image> {
        match self.covers.get(&album) {
            Some(Cover::Ready(image)) => Some(image),
            _ => None,
        }
    }

    /// Queue an artwork request for an album (from `view` this is deferred to
    /// the next poll through `wants_cover`).
    pub fn wants_cover(&self, album: usize) {
        if self.requested.get(album).copied().unwrap_or(true) {
            return;
        }
        PENDING_COVERS.with(|p| p.borrow_mut().push(album));
    }

    // ── Actions ───────────────────────────────────────────────────────────────

    pub fn go(&mut self, view: View) {
        if view.is_root() {
            self.history.clear();
            if view != self.view {
                self.search.clear();
            }
        } else {
            self.history.push(self.view.clone());
        }
        if matches!(view, View::Remote(_)) {
            // A fresh visit to a server starts without the previous search.
            self.remote.query.clear();
        }
        self.view = view;
        self.on_view_changed();
    }

    pub fn back(&mut self) {
        self.view = self.history.pop().unwrap_or(View::Albums);
        self.on_view_changed();
    }

    pub fn play_list(&mut self, list: &[usize], index: usize) {
        if list.is_empty() {
            return;
        }
        if !self.online && list.get(index).is_some_and(|&i| self.is_remote(i)) {
            self.toast("Hors connexion");
            return;
        }
        let ids: Vec<TrackId> = list.iter().map(|&i| self.tracks[i].id.clone()).collect();
        let res = services().player.lock().unwrap().play_queue(ids, index);
        self.after(res);
    }

    /// Adds tracks to the queue without cutting playback (starts it when
    /// nothing plays).
    pub fn enqueue(&mut self, list: &[usize]) {
        if list.is_empty() {
            return;
        }
        if !self.online && list.iter().all(|&i| self.is_remote(i)) {
            self.toast("Hors connexion");
            return;
        }
        let ids: Vec<TrackId> = list.iter().map(|&i| self.tracks[i].id.clone()).collect();
        let n = ids.len();
        let res = services().player.lock().unwrap().enqueue(ids);
        if res.is_ok() {
            self.toast(if n == 1 {
                "Ajouté à la file".to_string()
            } else {
                format!("{n} titres ajoutés à la file")
            });
        }
        self.after(res);
    }

    /// What the player could not play, shown once. A title of a server that
    /// the network failed puts the library offline (its titles are greyed)
    /// until a sync or a stream gets through again.
    pub(crate) fn on_playback_error(&mut self, error: String) {
        if error.ends_with("lecture impossible (réseau)") {
            self.online = false;
        }
        self.toast(error);
    }

    /// `total`: bytes the streaming cache has received from the servers so
    /// far. Any new byte means the network is back.
    pub(crate) fn on_stream_bytes(&mut self, total: u64) {
        if total > self.stream_bytes {
            self.stream_bytes = total;
            self.online = true;
        }
    }

    pub fn shuffle_list(&mut self, list: &[usize]) {
        if list.is_empty() {
            return;
        }
        if !self.player.shuffle {
            services().player.lock().unwrap().toggle_shuffle();
        }
        let start = (self.now.to_bits() as usize).wrapping_mul(2654435761) % list.len();
        self.play_list(list, start);
    }

    pub fn toggle(&mut self) {
        if self.player.current.is_none() {
            let list = self.filtered();
            self.play_list(&list, 0);
            return;
        }
        let res = services().player.lock().unwrap().toggle_play_pause();
        self.after(res);
    }

    pub fn next(&mut self) {
        let res = services().player.lock().unwrap().skip_to_next();
        self.after(res);
    }

    pub fn previous(&mut self) {
        let res = services().player.lock().unwrap().previous();
        self.after(res);
    }

    pub fn seek(&mut self, seconds: f64) {
        let d = self.duration();
        let s = if d > 0.0 {
            seconds.clamp(0.0, d)
        } else {
            seconds.max(0.0)
        };
        let res = services()
            .player
            .lock()
            .unwrap()
            .seek(Duration::from_secs_f64(s));
        self.after(res);
    }

    pub fn set_volume(&mut self, v: f32) {
        // Android: the slider is the system media volume (the player
        // itself stays at full volume, see `setup`); while cast, it is
        // the remote's, which the player sets.
        if !services().audio.is_remote() && platform::set_system_volume(v) {
            self.refresh();
            return;
        }
        session::clear_duck();
        let res = services().player.lock().unwrap().set_volume(v);
        self.after(res);
    }

    pub fn toggle_shuffle(&mut self) {
        services().player.lock().unwrap().toggle_shuffle();
        self.refresh();
    }

    pub fn cycle_repeat(&mut self) {
        services().player.lock().unwrap().cycle_repeat();
        self.refresh();
    }

    fn after(&mut self, res: Result<(), domain::errors::DomainError>) {
        if let Err(e) = res {
            self.toast(format!("Lecture impossible : {e}"));
        }
        self.refresh();
        // The user acted: audio focus and the media notification follow,
        // and an earlier interruption no longer resumes playback.
        if !self.demo {
            session::user_acted();
        }
    }

    pub(crate) fn refresh(&mut self) {
        self.player = PlayerSnap::read().shown(session::ducked());
        self.request_current_cover();
    }

    /// Applies what the background threads reported (see [`poll`]).
    pub(crate) fn drain(&mut self) -> bool {
        // Here rather than in `setup`: the clock is running by now.
        let warned = std::mem::take(&mut self.warn_config);
        if warned {
            self.toast("Réglages non enregistrés : dossier de l'app introuvable");
        }
        let mut cookie = false;
        if let Some(value) = platform::take_bandcamp_cookie() {
            self.receive_bandcamp_cookie(value);
            cookie = true;
        }
        drain_messages(self) || warned || cookie
    }

    // ── Cast ──────────────────────────────────────────────────────────────────

    pub fn open_cast_sheet(&mut self) {
        self.cast_sheet = true;
    }

    pub fn close_cast_sheet(&mut self) {
        self.cast_sheet = false;
    }

    /// The devices the « Diffuser sur… » sheet lists.
    pub fn cast_devices(&self) -> Vec<CastDevice> {
        match &self.cast {
            Some(hub) => hub.devices(),
            None => self.demo_devices.clone(),
        }
    }

    /// Moves playback onto `device` (the answer comes as a message).
    pub fn cast_to(&mut self, device: CastDevice) {
        if let Some(hub) = &self.cast {
            // A Chromecast takes a while to start its receiver: its row
            // says so until the cast starts or fails.
            if device.kind == DeviceKind::Chromecast {
                self.cast_waiting = Some(device.id.clone());
            }
            hub.cast_to(device);
        }
    }

    /// « Cet appareil »: playback comes back here.
    pub fn cast_here(&mut self) {
        self.cast_sheet = false;
        self.cast_waiting = None;
        if let Some(hub) = &self.cast {
            hub.cast_back();
        }
        self.casting_to = None;
        self.refresh();
    }

    /// Answers the pairing request on screen.
    pub fn answer_pair(&mut self, accept: bool) {
        if let Some(ask) = self.pair_ask.take() {
            ask.answer(accept);
        }
    }

    /// « Arrêter » on the « Diffusé depuis » banner.
    pub fn stop_receiving(&mut self) {
        if let Some(hub) = &self.cast {
            hub.stop_receiving();
        }
        self.receiving_from = None;
        self.refresh();
    }

    /// The devices allowed to cast here (settings).
    pub fn trusted_devices(&self) -> Vec<TrustedDevice> {
        self.cast.as_ref().map(CastHub::trusted).unwrap_or_default()
    }

    pub fn remove_trusted(&mut self, id: &str) {
        if let Some(hub) = &self.cast {
            hub.untrust(id);
        }
    }

    pub fn toast(&mut self, text: impl Into<String>) {
        self.next_toast += 1;
        self.toasts.push(Toast {
            id: self.next_toast,
            text: text.into(),
            until: self.now + 3.2,
        });
        self.toasts.retain(|t| t.until > self.now);
        if self.toasts.len() > 3 {
            self.toasts.remove(0);
        }
    }

    /// Rescan asked by the user.
    pub fn scan(&mut self) {
        self.request_scan(true);
    }

    /// Rescan started by the app itself (launch, permission granted).
    pub(crate) fn scan_quiet(&mut self) {
        self.request_scan(false);
    }

    /// Downloads are running or about to: their `.part` files are live.
    fn downloads_busy(&self) -> bool {
        !self.downloads.is_empty() || !self.held.is_empty() || self.queue.pending() > 0
    }

    /// A scan removes the interrupted downloads (`*.part`) of the offline
    /// folder, so it waits until the queue is idle.
    fn request_scan(&mut self, explicit: bool) {
        if self.scanning {
            // Asked for again (permission granted meanwhile…): once more after it.
            self.scan_deferred = true;
            return;
        }
        if self.downloads_busy() {
            self.scan_deferred = true;
            if explicit {
                self.toast("Analyse reportée : téléchargements en cours");
            }
            return;
        }
        self.scan_deferred = false;
        self.start_scan();
    }

    fn run_deferred_scan(&mut self) {
        if self.scan_deferred && !self.scanning && !self.downloads_busy() {
            self.scan_deferred = false;
            self.start_scan();
        }
    }

    fn start_scan(&mut self) {
        let dir = PathBuf::from(self.music_dir.text.trim());
        self.scanning = true;
        let tx = self.tx.clone();
        let waker = self.waker.clone();
        let library = services().library.clone();
        let offline = self.offline_dir.clone();
        let index = self.library_index.clone().map(JsonLibraryIndex::new);
        let first = !self.loaded;
        std::thread::spawn(move || {
            // Resolved here, off the UI thread (JNI and disk on Android).
            let offline = offline.unwrap_or_else(crate::platform::offline_root);
            let roots = [offline];
            if first && let Some(index) = &index {
                let tracks = library.cached_tracks(index, &dir, &roots);
                if !tracks.is_empty() {
                    let _ = tx.send(Msg::Cached {
                        dir: dir.clone(),
                        tracks,
                    });
                    if let Some(w) = &waker {
                        w();
                    }
                }
            }
            // The downloads are indexed even when the music folder cannot be read.
            let index = index.as_ref().map(|i| i as &dyn LibraryIndexPort);
            let error = library
                .scan_and_index_roots_indexed(&dir, &roots, index)
                .err()
                .map(|e| e.to_string());
            let tracks = library.get_all_tracks().ok();
            let _ = tx.send(Msg::Scanned { dir, tracks, error });
            if let Some(w) = waker {
                w();
            }
        });
    }

    // ── Downloads ─────────────────────────────────────────────────────────────

    /// Applies a queue event to the screen (the bookkeeping was done by the
    /// queue's worker, see `book_event`). Returns whether the screen needs a
    /// redraw (progress is only worth one when the percentage moves).
    pub(crate) fn on_download(&mut self, event: DownloadEvent) -> bool {
        match event {
            DownloadEvent::Queued { id, title } => {
                if !self.downloads.iter().any(|r| r.id == id) {
                    self.downloads.push(DownloadRow::new(id, title));
                }
                true
            }
            DownloadEvent::Progress { id, done, total } => {
                let Some(row) = self.downloads.iter_mut().find(|r| r.id == id) else {
                    return false;
                };
                let before = (row.state, row.percent(), row.rate);
                row.state = DownloadState::Running;
                row.note_progress(done, std::time::Instant::now());
                row.total = total;
                before != (row.state, row.percent(), row.rate)
            }
            // The worker sends `Msg::Landed` instead; taken as booked.
            DownloadEvent::Finished { id, .. } | DownloadEvent::FinishedAlbum { id, .. } => {
                self.on_landed(id, Landed::Indexed);
                true
            }
            DownloadEvent::Failed { id, title, error } => {
                self.inflight.remove(&id);
                self.take_row(id);
                self.toast(format!("Échec : {title} ({error})"));
                true
            }
            DownloadEvent::Cancelled { id } => {
                self.inflight.remove(&id);
                self.take_row(id);
                true
            }
            DownloadEvent::Idle => {
                // A job queued meanwhile: the batch goes on.
                if !self.downloads.is_empty() {
                    return false;
                }
                match self.batch.len() {
                    0 => {}
                    1 => self.toast(format!("Téléchargé : {}", self.batch[0])),
                    n => self.toast(format!("{n} titres téléchargés")),
                }
                self.batch.clear();
                self.run_deferred_scan();
                true
            }
        }
    }

    fn take_row(&mut self, id: JobId) -> Option<String> {
        let i = self.downloads.iter().position(|r| r.id == id)?;
        Some(self.downloads.remove(i).title)
    }

    /// A download was booked by the worker: show it.
    fn on_landed(&mut self, id: JobId, landed: Landed) {
        // The file is on disk and in the index: it no longer needs a reservation.
        self.inflight.remove(&id);
        let title = self.take_row(id).unwrap_or_default();
        match landed {
            Landed::Dropped => return,
            Landed::Failed(e) => self.toast(format!("Échec : {title} ({e})")),
            Landed::Indexed => {}
        }
        self.batch.push(title);
        if self.scanning {
            // The running scan may have missed the file: scan again after it.
            self.scan_deferred = true;
        } else {
            self.reload_library();
        }
    }

    fn reload_library(&mut self) {
        if let Ok(tracks) = services().library.get_all_tracks() {
            self.set_library(tracks);
        }
    }

    fn save_index(&self) {
        if !self.demo {
            let _ = self.book().index.save();
        }
    }

    /// The download bookkeeping (index, notification counters).
    pub(crate) fn book(&self) -> MutexGuard<'_, Book> {
        lock_book(&self.book)
    }

    pub fn index_contains(&self, path: &Path) -> bool {
        self.book().index.contains_path(path)
    }

    /// Deletes a downloaded file, its library entry and its index entry. A
    /// file that is already gone is not an error. Only files of the offline
    /// folder are deleted: a stray index entry only leaves the index.
    pub fn delete_download(&mut self, path: &Path) {
        let inside = self
            .known_offline_dir()
            .is_some_and(|root| is_inside(path, &root));
        if !inside {
            self.toast("Suppression refusée : fichier hors du dossier hors ligne");
        } else if let Err(e) = services().library.remove_file(path) {
            self.toast(format!("Suppression impossible : {e}"));
            return;
        }
        self.book().index.remove(path);
        self.save_index();
        self.reload_library();
    }

    // ── Sources ───────────────────────────────────────────────────────────────

    /// A client for the stored source: a Subsonic one is built from its
    /// password each call, a Bandcamp one is kept (its collection is cached).
    pub fn client(&self, id: &SourceId) -> Option<Arc<dyn MusicSourcePort>> {
        if let Some(fake) = &self.client_override {
            return Some(fake.clone());
        }
        let source = self.sources.sources().iter().find(|s| &s.id == id)?;
        match source.kind {
            SourceKind::Subsonic => {
                let secret = self.sources.secret(id)?;
                Some(Arc::new(SubsonicClient::new(source, secret)))
            }
            SourceKind::Bandcamp => {
                let mut clients = self.bandcamp_clients.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(client) = clients.get(id) {
                    return Some(client.clone());
                }
                let secret = self.sources.secret(id)?;
                let client = Arc::new(BandcampClient::new(source, secret));
                clients.insert(id.clone(), client.clone());
                Some(client)
            }
            SourceKind::Jamendo => {
                let secret = self.sources.secret(id)?;
                Some(Arc::new(JamendoClient::new(source, secret)))
            }
            SourceKind::InternetArchive => Some(Arc::new(ArchiveClient::new(source))),
            SourceKind::YouTubeMusic => Some(Arc::new(YtMusicClient::new(source))),
        }
    }

    /// Does this source sell whole albums only? (No client is built.)
    pub fn whole_albums(&self, id: &SourceId) -> bool {
        if let Some(fake) = &self.client_override {
            return fake.whole_albums();
        }
        self.sources
            .sources()
            .iter()
            .any(|s| &s.id == id && s.kind == SourceKind::Bandcamp)
    }

    /// Can this source's titles be kept offline? YouTube Music is only listened to.
    pub fn can_download(&self, id: &SourceId) -> bool {
        !self
            .sources
            .sources()
            .iter()
            .any(|s| &s.id == id && s.kind == SourceKind::YouTubeMusic)
    }

    /// Says so and returns true when nothing can be downloaded from `source`.
    fn refuse_download(&mut self, source: &SourceId) -> bool {
        let refused = !self.can_download(source);
        if refused {
            self.toast("YouTube Music : écoute en ligne seulement");
        }
        refused
    }

    /// Drops the kept client of a source (its settings or its cookie changed).
    fn forget_client(&self, id: &SourceId) {
        self.bandcamp_clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(id);
    }

    /// Opens the form to add a source, or to edit `id`.
    pub fn open_source_form(&mut self, id: Option<&SourceId>) {
        let source = id.and_then(|id| self.sources.sources().iter().find(|s| &s.id == id));
        self.form_generation += 1;
        self.source_form = Some(SourceForm::new(source, self.form_generation));
    }

    /// Opens the form to add a source of this kind.
    pub fn open_source_form_kind(&mut self, kind: SourceKind) {
        self.form_generation += 1;
        self.source_form = Some(SourceForm::with_kind(None, kind, self.form_generation));
    }

    /// Fills the cookie field of the open Bandcamp form (the login page hands it over).
    pub fn set_bandcamp_cookie(&mut self, value: String) {
        if let Some(form) = &mut self.source_form
            && form.kind == SourceKind::Bandcamp
        {
            form.password = TextEdit::new(value).secure();
            form.result = None;
        }
    }

    /// The login page sent the cookie: fills the open Bandcamp form and tests it.
    pub fn receive_bandcamp_cookie(&mut self, value: String) {
        if self
            .source_form
            .as_ref()
            .is_some_and(|f| f.kind == SourceKind::Bandcamp)
        {
            // A test of the old cookie may be running: this one gets its own.
            if let Some(f) = &mut self.source_form {
                if f.testing {
                    self.form_generation += 1;
                    f.generation = self.form_generation;
                }
                f.testing = false;
            }
            self.set_bandcamp_cookie(value);
            self.test_source();
        }
    }

    /// Picks the download format of the open Bandcamp form.
    pub fn set_form_format(&mut self, key: &str) {
        if let Some(form) = &mut self.source_form
            && formats_of(&form.kind).iter().any(|(k, _)| *k == key)
        {
            form.format = key.to_string();
        }
    }

    /// Picks the streaming quality of the open Subsonic form (`"raw"`: Origine).
    pub fn set_form_quality(&mut self, key: &str) {
        if let Some(form) = &mut self.source_form
            && form.kind == SourceKind::Subsonic
        {
            if key == QUALITY_RAW {
                form.quality = None;
            } else if STREAM_QUALITIES.iter().any(|(k, _)| *k == key) {
                form.quality = Some(key.to_string());
            }
        }
    }

    pub fn close_source_form(&mut self) {
        self.source_form = None;
    }

    /// Checks the form and stores the source. A failure is shown in the form.
    pub fn save_source(&mut self) {
        let Some(form) = &self.source_form else {
            return;
        };
        if form.kind == SourceKind::Bandcamp {
            self.save_bandcamp();
            return;
        }
        if discovery(&form.kind) {
            self.save_discovery();
            return;
        }
        // The quality before the edit, to tell when it changes.
        let old_format = self.source_form.as_ref().and_then(|f| f.editing.as_ref()).and_then(|id| {
            self.sources.sources().iter().find(|s| &s.id == id).map(|s| s.format.clone())
        });
        let Some(form) = &mut self.source_form else {
            return;
        };
        let invalid = |msg: &str| Some(Err(msg.to_string()));
        let name = form.name.text.trim().to_string();
        let user = form.user.text.trim().to_string();
        let password = form.password.text.clone();
        form.result = if let Some(e) = form.url_error() {
            invalid(e)
        } else if name.is_empty() {
            invalid("Nom requis")
        } else if user.is_empty() {
            invalid("Utilisateur requis")
        } else if password.is_empty() && form.password_required() {
            invalid("Mot de passe requis")
        } else {
            None
        };
        if form.result.is_some() {
            return;
        }
        let source = Source {
            id: form.editing.clone().unwrap_or_default(),
            kind: SourceKind::Subsonic,
            name,
            base_url: form.clean_url(),
            user,
            format: form.quality.clone(),
        };
        let id = source.id.clone();
        let quality_changed = old_format.is_some_and(|old| old != source.format);
        let stored = if form.editing.is_some() {
            let secret = (!password.is_empty()).then_some(password.as_str());
            self.sources.update(source, secret)
        } else {
            self.sources.add(source, &password)
        };
        let ok = stored.is_ok();
        self.stored(stored);
        if ok {
            if quality_changed {
                // The cached files are in the old quality.
                services().stream_cache.forget_source(&id);
            }
            self.connect_source(&id);
            self.sync_catalog(&id);
        }
    }

    /// The form was saved, or tells why it could not be.
    fn stored(&mut self, stored: Result<(), impl std::fmt::Display>) {
        match stored {
            Ok(()) => {
                if let Some(id) = self.source_form.take().and_then(|f| f.editing) {
                    self.forget_client(&id);
                }
            }
            Err(e) => {
                if let Some(f) = &mut self.source_form {
                    f.result = Some(Err(format!("Enregistrement impossible : {e}")));
                }
            }
        }
    }

    /// The Bandcamp form's cookie: the one pasted, cleaned, or the stored one
    /// when the field is left empty while editing. `None`: none usable.
    fn bandcamp_cookie(&self, form: &SourceForm) -> Option<String> {
        if form.password.text.trim().is_empty()
            && let Some(id) = &form.editing
        {
            return self.sources.secret(id);
        }
        bandcamp::parse_identity(&form.password.text)
    }

    /// The source a Bandcamp form describes.
    fn bandcamp_source(form: &SourceForm) -> Source {
        Source {
            id: form.editing.clone().unwrap_or_default(),
            kind: SourceKind::Bandcamp,
            name: form.name.text.trim().to_string(),
            base_url: BANDCAMP_URL.to_string(),
            user: String::new(),
            format: Some(form.format.clone()),
        }
    }

    fn save_bandcamp(&mut self) {
        let Some(form) = &self.source_form else {
            return;
        };
        let source = Self::bandcamp_source(form);
        let editing = form.editing.is_some();
        let keep = editing && form.password.text.trim().is_empty();
        let cookie = self.bandcamp_cookie(form);
        let error = if source.name.is_empty() {
            Some("Nom requis")
        } else if cookie.is_none() {
            Some("Cookie identity requis")
        } else {
            None
        };
        if let Some(e) = error {
            if let Some(f) = &mut self.source_form {
                f.result = Some(Err(e.to_string()));
            }
            return;
        }
        let cookie = cookie.unwrap_or_default();
        let id = source.id.clone();
        let stored = if editing {
            self.sources.update(source, (!keep).then_some(cookie.as_str()))
        } else {
            self.sources.add(source, &cookie)
        };
        let ok = stored.is_ok();
        self.stored(stored);
        if ok {
            // A new cookie: the kept client (and the cache's) is replaced.
            self.forget_client(&id);
            self.connect_source(&id);
            self.sync_catalog(&id);
        }
    }

    /// The source a discovery form (Jamendo, Internet Archive, YouTube Music) describes.
    fn discovery_source(form: &SourceForm) -> Source {
        let base_url = match form.kind {
            SourceKind::Jamendo => JAMENDO_URL,
            SourceKind::YouTubeMusic => YOUTUBE_MUSIC_URL,
            _ => ARCHIVE_URL,
        };
        Source {
            id: form.editing.clone().unwrap_or_default(),
            kind: form.kind.clone(),
            name: form.name.text.trim().to_string(),
            base_url: base_url.to_string(),
            user: String::new(),
            format: Some(form.format.clone()).filter(|f| !f.is_empty()),
        }
    }

    /// The client id typed in a Jamendo form, or the stored one when the field
    /// is left empty while editing. The others have no secret (empty).
    fn discovery_secret(&self, form: &SourceForm) -> Option<String> {
        if form.kind != SourceKind::Jamendo {
            return Some(String::new());
        }
        let typed = form.password.text.trim();
        if typed.is_empty() {
            return form.editing.as_ref().and_then(|id| self.sources.secret(id));
        }
        Some(typed.to_string())
    }

    fn save_discovery(&mut self) {
        let Some(form) = &self.source_form else {
            return;
        };
        let source = Self::discovery_source(form);
        let editing = form.editing.is_some();
        let keep = editing && form.password.text.trim().is_empty();
        let secret = self.discovery_secret(form);
        let error = if source.name.is_empty() {
            Some("Nom requis")
        } else if secret.as_deref().is_none_or(str::is_empty) && form.kind == SourceKind::Jamendo {
            Some("Identifiant client requis")
        } else {
            None
        };
        if let Some(e) = error {
            if let Some(f) = &mut self.source_form {
                f.result = Some(Err(e.to_string()));
            }
            return;
        }
        let secret = secret.unwrap_or_default();
        let id = source.id.clone();
        let stored = if editing {
            self.sources.update(source, (!keep).then_some(secret.as_str()))
        } else {
            self.sources.add(source, &secret)
        };
        let ok = stored.is_ok();
        self.stored(stored);
        if ok {
            // Jamendo and Internet Archive stream whatever the download format:
            // a format change leaves the stream cache (and the playing stream) alone.
            self.connect_source(&id);
            self.sync_catalog(&id);
        }
    }

    /// Pings a discovery source with the form's values, off the UI thread.
    fn test_discovery(&mut self) {
        let Some(form) = &self.source_form else {
            return;
        };
        if form.testing {
            return;
        }
        let source = Self::discovery_source(form);
        let secret = self.discovery_secret(form);
        let generation = form.generation;
        let Some(form) = &mut self.source_form else {
            return;
        };
        let Some(secret) = secret.filter(|s| !s.is_empty() || form.kind != SourceKind::Jamendo)
        else {
            form.result = Some(Err("Identifiant client requis".into()));
            return;
        };
        form.testing = true;
        form.result = None;
        let tx = self.tx.clone();
        let waker = self.waker.clone();
        // Tests answer with their fake: no unit test reaches the network.
        let fake = self.client_override.clone();
        std::thread::spawn(move || {
            let result = match fake {
                Some(fake) => fake.ping(),
                None if source.kind == SourceKind::Jamendo => {
                    JamendoClient::new(&source, secret).ping()
                }
                None if source.kind == SourceKind::YouTubeMusic => {
                    YtMusicClient::new(&source).ping()
                }
                None => ArchiveClient::new(&source).ping(),
            }
            .map_err(|e| e.to_string());
            let _ = tx.send(Msg::SourceTested(generation, result));
            if let Some(w) = waker {
                w();
            }
        });
    }

    /// Pings the server with the form's values, off the UI thread.
    pub fn test_source(&mut self) {
        if let Some(form) = &self.source_form
            && form.kind == SourceKind::Bandcamp
        {
            self.test_bandcamp();
            return;
        }
        if self.source_form.as_ref().is_some_and(|f| discovery(&f.kind)) {
            self.test_discovery();
            return;
        }
        let Some(form) = &mut self.source_form else {
            return;
        };
        if form.testing {
            return;
        }
        if let Some(e) = form.url_error() {
            form.result = Some(Err(e.into()));
            return;
        }
        if form.password.text.is_empty() && form.password_required() {
            form.result = Some(Err("Mot de passe requis".into()));
            return;
        }
        // An empty password while editing the same server means "the stored one".
        let generation = form.generation;
        let mut password = form.password.text.clone();
        if password.is_empty()
            && let Some(id) = &form.editing
        {
            password = self.sources.secret(id).unwrap_or_default();
        }
        let source = Source {
            id: form.editing.clone().unwrap_or_default(),
            kind: SourceKind::Subsonic,
            name: form.name.text.trim().to_string(),
            base_url: form.clean_url(),
            user: form.user.text.trim().to_string(),
            format: None,
        };
        form.testing = true;
        form.result = None;
        let tx = self.tx.clone();
        let waker = self.waker.clone();
        std::thread::spawn(move || {
            let result = SubsonicClient::new(&source, password)
                .ping()
                .map_err(|e| e.to_string());
            let _ = tx.send(Msg::SourceTested(generation, result));
            if let Some(w) = waker {
                w();
            }
        });
    }

    /// Signs in to Bandcamp with the form's cookie, off the UI thread.
    fn test_bandcamp(&mut self) {
        let Some(form) = &self.source_form else {
            return;
        };
        if form.testing {
            return;
        }
        let cookie = self.bandcamp_cookie(form);
        let source = Self::bandcamp_source(form);
        let generation = form.generation;
        let Some(form) = &mut self.source_form else {
            return;
        };
        let Some(cookie) = cookie else {
            form.result = Some(Err("Cookie identity requis".into()));
            return;
        };
        form.testing = true;
        form.result = None;
        let tx = self.tx.clone();
        let waker = self.waker.clone();
        // Tests answer with their fake: no unit test reaches the network.
        let fake = self.client_override.clone();
        std::thread::spawn(move || {
            let result = match fake {
                Some(fake) => fake.ping(),
                None => BandcampClient::new(&source, cookie).ping(),
            }
            .map_err(|e| e.to_string());
            let _ = tx.send(Msg::SourceTested(generation, result));
            if let Some(w) = waker {
                w();
            }
        });
    }

    /// "Supprimer" on a source: asks what to do with its downloaded files, or
    /// deletes it right away when there are none.
    pub fn ask_delete_source(&mut self, id: &SourceId) {
        let n = self.book().index.paths_of_source(id).len();
        if n == 0 {
            self.remove_source(id);
        } else {
            self.pending_source_delete = Some((id.clone(), n));
        }
    }

    pub fn cancel_delete_source(&mut self) {
        self.pending_source_delete = None;
    }

    /// Answers the deletion question: delete the downloaded files too, or keep
    /// them in the library (they only leave the download index).
    pub fn confirm_delete_source(&mut self, delete_files: bool) {
        let Some((id, _)) = self.pending_source_delete.take() else {
            return;
        };
        let paths = self.book().index.paths_of_source(&id);
        if delete_files {
            for path in &paths {
                self.delete_download(path);
            }
        } else {
            for path in &paths {
                self.book().index.remove(path);
            }
            self.save_index();
        }
        self.remove_source(&id);
    }

    fn remove_source(&mut self, id: &SourceId) {
        if let Err(e) = self.sources.remove(id) {
            self.toast(format!("Suppression impossible : {e}"));
            return;
        }
        self.forget_client(id);
        // Its downloads stop; what still lands is deleted (see `land`).
        self.book().removed.insert(id.clone());
        let jobs: Vec<JobId> = self
            .inflight
            .iter()
            .filter(|(_, (_, r))| &r.source == id)
            .map(|(&job, _)| job)
            .collect();
        for job in jobs {
            self.queue.cancel(job);
        }
        self.held.retain(|h| &h.origin().source != id);
        // Its catalog, its streamed files and its titles go too.
        services().stream_cache.forget_source(id);
        services().stream_cache.remove_client(id);
        if let Some(store) = &self.catalog_store {
            store.remove(id);
        }
        if let Some(store) = &self.saved_store {
            store.remove(id);
        }
        self.saved_albums.remove(id);
        self.catalogs.remove(id);
        self.syncing.remove(id);
        self.manual_sync.remove(id);
        self.resync.remove(id);
        self.sync_started.remove(id);
        // Every title of the source the player may hold, shown or not.
        let gone: HashSet<TrackId> = services()
            .remote_tracks
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .filter(|t| t.remote.as_ref().is_some_and(|r| &r.source == id))
            .map(|t| t.id.clone())
            .collect();
        if !gone.is_empty() {
            let res = services().player.lock().unwrap().remove_tracks(&|t| gone.contains(t));
            if let Err(e) = res {
                self.toast(format!("Lecture impossible : {e}"));
            }
            self.refresh();
        }
        self.rebuild_library();
        if matches!(&self.view, View::Remote(s) | View::RemoteArtist(s, _) | View::RemoteAlbum(s, _) if s == id)
        {
            self.go(View::Albums);
        }
    }

    // ── Servers' catalogs ─────────────────────────────────────────────────────

    /// Lets the streaming cache reach a streaming source.
    pub(crate) fn connect_source(&self, id: &SourceId) {
        if !self.streams_from(id) {
            return;
        }
        if let Some(client) = self.client(id) {
            services().stream_cache.set_client(id.clone(), client);
        }
    }

    /// « 12 430 titres · il y a 2 h » for a source whose catalog is known.
    pub fn catalog_line(&self, id: &SourceId, now: u64) -> Option<String> {
        let c = self.catalogs.get(id)?;
        let n = c.tracks.len();
        Some(format!(
            "{} {} · {}",
            thousands(n),
            if n > 1 { "titres" } else { "titre" },
            age_label(now.saturating_sub(c.synced_at))
        ))
    }

    /// Does this source stream its catalog (Subsonic, Bandcamp)?
    pub fn streams_from(&self, id: &SourceId) -> bool {
        self.sources
            .sources()
            .iter()
            .any(|s| &s.id == id && streams(&s.kind))
    }

    /// Is this a discovery source (Jamendo, Internet Archive, YouTube Music)?
    pub fn is_discovery(&self, id: &SourceId) -> bool {
        self.sources
            .sources()
            .iter()
            .any(|s| &s.id == id && discovery(&s.kind))
    }

    pub fn is_saved_album(&self, source: &SourceId, album: &RemoteRef) -> bool {
        self.saved_albums
            .get(source)
            .is_some_and(|l| l.iter().any(|a| &a.r#ref == album))
    }

    /// Adds the album to the library (its titles join the source's catalog) or
    /// takes it out. Only discovery sources keep albums.
    pub fn toggle_saved_album(&mut self, source: SourceId, album: RemoteAlbum, tracks: &[RemoteTrack]) {
        if !self.is_discovery(&source) {
            return;
        }
        // The saved albums are not read yet: writing now would erase them.
        if self.catalogs_loading {
            self.toast("Bibliothèque en cours de chargement");
            return;
        }
        let item = album.r#ref.item.clone();
        let list = self.saved_albums.entry(source.clone()).or_default();
        let added = match list.iter().position(|a| a.r#ref == album.r#ref) {
            Some(at) => {
                list.remove(at);
                false
            }
            None => {
                list.push(album);
                true
            }
        };
        if let Some(store) = &self.saved_store
            && store.save(&source, list).is_err()
        {
            self.toast("Impossible d'enregistrer la bibliothèque");
        }
        let catalog = self.catalogs.entry(source.clone()).or_insert_with(|| Catalog {
            synced_at: unix_now(),
            tracks: Vec::new(),
        });
        if added {
            for t in tracks {
                if catalog.tracks.iter().all(|c| c.r#ref != t.r#ref) {
                    let mut t = t.clone();
                    t.album_id.get_or_insert_with(|| item.clone());
                    catalog.tracks.push(t);
                }
            }
        } else {
            // What the player still holds of it stays shown (see `explored`).
            for t in catalog.tracks.iter().filter(|t| t.album_id.as_deref() == Some(item.as_str())) {
                let track = catalog::to_track(t);
                self.explored_refs.insert(track.id.clone(), t.clone());
                self.explored.insert(track.id.clone(), track);
            }
            catalog.tracks.retain(|t| t.album_id.as_deref() != Some(item.as_str()));
        }
        // The copy on the device is written off the UI thread.
        if let Some(store) = self.catalog_store.clone() {
            let (id, copy) = (source.clone(), catalog.clone());
            std::thread::spawn(move || {
                let _ = store.save(&id, &copy);
            });
        }
        // A sync in flight started from the old list: its answer is dropped.
        if self.syncing.contains(&source) {
            self.resync.insert(source);
        }
        self.rebuild_library();
        self.toast(if added {
            "Ajouté à la bibliothèque"
        } else {
            "Retiré de la bibliothèque"
        });
    }

    /// Forgets the explored titles the player no longer holds.
    fn prune_explored(&mut self) {
        if self.explored.is_empty() {
            return;
        }
        let p = services().player.lock().unwrap_or_else(|e| e.into_inner());
        let held: HashSet<&TrackId> = p
            .queue()
            .tracks()
            .iter()
            .chain(p.get_state().current_track_id.as_ref())
            .collect();
        self.explored.retain(|id, _| held.contains(id));
        self.explored_refs.retain(|id, _| held.contains(id));
    }

    /// Launch: gives the kept queue back to the player, paused where it was,
    /// once the library and the saved catalogs are read. A queue already
    /// started is left alone. Once only.
    pub(crate) fn restore_playback(&mut self) {
        if self.restored || !self.loaded || self.catalogs_loading {
            return;
        }
        self.restored = true;
        let Some(saver) = self.saver.clone() else {
            return;
        };
        let saved = {
            let p = services().player.lock().unwrap_or_else(|e| e.into_inner());
            let mut sv = saver.lock().unwrap_or_else(|e| e.into_inner());
            sv.restored = true;
            if !p.queue().is_empty() || p.external().is_some() {
                return;
            }
            sv.load()
        };
        let Some(saved) = saved else {
            return;
        };
        self.publish_played(&saved.explored);
        let known: HashSet<TrackId> = self
            .by_id
            .keys()
            .chain(self.explored.keys())
            .cloned()
            .collect();
        {
            let mut p = services().player.lock().unwrap_or_else(|e| e.into_inner());
            p.restore(&saved, &|id| known.contains(id));
            // What is on disk already says this: no write until something changes.
            saver.lock().unwrap_or_else(|e| e.into_inner()).mark_saved(&p);
        }
        self.prune_explored();
        self.refresh();
    }

    /// Writes the queue when it changed (see `Saver::save_if_changed`); the
    /// playback thread does the same while the UI sleeps.
    pub(crate) fn save_playback_if_changed(&mut self) {
        let Some(saver) = &self.saver else {
            return;
        };
        let p = services().player.lock().unwrap_or_else(|e| e.into_inner());
        let mut sv = saver.lock().unwrap_or_else(|e| e.into_inner());
        if sv.explored != self.explored_refs {
            sv.explored = self.explored_refs.clone();
        }
        sv.save_if_changed(&p);
    }

    /// Hands the saver to the playback thread (launch, not in tests).
    pub(crate) fn share_saver(&self) {
        if let Some(saver) = &self.saver {
            resume::share(saver.clone());
        }
    }

    /// Lets the player find titles of a page that are not in the library.
    fn publish_played(&mut self, tracks: &[RemoteTrack]) -> Vec<TrackId> {
        let mut map = services().remote_tracks.write().unwrap_or_else(|e| e.into_inner());
        let mut covers = services().remote_covers.write().unwrap_or_else(|e| e.into_inner());
        tracks
            .iter()
            .map(|t| {
                let track = catalog::to_track(t);
                let id = track.id.clone();
                if let Some(c) = &t.cover {
                    covers
                        .entry(id.clone())
                        .or_insert_with(|| (t.r#ref.source.clone(), c.clone()));
                }
                self.explored.insert(id.clone(), track.clone());
                self.explored_refs.insert(id.clone(), t.clone());
                map.entry(id.clone()).or_insert(track);
                id
            })
            .collect()
    }

    /// Plays a page's titles from `index`, saved in the library or not.
    pub fn play_remote(&mut self, tracks: &[RemoteTrack], index: usize) {
        if tracks.is_empty() {
            return;
        }
        if !self.online {
            self.toast("Hors connexion");
            return;
        }
        let ids = self.publish_played(tracks);
        let res = services().player.lock().unwrap().play_queue(ids, index);
        self.after(res);
    }

    /// Adds a page's titles to the queue.
    pub fn enqueue_remote(&mut self, tracks: &[RemoteTrack]) {
        if tracks.is_empty() {
            return;
        }
        if !self.online {
            self.toast("Hors connexion");
            return;
        }
        let ids = self.publish_played(tracks);
        let n = ids.len();
        let res = services().player.lock().unwrap().enqueue(ids);
        if res.is_ok() {
            self.toast(if n == 1 {
                "Ajouté à la file".to_string()
            } else {
                format!("{n} titres ajoutés à la file")
            });
        }
        self.after(res);
    }

    /// « Actualiser »: syncs the catalog, and says so if it fails.
    pub fn refresh_catalog(&mut self, id: &SourceId) {
        if self.streams_from(id) {
            self.manual_sync.insert(id.clone());
        }
        self.sync_catalog(id);
    }

    /// Asks a streaming source for its whole catalog, off the UI thread (one
    /// sync at a time per source). The answer comes as `CatalogSynced`.
    pub fn sync_catalog(&mut self, id: &SourceId) {
        if self.syncing.contains(id) || !self.streams_from(id) {
            return;
        }
        // The demo (and the tests) never reach a real server.
        if self.demo && self.client_override.is_none() {
            return;
        }
        // The saved albums are not read yet: an empty list would wipe the catalog.
        if self.catalogs_loading && self.is_discovery(id) {
            return;
        }
        // A discovery source with no saved album has nothing to ask: no request,
        // so `online` says nothing new.
        if self.is_discovery(id) && self.saved_albums.get(id).is_none_or(Vec::is_empty) {
            self.manual_sync.remove(id);
            self.sync_started.insert(id.clone(), std::time::Instant::now());
            // Already empty: only `synced_at` would change.
            if self.catalogs.get(id).is_some_and(|c| c.tracks.is_empty()) {
                return;
            }
            let catalog = Catalog {
                synced_at: unix_now(),
                tracks: Vec::new(),
            };
            if let Some(store) = self.catalog_store.clone() {
                let (id, copy) = (id.clone(), catalog.clone());
                std::thread::spawn(move || {
                    let _ = store.save(&id, &copy);
                });
            }
            self.catalogs.insert(id.clone(), catalog);
            self.rebuild_library();
            return;
        }
        let Some(client) = self.client(id) else {
            return;
        };
        self.syncing.insert(id.clone());
        self.sync_started.insert(id.clone(), std::time::Instant::now());
        let tx = self.tx.clone();
        let waker = self.waker.clone();
        let id = id.clone();
        let store = self.catalog_store.clone();
        // A discovery source's catalog is the titles of its added albums.
        let saved = self
            .sources
            .sources()
            .iter()
            .any(|s| s.id == id && discovery(&s.kind))
            .then(|| {
                (
                    self.saved_albums.get(&id).cloned().unwrap_or_default(),
                    self.catalogs.get(&id).map(|c| c.tracks.clone()).unwrap_or_default(),
                )
            });
        std::thread::spawn(move || {
            let tracks = match saved {
                Some((albums, _)) if albums.is_empty() => Ok(Vec::new()),
                Some((albums, previous)) => saved_catalog(&*client, &albums, &previous, &mut |_| {}),
                None => client.catalog(&mut |_| {}),
            };
            let result = tracks.map(|tracks| Catalog {
                synced_at: unix_now(),
                tracks,
            });
            // A big catalog is written here, not on the UI thread.
            let unsaved = match (&result, &store) {
                (Ok(catalog), Some(store)) => store.save(&id, catalog).err().map(|e| e.to_string()),
                _ => None,
            };
            let _ = tx.send(Msg::CatalogSynced(id, result, unsaved));
            if let Some(w) = waker {
                w();
            }
        });
    }

    fn on_catalog_synced(
        &mut self,
        id: SourceId,
        result: Result<Catalog, SourceError>,
        unsaved: Option<String>,
    ) {
        self.syncing.remove(&id);
        // The saved albums changed meanwhile: this answer is stale.
        if self.resync.remove(&id) {
            if self.streams_from(&id) {
                // The new sync inherits the « Actualiser » (its failure is told).
                self.sync_catalog(&id);
                if !self.syncing.contains(&id) {
                    // It returned early: nothing is left to tell about.
                    self.manual_sync.remove(&id);
                }
            } else {
                self.manual_sync.remove(&id);
                if let Some(store) = &self.catalog_store {
                    store.remove(&id);
                }
            }
            return;
        }
        let manual = self.manual_sync.remove(&id);
        // Deleted meanwhile: nothing is kept, not even what the sync saved.
        if !self.streams_from(&id) {
            if let Some(store) = &self.catalog_store {
                store.remove(&id);
            }
            return;
        }
        match result {
            Ok(catalog) => {
                if let Some(e) = unsaved
                    && manual
                {
                    self.toast(format!("Catalogue non enregistré : {e}"));
                }
                self.catalogs.insert(id, catalog);
                self.online = true;
                self.rebuild_library();
            }
            Err(e) => {
                if matches!(e, SourceError::Unreachable(_)) {
                    self.online = false;
                }
                if manual {
                    self.toast(format!("Actualisation impossible : {e}"));
                }
            }
        }
    }

    /// A catalog read from the device: kept unless a sync brought a newer one.
    fn on_catalog_loaded(&mut self, id: SourceId, catalog: Catalog) {
        if !self.streams_from(&id)
            || self.catalogs.get(&id).is_some_and(|c| c.synced_at >= catalog.synced_at)
        {
            return;
        }
        self.catalogs.insert(id, catalog);
        self.rebuild_library();
    }

    /// Reads the saved catalogs off the UI thread (launch).
    fn load_catalogs(&mut self) {
        let Some(dir) = self.config_dir.clone() else {
            return;
        };
        let ids: Vec<SourceId> = self
            .sources
            .sources()
            .iter()
            .filter(|s| streams(&s.kind))
            .map(|s| s.id.clone())
            .collect();
        self.catalogs_loading = true;
        let tx = self.tx.clone();
        let waker = self.waker.clone();
        std::thread::spawn(move || {
            let store = CatalogStore::new(dir.clone());
            let saved = SavedAlbumsStore::new(dir);
            for id in ids {
                let albums = saved.load(&id);
                if !albums.is_empty() {
                    let _ = tx.send(Msg::SavedAlbumsLoaded(id.clone(), albums));
                }
                if let Some(catalog) = store.load(&id) {
                    let _ = tx.send(Msg::CatalogLoaded(id, catalog));
                }
            }
            let _ = tx.send(Msg::CatalogsReady);
            if let Some(w) = waker {
                w();
            }
        });
    }

    /// Starts the syncs that are due: a catalog older than 6 h (or none),
    /// and every 2 min without network.
    pub(crate) fn sync_due_catalogs(&mut self) {
        if self.catalogs_loading {
            return;
        }
        let now = unix_now();
        let due: Vec<SourceId> = self
            .sources
            .sources()
            .iter()
            .filter(|s| streams(&s.kind))
            .map(|s| s.id.clone())
            .filter(|id| {
                sync_due(
                    self.online,
                    self.catalogs.get(id).map(|c| c.synced_at),
                    now,
                    self.sync_started.get(id).map(|t| t.elapsed()),
                )
            })
            .collect();
        for id in due {
            self.sync_catalog(&id);
        }
    }

    /// Rebuilds the library from its own local tracks, with the catalogs as
    /// they now are (no rescan).
    pub(crate) fn rebuild_library(&mut self) {
        let local: Vec<Track> = self.tracks.iter().filter(|t| t.remote.is_none()).cloned().collect();
        self.set_library(local);
    }

    // ── Browsing and downloading from a server ────────────────────────────────

    /// Opens the artists page of a stored server.
    pub fn open_remote(&mut self, id: SourceId) {
        self.go(View::Remote(id));
    }

    /// The "Serveurs" button of the albums pages: the only server, or the
    /// settings where they are listed.
    pub fn open_servers(&mut self) {
        match self.sources.sources() {
            [] => {}
            [only] => {
                let id = only.id.clone();
                self.open_remote(id);
            }
            _ => {
                self.go(View::Settings);
                self.toast("Choisis un serveur dans les sources");
            }
        }
    }

    /// The view changed: a server page loads its content, any other page
    /// drops the answers still on their way.
    fn on_view_changed(&mut self) {
        if self.view.is_remote() {
            self.load_remote();
        } else {
            self.remote_gen += 1;
            self.remote.loading = false;
            self.remote.clear();
            // Decoded covers are large: they are fetched again on the next visit.
            self.remote_covers.clear();
        }
    }

    /// Asks the server for what the current page shows, off the UI thread.
    pub fn load_remote(&mut self) {
        enum Req {
            Artists,
            Featured,
            Search(String),
            Albums(RemoteRef),
            Tracks(RemoteRef),
        }
        self.remote_gen += 1;
        let generation = self.remote_gen;
        self.remote.clear();
        let (source, req) = match &self.view {
            View::Remote(id) => {
                let q = self.remote.query.text.trim().to_string();
                let req = if q.is_empty() {
                    if self.sources.sources().iter().any(|s| &s.id == id && discovery(&s.kind)) {
                        Req::Featured
                    } else {
                        Req::Artists
                    }
                } else {
                    Req::Search(q)
                };
                (id.clone(), req)
            }
            View::RemoteArtist(id, r) => (id.clone(), Req::Albums(r.clone())),
            View::RemoteAlbum(id, r) => (id.clone(), Req::Tracks(r.clone())),
            _ => {
                self.remote.loading = false;
                return;
            }
        };
        let Some(client) = self.client(&source) else {
            self.remote.loading = false;
            self.remote.error = Some("Serveur introuvable".into());
            return;
        };
        self.remote.loading = true;
        let tx = self.tx.clone();
        let waker = self.waker.clone();
        std::thread::spawn(move || {
            let result = match req {
                Req::Artists => client.artists().map(RemoteData::Artists),
                Req::Featured => client.featured().map(RemoteData::Featured),
                Req::Search(q) => client.search(&q).map(RemoteData::Search),
                Req::Albums(r) => client.artist_albums(&r).map(RemoteData::Albums),
                Req::Tracks(r) => client.album_tracks(&r).map(RemoteData::Tracks),
            }
            .map_err(|e| e.to_string());
            let _ = tx.send(Msg::Remote(generation, result));
            if let Some(w) = waker {
                w();
            }
        });
    }

    fn on_remote(&mut self, result: Result<RemoteData, String>) {
        self.remote.loading = false;
        match result {
            Ok(RemoteData::Artists(a)) => self.remote.artists = a,
            Ok(RemoteData::Albums(a) | RemoteData::Featured(a)) => self.remote.albums = a,
            Ok(RemoteData::Tracks(t)) => self.remote.tracks = t,
            Ok(RemoteData::Search(r)) => {
                self.remote.artists = r.artists;
                self.remote.albums = r.albums;
                self.remote.tracks = r.tracks;
            }
            Err(e) => {
                self.remote.error = Some(format!("Chargement impossible : {e}"));
                return;
            }
        }
        // The server answered: titles can be played and queued again.
        self.online = true;
    }

    /// Folds or unfolds a section of the search results.
    pub fn toggle_remote_section(&mut self, section: RemoteSection) {
        let folded = &mut self.remote.folded;
        match folded.iter().position(|s| *s == section) {
            Some(at) => {
                folded.remove(at);
            }
            None => folded.push(section),
        }
        if !self.demo {
            let ids: Vec<_> = self.remote.folded.iter().map(|s| s.id()).collect();
            save_setting("remote_folded", &ids.join(" "));
        }
    }

    /// Searches the server with the page's search box (Entrée).
    pub fn search_remote(&mut self) {
        if matches!(self.view, View::Remote(_)) {
            self.load_remote();
        }
    }

    pub fn clear_remote_search(&mut self) {
        self.remote.query.clear();
        self.search_remote();
    }

    /// Is this title already on the device?
    pub fn downloaded(&self, r: &RemoteRef) -> bool {
        self.book().index.contains_ref(r).is_some()
    }

    /// The offline folder, when it is known without any work (see `download_tracks`).
    fn known_offline_dir(&self) -> Option<PathBuf> {
        self.offline_dir
            .clone()
            .or_else(|| platform::offline_root_if_resolved().map(Path::to_path_buf))
    }

    /// Queues the titles that are not on the device yet. Their destinations
    /// are chosen here; the queue starts them once no scan is running.
    pub fn download_tracks(&mut self, source: SourceId, tracks: Vec<RemoteTrack>) {
        if self.refuse_download(&source) {
            return;
        }
        if self.whole_albums(&source) {
            // Only whole albums are sold: the titles' albums are downloaded.
            self.fetch_albums(source, AlbumFetch::Tracks(tracks));
            return;
        }
        match self.known_offline_dir() {
            Some(root) => self.queue_tracks(&root, source, tracks),
            None => {
                // The folder is resolved on a thread (JNI and disk on Android).
                let tx = self.tx.clone();
                let waker = self.waker.clone();
                std::thread::spawn(move || {
                    let root = platform::offline_root();
                    let _ = tx.send(Msg::OfflineReady(root, source, tracks));
                    if let Some(w) = waker {
                        w();
                    }
                });
            }
        }
    }

    fn queue_tracks(&mut self, root: &Path, source: SourceId, tracks: Vec<RemoteTrack>) {
        let Some(client) = self.client(&source) else {
            self.toast("Serveur introuvable");
            return;
        };
        // What is queued or held counts as taken: two titles whose names
        // collapse to the same file must not share a destination. Names are
        // compared ignoring case (Android storage, macOS and Windows do).
        let book = self.book.clone();
        let book = lock_book(&book);
        let mut taken: HashSet<String> = self
            .queued_destinations()
            .iter()
            .map(|p| path_case_key(p))
            .chain(book.index.paths().map(path_case_key))
            .collect();
        let mut known: HashSet<RemoteRef> = self
            .inflight
            .values()
            .map(|(_, r)| r.clone())
            .chain(self.held.iter().map(|h| h.origin().clone()))
            .collect();
        let mut planned = Vec::new();
        let mut dirs: HashMap<String, PathBuf> = HashMap::new();
        for track in tracks {
            if book.index.contains_ref(&track.r#ref).is_some() || !known.insert(track.r#ref.clone())
            {
                continue;
            }
            let dir = dirs
                .entry(offline_path::track_album_key(&track))
                .or_insert_with_key(|key| claim_album_dir(root, &track.album, key))
                .clone();
            let dest = offline_path::track_path(&dir, &track, &|p| {
                p.exists() || taken.contains(&path_case_key(p))
            });
            taken.insert(path_case_key(&dest));
            planned.push(Held::Track {
                source: client.clone(),
                track,
                dest,
            });
        }
        drop(book);
        if planned.is_empty() {
            self.toast("Déjà téléchargé");
        } else if self.scanning {
            // A scan deletes the `.part` files of the offline folder: wait for it.
            self.held.extend(planned);
            self.toast("Téléchargement dès la fin de l'analyse");
        } else {
            for job in planned {
                self.start_download(job);
            }
        }
    }

    /// Queues whole albums (a source selling whole albums only), each into
    /// its own folder. The titles already on the device are skipped; an album
    /// that has them all, or that is already on its way, is not queued.
    fn queue_albums(
        &mut self,
        root: &Path,
        source: SourceId,
        albums: Vec<(RemoteAlbum, Vec<RemoteTrack>)>,
    ) {
        let Some(client) = self.client(&source) else {
            self.toast("Serveur introuvable");
            return;
        };
        let mut known: HashSet<RemoteRef> = self
            .inflight
            .values()
            .map(|(_, r)| r.clone())
            .chain(self.held.iter().map(|h| h.origin().clone()))
            .collect();
        let mut planned = Vec::new();
        {
            let book = self.book();
            for (album, tracks) in albums {
                let skip: HashSet<RemoteRef> = tracks
                    .iter()
                    .filter(|t| book.index.contains_ref(&t.r#ref).is_some())
                    .map(|t| t.r#ref.clone())
                    .collect();
                let complete = !tracks.is_empty() && skip.len() == tracks.len();
                if complete || !known.insert(album.r#ref.clone()) {
                    continue;
                }
                let dir = claim_album_dir(root, &album.title, &offline_path::remote_album_key(&album));
                planned.push(Held::Album {
                    source: client.clone(),
                    album,
                    skip,
                    dir,
                });
            }
        }
        if planned.is_empty() {
            self.toast("Déjà téléchargé");
        } else if self.scanning {
            // A scan deletes the `.part` files of the offline folder: wait for it.
            self.held.extend(planned);
            self.toast("Téléchargement dès la fin de l'analyse");
        } else {
            for job in planned {
                self.start_download(job);
            }
        }
    }

    fn start_download(&mut self, job: Held) {
        let r#ref = job.origin().clone();
        let (id, dest) = match job {
            Held::Track {
                source,
                track,
                dest,
            } => (self.queue.enqueue(source, track, dest.clone()), dest),
            Held::Album {
                source,
                album,
                skip,
                dir,
            } => (self.queue.enqueue_album(source, album, skip, dir.clone()), dir),
        };
        self.inflight.insert(id, (dest, r#ref));
    }

    /// Starts the downloads held back by a scan, now finished.
    fn flush_held(&mut self) {
        if self.scanning {
            return;
        }
        for job in std::mem::take(&mut self.held) {
            self.start_download(job);
        }
    }

    /// Destinations of the downloads queued, running or held.
    pub(crate) fn queued_destinations(&self) -> Vec<PathBuf> {
        self.inflight
            .values()
            .map(|(dest, _)| dest.clone())
            .chain(self.held.iter().map(|h| h.dest().to_path_buf()))
            .collect()
    }

    /// "Tout télécharger" on an album: its titles are listed first when the
    /// page does not hold them.
    pub fn download_album(&mut self, source: SourceId, album: RemoteRef) {
        if self.refuse_download(&source) {
            return;
        }
        if self.whole_albums(&source) {
            let artist = match &self.view {
                View::RemoteArtist(_, artist) => Some(artist.clone()),
                _ => None,
            };
            self.toast("Préparation du téléchargement…");
            self.fetch_albums(source, AlbumFetch::Album(album, artist));
            return;
        }
        let on_page = matches!(&self.view, View::RemoteAlbum(_, r) if *r == album);
        if on_page && !self.remote.loading && !self.remote.tracks.is_empty() {
            let tracks = self.remote.tracks.clone();
            self.download_tracks(source, tracks);
        } else {
            self.fetch_tracks(source, Fetch::Album(album));
        }
    }

    /// "Tout télécharger" on an artist: every title of every album.
    pub fn download_artist(&mut self, source: SourceId, artist: RemoteRef) {
        if self.refuse_download(&source) {
            return;
        }
        if self.whole_albums(&source) {
            self.toast("Préparation du téléchargement…");
            self.fetch_albums(source, AlbumFetch::Artist(artist));
            return;
        }
        self.fetch_tracks(source, Fetch::Artist(artist));
    }

    /// Resolves what is asked into whole albums and their titles, on a
    /// thread (the server may be asked), then queues them (`AlbumsFetched`).
    fn fetch_albums(&mut self, source: SourceId, what: AlbumFetch) {
        let Some(client) = self.client(&source) else {
            self.toast("Serveur introuvable");
            return;
        };
        let known_root = self.known_offline_dir();
        let tx = self.tx.clone();
        let waker = self.waker.clone();
        std::thread::spawn(move || {
            let albums = || -> Result<Vec<RemoteAlbum>, domain::errors::SourceError> {
                Ok(match what {
                    AlbumFetch::Album(album, artist) => {
                        let first = client.album_tracks(&album)?.into_iter().next();
                        let found = first
                            .and_then(|t| client.album_of(&t.r#ref))
                            .or_else(|| client.album_of(&album));
                        let found = match (found, artist) {
                            (Some(a), _) => Some(a),
                            (None, Some(artist)) => client
                                .artist_albums(&artist)?
                                .into_iter()
                                .find(|a| a.r#ref == album),
                            (None, None) => None,
                        };
                        found.into_iter().collect()
                    }
                    AlbumFetch::Artist(artist) => client.artist_albums(&artist)?,
                    AlbumFetch::Tracks(tracks) => {
                        let mut seen = HashSet::new();
                        tracks
                            .iter()
                            .filter_map(|t| client.album_of(&t.r#ref))
                            .filter(|a| seen.insert(a.r#ref.clone()))
                            .collect()
                    }
                })
            };
            let result = albums().and_then(|albums| {
                albums
                    .into_iter()
                    .map(|a| client.album_tracks(&a.r#ref).map(|t| (a, t)))
                    .collect::<Result<Vec<_>, _>>()
            });
            // Resolved here, so that the UI thread finds it known.
            if known_root.is_none() {
                platform::offline_root();
            }
            let _ = tx.send(Msg::AlbumsFetched(source, result.map_err(|e| e.to_string())));
            if let Some(w) = waker {
                w();
            }
        });
    }

    fn fetch_tracks(&mut self, source: SourceId, what: Fetch) {
        let Some(client) = self.client(&source) else {
            self.toast("Serveur introuvable");
            return;
        };
        self.toast("Préparation du téléchargement…");
        let tx = self.tx.clone();
        let waker = self.waker.clone();
        std::thread::spawn(move || {
            let list = || -> Result<Vec<RemoteTrack>, domain::errors::SourceError> {
                match &what {
                    Fetch::Album(a) => client.album_tracks(a),
                    Fetch::Artist(a) => {
                        let mut all = Vec::new();
                        for album in client.artist_albums(a)? {
                            all.extend(client.album_tracks(&album.r#ref)?);
                        }
                        Ok(all)
                    }
                }
            };
            let result = list().map_err(|e| e.to_string());
            let _ = tx.send(Msg::Fetched(source, result));
            if let Some(w) = waker {
                w();
            }
        });
    }

    /// Asks before deleting the downloaded files of these titles.
    pub fn ask_delete_remote(&mut self, refs: &[RemoteRef]) {
        let book = self.book();
        let paths: Vec<PathBuf> = refs
            .iter()
            .filter_map(|r| book.index.contains_ref(r).map(Path::to_path_buf))
            .collect();
        drop(book);
        if !paths.is_empty() {
            self.pending_remote_delete = Some(paths);
        }
    }

    pub fn confirm_delete_remote(&mut self) {
        for path in self.pending_remote_delete.take().unwrap_or_default() {
            self.delete_download(&path);
        }
    }

    pub fn cancel_delete_remote(&mut self) {
        self.pending_remote_delete = None;
    }

    /// How many titles the open deletion question is about.
    pub fn pending_delete_count(&self) -> Option<usize> {
        self.pending_remote_delete.as_ref().map(Vec::len)
    }

    /// The cover of a server's album, once fetched (it is requested on first use).
    pub fn remote_cover(&self, source: &SourceId, cover: &str) -> Option<&Image> {
        let key = cover_key(source, cover);
        match self.remote_covers.get(&key) {
            Some(Cover::Ready(image)) => Some(image),
            Some(_) => None,
            None => {
                PENDING_REMOTE_COVERS.with(|p| p.borrow_mut().push((source.clone(), cover.into())));
                None
            }
        }
    }

    pub(crate) fn request_remote_cover(&mut self, source: SourceId, cover: String) {
        let key = cover_key(&source, &cover);
        if self.remote_covers.contains_key(&key) {
            return;
        }
        let Some(client) = self.client(&source) else {
            return;
        };
        self.remote_covers.insert(key.clone(), Cover::Loading);
        let _ = self.remote_art_sender().send((CoverFor::Page(key), client, cover));
    }

    /// Replaces the server clients (previews and tests).
    pub fn set_client_override(&mut self, client: Arc<dyn MusicSourcePort>) {
        self.client_override = Some(client);
    }

    /// Gives the app a download queue of its own, reporting to this app only.
    #[cfg(test)]
    pub(crate) fn use_private_queue(&mut self) {
        let tx = self.tx.clone();
        let book = self.book.clone();
        self.queue = Arc::new(DownloadUseCase::new(Arc::new(move |e| {
            let _ = tx.send(book_event(&book, e));
        })));
    }

    /// What the queue's callback does with an event (worker side), without
    /// the UI draining it.
    #[cfg(test)]
    pub(crate) fn worker_event(&self, event: DownloadEvent) {
        let _ = self.tx.send(book_event(&self.book, event));
    }

    /// The bookkeeping of `worker_event`, returning what the UI would be told.
    #[cfg(test)]
    pub(crate) fn worker_event_msg(&self, event: DownloadEvent) -> Msg {
        book_event(&self.book, event)
    }

    #[cfg(test)]
    pub(crate) fn remote_cover_count(&self) -> usize {
        self.remote_covers.len()
    }

    #[cfg(test)]
    pub(crate) fn set_offline_dir(&mut self, dir: PathBuf) {
        self.offline_dir = Some(dir);
    }

    /// Preview scene: two servers and the add form, a test result shown.
    pub fn demo_sources(&mut self) {
        // A throwaway store: the preview must not touch the real sources.
        let dir = std::env::temp_dir().join(format!("lu-demo-sources-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        self.sources = SourceStore::load(dir);
        for (name, url, user) in [
            ("Maison", "https://musique.exemple.fr", "alice"),
            ("Salon (NAS)", "http://192.168.1.20:4533", "alice"),
        ] {
            let _ = self.sources.add(
                Source {
                    id: SourceId::new(),
                    kind: SourceKind::Subsonic,
                    name: name.into(),
                    base_url: url.into(),
                    user: user.into(),
                    format: None,
                },
                "demo",
            );
        }
        self.open_source_form(None);
        if let Some(f) = &mut self.source_form {
            f.name = TextEdit::new("Bureau");
            f.url = TextEdit::new("http://192.168.1.30:4533");
            f.user = TextEdit::new("alice");
            f.password = TextEdit::new("demo").secure();
            f.result = Some(Ok(()));
        }
    }

    /// Preview scene: an album of a server, some titles already downloaded.
    pub fn demo_browse(&mut self) {
        // Throwaway stores: the preview must not touch the real ones.
        let dir = std::env::temp_dir().join(format!("lu-demo-browse-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        self.sources = SourceStore::load(dir.clone());
        self.book().index = DownloadIndex::load(dir.join("downloads.json"));
        let id = SourceId::new();
        let _ = self.sources.add(
            Source {
                id: id.clone(),
                kind: SourceKind::Subsonic,
                name: "Maison".into(),
                base_url: "https://musique.exemple.fr".into(),
                user: "alice".into(),
                format: None,
            },
            "demo",
        );
        self.client_override = Some(Arc::new(DemoSource));
        let rref = |item: &str| RemoteRef {
            source: id.clone(),
            item: item.into(),
        };
        let titles = [
            ("Sel", 214),
            ("Phare", 187),
            ("Écume", 241),
            ("Ressac", 203),
            ("Marée haute", 268),
            ("Jusant", 175),
        ];
        self.remote.tracks = titles
            .iter()
            .enumerate()
            .map(|(i, (title, secs))| RemoteTrack {
                r#ref: rref(&format!("t{}", i + 1)),
                title: (*title).into(),
                artist: "Nova Lune".into(),
                album: "Marées".into(),
                album_id: Some("al1".into()),
                track_number: Some(i as u32 + 1),
                duration: Some(Duration::from_secs(*secs)),
                size: None,
                suffix: "mp3".into(),
                cover: Some("al1".into()),
            })
            .collect();
        for item in ["t1", "t2", "t5"] {
            self.book()
                .index
                .insert(PathBuf::from(format!("/demo/{item}.mp3")), rref(item));
        }
        self.history = vec![
            View::Albums,
            View::Remote(id.clone()),
            View::RemoteArtist(id.clone(), rref("ar1")),
        ];
        let album = rref("al1");
        self.view = View::RemoteAlbum(id, album);
    }

    /// Previews: the « Diffuser sur… » sheet with two devices found, one of
    /// them on another version.
    pub fn demo_cast(&mut self) {
        let device = |id: &str, name: &str, proto| CastDevice {
            id: id.into(),
            name: name.into(),
            host: "192.168.1.20".into(),
            port: 4242,
            proto,
            kind: domain::entities::cast::DeviceKind::Unicorns,
        };
        self.demo_devices = vec![
            device("salon", "Salon", domain::entities::cast::CAST_PROTO),
            device("bureau", "Bureau", domain::entities::cast::CAST_PROTO + 1),
        ];
        self.now_playing = true;
        self.cast_sheet = true;
    }

    /// Previews: a device asks to cast here.
    pub fn demo_pair(&mut self) {
        let (reply, _) = std::sync::mpsc::sync_channel(1);
        self.pair_ask = Some(PairAsk { id: "pixel".into(), name: "Pixel 8".into(), reply });
    }

    /// Preview scene: a few downloads in flight, the panel open.
    pub fn demo_downloads(&mut self) {
        let rows = [
            (
                "Chaleur",
                3_400_000,
                Some(8_000_000),
                DownloadState::Running,
            ),
            ("Sable", 0, None, DownloadState::Waiting),
            ("Oasis", 0, None, DownloadState::Waiting),
        ];
        self.downloads = rows
            .into_iter()
            .enumerate()
            .map(|(i, (title, done, total, state))| DownloadRow {
                done,
                total,
                state,
                rate: (state == DownloadState::Running).then_some(2_400_000),
                ..DownloadRow::new(i as JobId, title.into())
            })
            .collect();
        self.show_downloads = true;
    }

    pub fn cancel_download(&mut self, id: JobId) {
        self.queue.cancel(id);
    }

    pub fn cancel_all_downloads(&mut self) {
        self.queue.cancel_all();
    }

    /// Looks for a newer release in the background. `manual` reports the
    /// outcome even when there is nothing new.
    pub fn check_updates(&mut self, manual: bool) {
        if matches!(
            self.update,
            UpdateState::Checking | UpdateState::Downloading(_) | UpdateState::Installed(_)
        ) {
            return;
        }
        self.update = UpdateState::Checking;
        self.update_dismissed = false;
        let tx = self.tx.clone();
        let waker = self.waker.clone();
        std::thread::spawn(move || {
            let state = match update::check() {
                Ok(Some(r)) => UpdateState::Available(r),
                Ok(None) => UpdateState::UpToDate,
                Err(e) if manual => UpdateState::Failed(e),
                Err(_) => UpdateState::Idle,
            };
            let _ = tx.send(Msg::Update(state));
            if let Some(w) = waker {
                w();
            }
        });
    }

    /// Installs the available release: in place on desktop, through the
    /// system's package installer on Android (once more when already
    /// downloaded: after allowing installs, or a dismissed confirmation).
    pub fn install_update(&mut self, tx: &mut Tx) {
        if let UpdateState::Installed(_) = self.update
            && !update::SELF_REPLACE
        {
            if let Err(e) = update::reinstall() {
                self.toast(format!("Mise à jour : {e}"));
            }
            return;
        }
        let UpdateState::Available(rel) = self.update.clone() else {
            return;
        };
        if !update::IN_APP || rel.asset_url.is_none() {
            let url = rel
                .asset_url
                .clone()
                .unwrap_or_else(|| rel.page_url.clone());
            if tx.open_url(&url).is_err() {
                self.toast("Impossible d'ouvrir le lien de téléchargement");
            }
            return;
        }
        self.update = UpdateState::Downloading(rel.clone());
        let sender = self.tx.clone();
        let waker = self.waker.clone();
        std::thread::spawn(move || {
            let state = match update::install(&rel) {
                Ok(()) => UpdateState::Installed(rel),
                Err(e) => UpdateState::Failed(e),
            };
            let _ = sender.send(Msg::Update(state));
            if let Some(w) = waker {
                w();
            }
        });
    }

    pub fn restart(&mut self, tx: &mut Tx) {
        match update::relaunch() {
            Ok(()) => tx.quit(),
            Err(e) => self.toast(format!("Redémarrage impossible : {e}")),
        }
    }

    // ── Sorting ───────────────────────────────────────────────────────────────

    pub fn set_sort(&mut self, sort: Sort) {
        if sort == self.sort {
            return;
        }
        self.sort = sort;
        self.resort();
        if !self.demo {
            save_setting("sort", sort.id());
        }
    }

    /// Recomputes the track, album and artist orders for `self.sort`.
    fn resort(&mut self) {
        let tracks = &self.tracks;
        let root = &self.lib_root;
        let mut order: Vec<usize> = (0..tracks.len()).collect();
        match self.sort {
            // A server's title has no file: after the files, by album.
            Sort::Folders => order.sort_by_cached_key(|&i| {
                let t = &tracks[i];
                if t.remote.is_some() {
                    return (true, remote_key(t));
                }
                (false, path_key(t.path.strip_prefix(root).unwrap_or(&t.path)))
            }),
            Sort::Title => order.sort_by_cached_key(|&i| natural(&tracks[i].title)),
            Sort::Artist => order.sort_by_cached_key(|&i| {
                let t = &tracks[i];
                (
                    natural(&t.artist),
                    t.year,
                    natural(&t.album),
                    t.track_number.unwrap_or(u32::MAX),
                    natural(&t.title),
                )
            }),
            Sort::Album => order.sort_by_cached_key(|&i| {
                let t = &tracks[i];
                (
                    natural(&t.album),
                    natural(&t.artist),
                    t.track_number.unwrap_or(u32::MAX),
                    natural(&t.title),
                )
            }),
        }
        // Rank of each track in that order: albums and artists follow it.
        let mut rank = vec![0; tracks.len()];
        for (r, &i) in order.iter().enumerate() {
            rank[i] = r;
        }
        let first = |a: &Album| {
            a.tracks
                .iter()
                .map(|&t| rank[t])
                .min()
                .unwrap_or(usize::MAX)
        };
        let mut album_order: Vec<usize> = (0..self.albums.len()).collect();
        match self.sort {
            Sort::Folders | Sort::Artist => album_order.sort_by_key(|&a| first(&self.albums[a])),
            Sort::Title | Sort::Album => album_order.sort_by_cached_key(|&a| {
                (
                    natural(&self.albums[a].title),
                    natural(&self.albums[a].artist),
                )
            }),
        }
        let mut artist_order: Vec<usize> = (0..self.artists.len()).collect();
        if self.sort == Sort::Folders {
            artist_order.sort_by_key(|&ar| {
                self.artists[ar]
                    .albums
                    .iter()
                    .map(|&a| first(&self.albums[a]))
                    .min()
                    .unwrap_or(usize::MAX)
            });
        }
        self.order = order;
        self.album_order = album_order;
        self.artist_order = artist_order;
        *self.filter_cache.borrow_mut() = None;
    }

    /// Folder of a track, relative to the library folder ("" at its top).
    pub fn folder_of(&self, track: usize) -> String {
        // A server's title has no folder: it goes under its server's name.
        if let Some(r) = &self.tracks[track].remote {
            return self
                .sources
                .sources()
                .iter()
                .find(|s| s.id == r.source)
                .map_or_else(|| "Serveur".to_string(), |s| s.name.clone());
        }
        let path = &self.tracks[track].path;
        let dir = path.parent().unwrap_or(path);
        let rel = dir.strip_prefix(&self.lib_root).unwrap_or(dir);
        rel.components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" / ")
    }

    // ── Music folder ──────────────────────────────────────────────────────────

    pub fn open_browser(&mut self) {
        let start = PathBuf::from(self.music_dir.text.trim());
        self.browser = Some(Browser::open(&start));
    }

    /// Uses the folder shown in the browser as the music folder.
    pub fn pick_browsed(&mut self) {
        if let Some(b) = self.browser.take() {
            self.set_dir_and_scan(b.path);
        }
    }

    /// Asks Android for the storage permission (or opens the app settings).
    pub fn ask_access(&mut self) {
        if !platform::request_storage() {
            self.toast("Autorise « Musique et audio » dans les réglages Android de l'app");
        }
    }

    pub fn set_dir_and_scan(&mut self, dir: PathBuf) {
        self.music_dir = TextEdit::new(dir.to_string_lossy().into_owned());
        self.scan();
    }

    // ── Album artist ──────────────────────────────────────────────────────────

    /// Distinct folders holding the tracks of `album`.
    fn album_folders(&self, album: usize) -> Vec<PathBuf> {
        let mut folders: Vec<PathBuf> = Vec::new();
        for &t in &self.albums[album].tracks {
            // A server's title has no folder.
            if self.tracks[t].remote.is_some() {
                continue;
            }
            let folder = self.tracks[t].path.parent().unwrap_or(Path::new(""));
            if !folders.iter().any(|f| f == folder) {
                folders.push(folder.to_path_buf());
            }
        }
        folders
    }

    /// Has the user chosen an artist for (a folder of) this album?
    pub fn album_has_chosen_artist(&self, album: usize) -> bool {
        let title = &self.albums[album].title;
        self.album_folders(album)
            .iter()
            .any(|f| self.album_artists.get(f, title).is_some())
    }

    pub fn open_album_artist_sheet(&mut self, album: usize) {
        let Some(a) = self.albums.get(album) else {
            return;
        };
        self.album_artist_sheet = Some(AlbumArtistSheet {
            album: a.key.clone(),
            name: TextEdit::new(""),
        });
    }

    pub fn close_album_artist_sheet(&mut self) {
        self.album_artist_sheet = None;
    }

    fn sheet_album(&self) -> Option<usize> {
        let key = &self.album_artist_sheet.as_ref()?.album;
        self.albums.iter().position(|a| &a.key == key)
    }

    /// « Valider » : the artist typed in the field. An empty name keeps the sheet open.
    pub fn save_album_artist_sheet(&mut self) {
        let Some(sheet) = &self.album_artist_sheet else {
            return;
        };
        let name = sheet.name.text.trim().to_string();
        let Some(album) = self.sheet_album() else {
            self.album_artist_sheet = None;
            return;
        };
        if name.is_empty() {
            self.toast("Entre le nom de l'artiste");
            return;
        }
        self.album_artist_sheet = None;
        self.assign_album_artist(album, name);
    }

    /// « Rétablir » : back to the artists of the files.
    pub fn reset_album_artist_sheet(&mut self) {
        if let Some(album) = self.sheet_album() {
            self.clear_album_artist(album);
        }
        self.album_artist_sheet = None;
    }

    /// Makes `artist` the artist of every folder holding the album's tracks,
    /// saves it and regroups the library. An empty name is refused.
    pub fn assign_album_artist(&mut self, album: usize, artist: String) {
        let artist = artist.trim().to_string();
        if artist.is_empty() || album >= self.albums.len() {
            return;
        }
        let title = self.albums[album].title.clone();
        for folder in self.album_folders(album) {
            self.album_artists
                .set(folder, title.clone(), artist.clone());
        }
        self.regroup_after_album_artist(album);
    }

    /// Removes the choices made for the album's folders and regroups the library.
    pub fn clear_album_artist(&mut self, album: usize) {
        if album >= self.albums.len() {
            return;
        }
        let title = self.albums[album].title.clone();
        for folder in self.album_folders(album) {
            self.album_artists.clear(&folder, &title);
        }
        self.regroup_after_album_artist(album);
    }

    /// Saves the associations and rebuilds the library from the repository's
    /// own tracks (no rescan; `App::tracks` already carry the old choices).
    /// The page stays on the album holding the same first track.
    fn regroup_after_album_artist(&mut self, album: usize) {
        crate::album_artists::publish(&self.album_artists);
        if let Some(path) = &self.album_artists_path
            && self.album_artists.save(path).is_err()
        {
            self.toast("Impossible d'enregistrer l'artiste de l'album");
        }
        let Ok(tracks) = services().library.get_all_tracks() else {
            self.toast("Bibliothèque illisible");
            return;
        };
        let first = self.tracks[self.albums[album].tracks[0]].id.clone();
        // Pages hold indices: note what they point at before they move.
        let album_keys: Vec<String> = self.albums.iter().map(|a| a.key.clone()).collect();
        let artist_names: Vec<String> = self.artists.iter().map(|a| a.name.clone()).collect();
        let (view, history) = (self.view.clone(), std::mem::take(&mut self.history));
        self.set_library(tracks);
        let moved_album = self.by_id.get(&first).map(|&t| self.album_of[t]);
        let remap = |v: &View| -> Option<View> {
            Some(match v {
                View::Album(i) if *i == album => View::Album(moved_album?),
                View::Album(i) => {
                    let key = album_keys.get(*i)?;
                    View::Album(self.albums.iter().position(|a| &a.key == key)?)
                }
                View::Artist(i) => {
                    let name = artist_names.get(*i)?;
                    View::Artist(self.artists.iter().position(|a| &a.name == name)?)
                }
                other => other.clone(),
            })
        };
        self.history = history.iter().filter_map(remap).collect();
        self.view = remap(&view).unwrap_or(View::Albums);
    }

    // ── Internals ─────────────────────────────────────────────────────────────

    /// Shows `tracks` (the files on the device) with the servers' titles
    /// they do not already have.
    pub(crate) fn set_library(&mut self, tracks: Vec<Track>) {
        let current = self.player.current.clone();
        // The associations apply to this fresh copy, never to tracks already
        // changed by an earlier call.
        let mut tracks = tracks;
        let mut album_artist = self.album_artists.apply(&mut tracks);
        let remote = self.merge_catalogs(&tracks);
        // A title joining a local album takes that album's chosen artist.
        let chosen: HashMap<(&str, &str), &String> = tracks
            .iter()
            .zip(&album_artist)
            .filter_map(|(t, a)| Some(((t.album.as_str(), t.artist.as_str()), a.as_ref()?)))
            .collect();
        let remote_artist: Vec<Option<String>> = remote
            .iter()
            .map(|t| chosen.get(&(t.album.as_str(), t.artist.as_str())).map(|a| (*a).clone()))
            .collect();
        album_artist.extend(remote_artist);
        self.publish_remote_tracks(&remote);
        self.prune_explored();
        tracks.extend(remote);
        self.tracks = tracks;
        self.haystack = self
            .tracks
            .iter()
            .map(|t| normalize(&format!("{} {} {}", t.title, t.artist, t.album)))
            .collect();
        self.by_id = self
            .tracks
            .iter()
            .enumerate()
            .map(|(i, t)| (t.id.clone(), i))
            .collect();

        // Albums, keyed by (album, album artist), sorted by title. The album
        // artist is the one chosen for the album, else the track's.
        let mut index: HashMap<(String, String), usize> = HashMap::new();
        let mut albums: Vec<Album> = Vec::new();
        for (i, t) in self.tracks.iter().enumerate() {
            let artist = album_artist[i].clone().unwrap_or_else(|| t.artist.clone());
            let k = (t.album.clone(), artist.clone());
            let a = *index.entry(k).or_insert_with(|| {
                albums.push(Album {
                    key: format!("{}\u{1f}{}", t.album, artist),
                    title: t.album.clone(),
                    artist,
                    year: t.year,
                    tracks: Vec::new(),
                    has_local: false,
                });
                albums.len() - 1
            });
            albums[a].tracks.push(i);
            albums[a].has_local |= t.remote.is_none();
        }
        for a in &mut albums {
            let tracks = &self.tracks;
            a.tracks.sort_by_cached_key(|&i| {
                let t = &tracks[i];
                // A server's title has no file name: its title stands in.
                let name = match &t.remote {
                    Some(_) => vec![natural(&t.title)],
                    None => path_key(&t.path),
                };
                (t.track_number.unwrap_or(u32::MAX), name)
            });
        }
        albums.sort_by_cached_key(|a| normalize(&a.title));
        self.album_of = vec![0; self.tracks.len()];
        for (ai, a) in albums.iter().enumerate() {
            for &t in &a.tracks {
                self.album_of[t] = ai;
            }
        }
        self.albums = albums;
        self.folders = folder_tree::build(
            &self.lib_root,
            crate::platform::offline_root_if_resolved(),
            self.tracks
                .iter()
                .enumerate()
                .filter(|(_, t)| t.remote.is_none())
                .map(|(i, t)| (i, t.path.as_path())),
        );

        let mut artists: Vec<Artist> = Vec::new();
        let mut aidx: HashMap<String, usize> = HashMap::new();
        for (ai, a) in self.albums.iter().enumerate() {
            let i = *aidx.entry(a.artist.clone()).or_insert_with(|| {
                artists.push(Artist {
                    name: a.artist.clone(),
                    albums: Vec::new(),
                    track_count: 0,
                });
                artists.len() - 1
            });
            artists[i].albums.push(ai);
            artists[i].track_count += a.tracks.len();
        }
        artists.sort_by_cached_key(|a| normalize(&a.name));
        self.artists = artists;
        self.resort();

        self.covers.clear();
        self.requested = vec![false; self.albums.len()];
        if !matches!(
            self.view,
            View::Tracks
                | View::Albums
                | View::Artists
                | View::Settings
                | View::Playlists
                | View::Playlist(_)
        ) && !self.view.is_remote()
        {
            self.view = View::Albums;
            self.history.clear();
        }
        if current.is_some() {
            self.request_current_cover();
        }
    }

    /// Hands the player the servers' titles of the library. Those it holds
    /// (current or queued) stay findable even when they left the library
    /// (downloaded since, or gone from the server's catalog).
    fn publish_remote_tracks(&self, remote: &[Track]) {
        // Player, then the remote titles: the order the player takes them in.
        let p = services().player.lock().unwrap_or_else(|e| e.into_inner());
        let held: HashSet<&TrackId> = p
            .queue()
            .tracks()
            .iter()
            .chain(p.get_state().current_track_id.as_ref())
            .collect();
        let mut map = services().remote_tracks.write().unwrap_or_else(|e| e.into_inner());
        let mut next: HashMap<TrackId, Track> =
            remote.iter().map(|t| (t.id.clone(), t.clone())).collect();
        for (id, t) in map.drain() {
            if held.contains(&id) {
                next.entry(id).or_insert(t);
            }
        }
        *map = next;
        drop(map);
        // Their covers, for the notification (looked up off the UI thread).
        let mut covers = services().remote_covers.write().unwrap_or_else(|e| e.into_inner());
        let mut next: HashMap<TrackId, (SourceId, String)> = remote
            .iter()
            .filter_map(|t| {
                let (source, i) = self.remote_index.get(&t.id)?;
                let cover = self.catalogs.get(source)?.tracks.get(*i)?.cover.clone()?;
                Some((t.id.clone(), (source.clone(), cover)))
            })
            .collect();
        for (id, c) in covers.drain() {
            if held.contains(&id) {
                next.entry(id).or_insert(c);
            }
        }
        *covers = next;
    }

    /// The servers' titles to add to these local tracks, with `remote_index`
    /// filled for them. The streaming sources are taken in their stored order.
    fn merge_catalogs(&mut self, local: &[Track]) -> Vec<Track> {
        self.remote_index.clear();
        let downloaded: HashSet<RemoteRef> = self.book().index.refs().cloned().collect();
        let mut out = Vec::new();
        for source in self.sources.sources() {
            if !streams(&source.kind) {
                continue;
            }
            let Some(cat) = self.catalogs.get(&source.id) else {
                continue;
            };
            let added = catalog::merge(local, &cat.tracks, &|r| downloaded.contains(r));
            let at: HashMap<&str, usize> = cat
                .tracks
                .iter()
                .enumerate()
                .map(|(i, t)| (t.r#ref.item.as_str(), i))
                .collect();
            for t in &added {
                if let Some(i) = t.remote.as_ref().and_then(|r| at.get(r.item.as_str())) {
                    self.remote_index.insert(t.id.clone(), (source.id.clone(), *i));
                }
            }
            out.extend(added);
        }
        out
    }

    fn request_cover(&mut self, album: usize) {
        if self.requested.get(album).copied().unwrap_or(true) {
            return;
        }
        self.requested[album] = true;
        self.covers.insert(album, Cover::Loading);
        // The picture of a file of the album, else the server's cover.
        let local = self.albums[album]
            .tracks
            .iter()
            .copied()
            .find(|&t| self.tracks[t].remote.is_none());
        let Some(first) = local else {
            self.request_album_cover_from_server(album);
            return;
        };
        if self.art_tx.is_none() {
            self.art_tx = Some(spawn_artwork_worker(self.tx.clone(), self.waker.clone()));
        }
        let _ = self
            .art_tx
            .as_ref()
            .unwrap()
            .send((album, self.tracks[first].id.clone()));
    }

    /// The cover of an album that only servers have (see `remote_cover`).
    fn request_album_cover_from_server(&mut self, album: usize) {
        let found = self.albums[album].tracks.iter().find_map(|&t| {
            let cover = self.remote_track(t)?.cover.clone()?;
            Some((self.tracks[t].remote.as_ref()?.source.clone(), cover))
        });
        let client = found.as_ref().and_then(|(source, _)| self.client(source));
        let (Some((_, cover)), Some(client)) = (found, client) else {
            self.covers.insert(album, Cover::Missing);
            return;
        };
        self.remote_art_sender().send((CoverFor::Album(album), client, cover)).ok();
    }

    fn remote_art_sender(&mut self) -> &Sender<CoverRequest> {
        self.remote_art_tx
            .get_or_insert_with(|| spawn_remote_art_worker(self.tx.clone(), self.waker.clone()))
    }

    /// The playing track's artwork is always wanted (player bar, full screen).
    fn request_current_cover(&mut self) {
        if let Some(t) = self.current() {
            self.request_cover(self.album_of[t]);
        } else if let Some(id) = self.player.current.clone()
            && self.explored.contains_key(&id)
            && let Some((source, cover)) = self.explored_cover(&id)
        {
            self.request_remote_cover(source, cover);
        }
    }
}

thread_local! {
    static PENDING_COVERS: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
    static PENDING_REMOTE_COVERS: RefCell<Vec<(SourceId, String)>> =
        const { RefCell::new(Vec::new()) };
}

fn cover_key(source: &SourceId, cover: &str) -> String {
    format!("{source}/{cover}")
}

/// Fetches the covers of a server one after the other.
fn spawn_remote_art_worker(tx: Sender<Msg>, waker: Option<Waker>) -> Sender<CoverRequest> {
    let (req_tx, req_rx) = channel::<CoverRequest>();
    std::thread::spawn(move || {
        while let Ok((target, client, cover)) = req_rx.recv() {
            let art = client.cover(&cover, 320).ok();
            let msg = match target {
                CoverFor::Page(key) => Msg::RemoteCover(key, art),
                CoverFor::Album(album) => Msg::Artwork(album, art),
            };
            if tx.send(msg).is_err() {
                break;
            }
            if let Some(w) = &waker {
                w();
            }
        }
    });
    req_tx
}

fn spawn_artwork_worker(tx: Sender<Msg>, waker: Option<Waker>) -> Sender<(usize, TrackId)> {
    let (req_tx, req_rx) = channel::<(usize, TrackId)>();
    let library = services().library.clone();
    std::thread::spawn(move || {
        while let Ok((album, id)) = req_rx.recv() {
            let art = library.artwork(&id).ok().flatten().map(|a| a.data);
            if tx.send(Msg::Artwork(album, art)).is_err() {
                break;
            }
            if let Some(w) = &waker {
                w();
            }
        }
    });
    req_tx
}

/// The app icon (`scripts/draw-icon.py`).
const LOGO_PNG: &[u8] = include_bytes!("../../../assets/icon.png");

/// Applies what the background threads reported. Returns whether something on
/// screen changed.
fn drain_messages(s: &mut App) -> bool {
    let mut changed = false;
    while let Ok(msg) = s.rx.try_recv() {
        let mut redraw = true;
        match msg {
            Msg::Scanned { dir, tracks, error } => {
                s.scanning = false;
                let first = !s.loaded;
                s.loaded = true;
                if let Some(tracks) = tracks {
                    let n = tracks.len();
                    s.lib_root = dir.clone();
                    s.set_library(tracks);
                    if error.is_none() {
                        save_dir(&dir);
                        if !first || n > 0 {
                            s.toast(format!(
                                "{n} titre{} dans la bibliothèque",
                                if n > 1 { "s" } else { "" }
                            ));
                        }
                    }
                }
                // Before the permission is answered the music folder is expected to fail.
                if let Some(e) = error
                    && (!first || s.access == Access::Granted)
                {
                    s.toast(e);
                }
                s.flush_held();
                s.run_deferred_scan();
            }
            Msg::Cached { dir, tracks } => {
                // A scan that already ended is fresher.
                if !s.loaded {
                    s.lib_root = dir;
                    s.set_library(tracks);
                }
            }
            Msg::Artwork(album, Some(bytes)) => {
                if let Some(images) = &s.images {
                    let image = images.load_scaled(bytes, 320.0, 2.0);
                    s.covers.insert(album, Cover::Decoding(image));
                }
            }
            Msg::Artwork(album, None) => {
                s.covers.insert(album, Cover::Missing);
            }
            Msg::Update(state) => {
                match &state {
                    UpdateState::Installed(r) if update::SELF_REPLACE => s.toast(format!(
                        "Version {} installée : redémarre pour l'utiliser",
                        r.version
                    )),
                    UpdateState::Failed(e) => s.toast(format!("Mise à jour : {e}")),
                    _ => {}
                }
                s.update = state;
            }
            Msg::Download(event) => {
                // Progress that does not move the percentage is not a redraw.
                redraw = s.on_download(event);
            }
            Msg::SourceTested(generation, result) => {
                if let Some(f) = &mut s.source_form
                    && f.generation == generation
                    && f.testing
                {
                    f.testing = false;
                    f.result = Some(result);
                }
            }
            Msg::Landed { id, landed } => s.on_landed(id, landed),
            Msg::Remote(generation, result) => {
                // The user moved on: this answer belongs to another page.
                if generation != s.remote_gen {
                    redraw = false;
                } else {
                    s.on_remote(result);
                }
            }
            // Left the server pages meanwhile: the cover is not kept.
            Msg::RemoteCover(..) if !s.view.is_remote() => redraw = false,
            Msg::RemoteCover(key, bytes) => match (bytes, &s.images) {
                (Some(bytes), Some(images)) => {
                    let image = images.load_scaled(bytes, 320.0, 2.0);
                    s.remote_covers.insert(key, Cover::Decoding(image));
                }
                (None, _) => {
                    s.remote_covers.insert(key, Cover::Missing);
                }
                (Some(_), None) => redraw = false,
            },
            Msg::Fetched(source, result) => match result {
                Ok(tracks) if tracks.is_empty() => s.toast("Rien à télécharger"),
                Ok(tracks) => s.download_tracks(source, tracks),
                Err(e) => s.toast(format!("Téléchargement impossible : {e}")),
            },
            Msg::OfflineReady(root, source, tracks) => s.queue_tracks(&root, source, tracks),
            Msg::AlbumsFetched(source, result) => match result {
                Ok(albums) if albums.is_empty() => s.toast("Rien à télécharger"),
                Ok(albums) => {
                    let root = s.known_offline_dir().unwrap_or_else(platform::offline_root);
                    s.queue_albums(&root, source, albums);
                }
                Err(e) => s.toast(format!("Téléchargement impossible : {e}")),
            },
            Msg::CastWaiting { id, name } => {
                s.toast(format!("En attente d'acceptation sur {name}…"));
                s.cast_waiting = Some(id);
            }
            Msg::CastStarted(name) => {
                s.cast_waiting = None;
                s.cast_sheet = false;
                s.casting_to = Some(name);
                s.refresh();
            }
            Msg::CastFailed(reason) => {
                s.cast_waiting = None;
                s.toast(reason);
            }
            Msg::CastLost(name) => {
                s.cast_waiting = None;
                s.casting_to = None;
                s.toast(format!("Connexion perdue avec {name}"));
                s.refresh();
            }
            Msg::CastTakenOver(name) => {
                s.cast_waiting = None;
                s.casting_to = None;
                s.toast(format!("{name} diffuse maintenant un autre appareil"));
                s.refresh();
            }
            Msg::CastSkipped(title) => s.toast(crate::cast::skipped_message(&title)),
            Msg::CastToast(text) => s.toast(text),
            Msg::CastStopped(reason) => {
                s.cast_waiting = None;
                s.casting_to = None;
                s.toast(reason);
                s.refresh();
            }
            Msg::PairAsked { id, name, reply } => {
                // One question at a time: a second request is refused.
                if s.pair_ask.is_some() {
                    let _ = reply.send(false);
                } else {
                    s.pair_ask = Some(PairAsk { id, name, reply });
                }
            }
            Msg::PairClosed(id) => {
                if s.pair_ask.as_ref().is_some_and(|a| a.id == id) {
                    s.pair_ask = None;
                }
            }
            Msg::Receiving(name) => {
                s.receiving_from = Some(name);
                s.refresh();
            }
            Msg::ReceivingEnded => {
                s.receiving_from = None;
                s.refresh();
            }
            Msg::CatalogLoaded(id, catalog) => s.on_catalog_loaded(id, catalog),
            Msg::SavedAlbumsLoaded(id, albums) => {
                if s.streams_from(&id) {
                    s.saved_albums.entry(id).or_insert(albums);
                }
            }
            Msg::CatalogsReady => {
                // Launch: every server is synced once its saved catalog shows.
                s.catalogs_loading = false;
                let ids: Vec<SourceId> = s.sources.sources().iter().map(|x| x.id.clone()).collect();
                for id in ids {
                    s.sync_catalog(&id);
                }
            }
            Msg::CatalogSynced(id, result, unsaved) => s.on_catalog_synced(id, result, unsaved),
            Msg::PlaylistsUnsaved => {
                if !s.playlists_unsaved_told {
                    s.playlists_unsaved_told = true;
                    s.toast("Impossible d'enregistrer les playlists");
                }
            }
        }
        changed |= redraw;
    }
    changed
}

// ── Runtime hooks ────────────────────────────────────────────────────────────

pub fn setup(s: &mut App, waker: Waker) {
    if s.images.is_none() {
        s.images = Some(ImageCache::new(waker.clone()));
    }
    if s.logo.is_none()
        && let Some(images) = &s.images
    {
        s.logo = Some(images.load_scaled(LOGO_PNG, 30.0, 3.0));
    }
    platform::set_waker(waker.clone());
    let _ = DOWNLOAD_WAKER.set(waker.clone());
    *DOWNLOAD_SINK.lock().unwrap_or_else(|e| e.into_inner()) = Some((s.tx.clone(), s.book.clone()));
    if !s.demo {
        s.share_saver();
        session::start(waker.clone());
    }
    s.waker = Some(waker);
    if cfg!(target_os = "android") && !s.demo {
        // The system media volume does the attenuation (see `set_volume`).
        let _ = services().player.lock().unwrap().set_volume(1.0);
    }
    if !s.demo {
        let ids: Vec<SourceId> = s.sources.sources().iter().map(|x| x.id.clone()).collect();
        for id in &ids {
            s.connect_source(id);
        }
        s.load_catalogs();
        s.access = platform::storage_access();
        // The downloads are scanned even without the permission; the music
        // folder is scanned again when Android grants it (see `poll`).
        s.scan_quiet();
        let pruned = s.book().index.prune_missing();
        if pruned > 0 {
            s.save_index();
        }
        if std::env::var_os("LISTENING_UNICORNS_NO_UPDATE").is_none() {
            s.check_updates(false);
        }
        if s.cast.is_none()
            && let Some(dir) = &s.config_dir
        {
            s.cast = CastHub::start(dir, s.tx.clone());
        }
    }
}

/// Called by the runtime on wake-ups: drains background results, follows
/// playback and asks for the next wake-up while something is moving.
pub fn poll(s: &mut App, now: f64, tx: &mut Tx) -> bool {
    s.now = now;
    if let Some(notice) = s.startup_notice.take() {
        s.toast(notice);
    }
    let mut changed = false;

    let access = platform::storage_access();
    if access != s.access && !s.demo {
        changed = true;
        s.access = access;
        if access == Access::Granted {
            s.scan_quiet();
            if let Some(b) = &mut s.browser {
                b.refresh();
            }
        }
    }

    changed |= s.drain();

    if !s.demo {
        s.restore_playback();
        s.save_playback_if_changed();
    }

    // Covers asked for while building the view.
    let pending: Vec<usize> = PENDING_COVERS.with(|p| std::mem::take(&mut *p.borrow_mut()));
    for album in pending {
        s.request_cover(album);
    }

    let pending: Vec<_> = PENDING_REMOTE_COVERS.with(|p| std::mem::take(&mut *p.borrow_mut()));
    for (source, cover) in pending {
        s.request_remote_cover(source, cover);
    }
    let mut decoded_remote = Vec::new();
    for (key, cover) in &s.remote_covers {
        if let Cover::Decoding(img) = cover
            && (img.is_ready() || img.error().is_some())
        {
            decoded_remote.push((key.clone(), img.clone()));
        }
    }
    for (key, image) in decoded_remote {
        changed = true;
        let cover = if image.error().is_some() {
            Cover::Missing
        } else {
            Cover::Ready(image)
        };
        s.remote_covers.insert(key, cover);
    }

    // Finished decodes: keep the image.
    let mut decoded = Vec::new();
    for (&album, cover) in &s.covers {
        if let Cover::Decoding(img) = cover
            && (img.is_ready() || img.error().is_some())
        {
            decoded.push((album, img.clone()));
        }
    }
    for (album, image) in decoded {
        changed = true;
        let cover = if image.error().is_some() {
            Cover::Missing
        } else {
            Cover::Ready(image)
        };
        s.covers.insert(album, cover);
    }

    if s.demo {
        return changed;
    }

    // Playback (advanced by the `session` thread, which also runs while
    // the UI sleeps in the background; ticked here too for a smooth
    // position while the UI draws).
    let was = s.player.clone();
    let error = {
        let mut p = services().player.lock().unwrap();
        p.tick();
        p.take_error()
    };
    // What failed here, or on the playback thread meanwhile.
    s.on_stream_bytes(services().stream_cache.network_bytes());
    for e in session::take_errors().into_iter().chain(error) {
        s.on_playback_error(e);
        changed = true;
    }
    let snap = PlayerSnap::read().shown(session::ducked());
    if snap != was {
        let track_changed = snap.current != was.current;
        s.player = snap;
        if track_changed {
            s.request_current_cover();
        }
        changed = true;
    }
    if s.player.playing() {
        s.eq_phase = s.eq_phase.wrapping_add(1);
        changed = true;
        tx.wake_after(Duration::from_millis(250));
    }

    // Toasts expire.
    let before = s.toasts.len();
    s.toasts.retain(|t| t.until > now);
    if s.toasts.len() != before {
        changed = true;
    }
    if let Some(next) = s.toasts.iter().map(|t| t.until).reduce(f64::min) {
        tx.wake_after(Duration::from_secs_f64((next - now).max(0.05)));
    }
    if s.scanning {
        tx.wake_after(Duration::from_millis(300));
    }
    // The devices found come and go: the open sheet follows them.
    if s.cast_sheet {
        changed = true;
        tx.wake_after(Duration::from_secs(1));
    }
    // The servers' catalogs are synced again from time to time.
    s.sync_due_catalogs();
    if s.sources.sources().iter().any(|x| streams(&x.kind)) {
        tx.wake_after(Duration::from_secs(60));
    }
    changed
}

// ── Helpers ──────────────────────────────────────────────────────────────────

/// The kinds of source whose catalog shows in the library and streams.
fn streams(kind: &SourceKind) -> bool {
    matches!(
        kind,
        SourceKind::Subsonic
            | SourceKind::Bandcamp
            | SourceKind::Jamendo
            | SourceKind::InternetArchive
            | SourceKind::YouTubeMusic
    )
}

/// The kinds of source with no account, browsed through their featured albums.
pub fn discovery(kind: &SourceKind) -> bool {
    matches!(
        kind,
        SourceKind::Jamendo | SourceKind::InternetArchive | SourceKind::YouTubeMusic
    )
}

pub use application::catalog::normalize;

pub fn fmt_time(sec: f64) -> String {
    let s = if sec.is_finite() && sec > 0.0 {
        sec as u64
    } else {
        0
    };
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// `12430` as « 12 430 » (a plain space: the app shows no other separator).
fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// How long ago, rounded down: « à l'instant », « il y a 12 min », « il y a 2 h »,
/// « il y a 3 j ».
pub(crate) fn age_label(secs: u64) -> String {
    match secs {
        0..60 => "à l'instant".to_string(),
        60..3600 => format!("il y a {} min", secs / 60),
        3600..86400 => format!("il y a {} h", secs / 3600),
        _ => format!("il y a {} j", secs / 86400),
    }
}

/// Seconds since the UNIX epoch.
pub(crate) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Is a catalog sync due? Online: when the catalog is 6 h old (or missing)
/// and no sync started in the last 6 h. Offline: every 2 min, to see when
/// the network is back.
pub(crate) fn sync_due(online: bool, synced_at: Option<u64>, now: u64, since_last: Option<Duration>) -> bool {
    if !online {
        return since_last.is_none_or(|d| d >= OFFLINE_RETRY);
    }
    let stale = synced_at.is_none_or(|t| now.saturating_sub(t) >= SYNC_EVERY.as_secs());
    stale && since_last.is_none_or(|d| d >= SYNC_EVERY)
}

/// Order of a server's title among others (it has no path): artist, album,
/// number, title.
fn remote_key(t: &Track) -> Vec<String> {
    vec![
        natural(&t.artist),
        natural(&t.album),
        format!("{:012}", t.track_number.unwrap_or(u32::MAX)),
        natural(&t.title),
    ]
}

/// Case-insensitive key of a path, for collision checks.
fn path_case_key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

/// Is `path` an absolute path under `root`, without `..`? (No disk access.)
fn is_inside(path: &Path, root: &Path) -> bool {
    path.is_absolute()
        && root.is_absolute()
        && path != root
        && path.starts_with(root)
        && !path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
}

fn config_file() -> Option<PathBuf> {
    setting_file("music_dir")
}

fn setting_file(name: &str) -> Option<PathBuf> {
    let config = dirs::config_dir()?;
    let dir = config.join("listening-unicorns");
    // Settings saved before the rename live under the old name: move them once.
    let old = config.join("music-player");
    if !dir.exists() && old.is_dir() {
        let _ = std::fs::rename(&old, &dir);
    }
    Some(dir.join(name))
}

fn load_setting(name: &str) -> Option<String> {
    std::fs::read_to_string(setting_file(name)?).ok()
}

fn save_setting(name: &str, value: &str) {
    if let Some(f) = setting_file(name) {
        if let Some(parent) = f.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(f, value);
    }
}

/// Sort key where numbers compare by value: "2 x" < "10 x".
pub fn natural(s: &str) -> String {
    let n = normalize(s);
    let mut out = String::with_capacity(n.len() + 8);
    let mut digits = String::new();
    let flush = |digits: &mut String, out: &mut String| {
        if !digits.is_empty() {
            let trimmed = digits.trim_start_matches('0');
            out.push_str(&format!(
                "{:0>12}",
                if trimmed.is_empty() { "0" } else { trimmed }
            ));
            digits.clear();
        }
    };
    for c in n.chars() {
        if c.is_ascii_digit() {
            digits.push(c);
        } else {
            flush(&mut digits, &mut out);
            out.push(c);
        }
    }
    flush(&mut digits, &mut out);
    out
}

/// Path compared folder by folder, each name in natural order.
fn path_key(path: &std::path::Path) -> Vec<String> {
    path.components()
        .map(|c| natural(&c.as_os_str().to_string_lossy()))
        .collect()
}

fn load_dir() -> Option<PathBuf> {
    let p = std::fs::read_to_string(config_file()?).ok()?;
    let p = PathBuf::from(p.trim());
    p.is_dir().then_some(p)
}

fn save_dir(dir: &std::path::Path) {
    if let Some(f) = config_file() {
        if let Some(parent) = f.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(f, dir.to_string_lossy().as_bytes());
    }
}

/// The server of the preview scene: it only has a cover (the app icon).
struct DemoSource;

impl MusicSourcePort for DemoSource {
    fn ping(&self) -> Result<(), domain::errors::SourceError> {
        Ok(())
    }
    fn artists(&self) -> Result<Vec<RemoteArtist>, domain::errors::SourceError> {
        Ok(Vec::new())
    }
    fn artist_albums(
        &self,
        _: &RemoteRef,
    ) -> Result<Vec<RemoteAlbum>, domain::errors::SourceError> {
        Ok(Vec::new())
    }
    fn album_tracks(&self, _: &RemoteRef) -> Result<Vec<RemoteTrack>, domain::errors::SourceError> {
        Ok(Vec::new())
    }
    fn search(&self, _: &str) -> Result<SearchResults, domain::errors::SourceError> {
        Err(domain::errors::SourceError::NotFound)
    }
    fn cover(&self, _: &str, _: u32) -> Result<Vec<u8>, domain::errors::SourceError> {
        Ok(LOGO_PNG.to_vec())
    }
    fn download(
        &self,
        _: &RemoteRef,
        _: &mut dyn std::io::Write,
        _: &mut dyn FnMut(u64, Option<u64>) -> bool,
    ) -> Result<(), domain::errors::SourceError> {
        Err(domain::errors::SourceError::NotFound)
    }
}

// ── Preview scenes (headless `--snap --scene …`) ─────────────────────────────

/// Loads the library from `$MUSIC_DEMO_DIR` synchronously, with artwork, and
/// fakes a playing track: used to render screenshots without a sound card.
pub fn demo_scene(s: &mut App) {
    s.demo = true;
    let dir = std::env::var("MUSIC_DEMO_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| services().default_dir.clone());
    let lib = services().library.clone();
    let _ = lib.scan_and_index(&dir);
    s.lib_root = dir.clone();
    s.set_library(lib.get_all_tracks().unwrap_or_default());
    s.loaded = true;
    // Screenshots show a neutral folder name, whatever the scanned folder is.
    s.music_dir = TextEdit::new("~/Musique".to_string());
    s.resort();
    let images = ImageCache::new(Arc::new(|| {}));
    for a in 0..s.albums.len() {
        let first = s.albums[a].tracks[0];
        s.requested[a] = true;
        match lib.artwork(&s.tracks[first].id).ok().flatten() {
            Some(art) => {
                let image = images.load_scaled(art.data, 320.0, 2.0);
                let _ = image.wait();
                s.covers.insert(a, Cover::Ready(image));
            }
            None => {
                s.covers.insert(a, Cover::Missing);
            }
        }
    }
    s.images = Some(images);
    if let Some(album) = s.albums.iter().position(|a| a.tracks.len() >= 4) {
        let list = s.albums[album].tracks.clone();
        let t = list[1];
        s.player = PlayerSnap {
            status: PlaybackStatus::Playing,
            current: Some(s.tracks[t].id.clone()),
            position: 4.0,
            duration: s.tracks[t]
                .duration
                .map(|d| d.as_secs_f64())
                .unwrap_or(10.0),
            volume: 0.7,
            shuffle: false,
            repeat: RepeatMode::All,
            queue: list.iter().map(|&i| s.tracks[i].id.clone()).collect(),
            queue_index: Some(1),
            external: None,
            loading: false,
        };
        s.eq_phase = 3;
        s.request_current_cover();
    }
}
