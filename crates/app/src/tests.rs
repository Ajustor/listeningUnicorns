//! Headless UI tests: real layout and input, no window or sound card needed.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, Once};

use domain::entities::track::Track;
use rune::{Env, Runtime};

use crate::state::{App, View, fmt_time, normalize};

static INIT: Once = Once::new();

/// Every test shares one process-wide library (`services().library`); scans
/// clear it, so tests that index into it or read it must not overlap.
static LIBRARY: Mutex<()> = Mutex::new(());

thread_local! {
    /// Held from the test's first app until its thread ends.
    static HELD: std::cell::RefCell<Option<MutexGuard<'static, ()>>> = const { std::cell::RefCell::new(None) };
}

fn library_lock() -> MutexGuard<'static, ()> {
    LIBRARY.lock().unwrap_or_else(|e| e.into_inner())
}

/// Installs the services and takes the library for the rest of this test
/// (re-entrant on the test's own thread).
fn init_services() {
    HELD.with(|h| {
        let mut h = h.borrow_mut();
        if h.is_none() {
            *h = Some(library_lock());
        }
    });
    INIT.call_once(crate::install_services);
}

/// A fresh configuration folder per app, so tests never touch the real one.
fn config_dir() -> PathBuf {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("lu-cfg-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn app() -> App {
    app_in(config_dir())
}

/// A test app on this configuration folder; its offline folder is next to
/// it, so scans never touch the real one.
fn app_in(config: PathBuf) -> App {
    init_services();
    let mut s = App::new_with_config_dir(config.clone());
    s.set_offline_dir(config.join("offline"));
    s.demo = true;
    s.remote.folded.clear(); // the real setting is read at launch
    let mut tracks = Vec::new();
    for (artist, album, titles) in [
        ("Nova Lune", "Marées", ["Sel", "Phare", "Écume"]),
        ("Kaïo", "Soleil", ["Chaleur", "Sable", "Oasis"]),
    ] {
        for (i, t) in titles.iter().enumerate() {
            let mut tr = Track::new(
                *t,
                artist,
                album,
                PathBuf::from(format!("/m/{album}/{t}.mp3")),
            );
            tr.track_number = Some(i as u32 + 1);
            tracks.push(tr);
        }
    }
    s.lib_root = PathBuf::from("/m");
    s.set_library(tracks);
    s.loaded = true;
    s
}

fn runtime(size: (f32, f32)) -> Runtime<App> {
    let mut rt = Runtime::new(app(), crate::ui::view, size, Env::new(true, 1.0));
    rt.frame(0.0);
    rt
}

fn tap(rt: &mut Runtime<App>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is on screen"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
}

#[test]
fn library_is_grouped_into_albums_and_artists() {
    let s = app();
    assert_eq!(s.tracks.len(), 6);
    assert_eq!(s.albums.len(), 2);
    assert_eq!(s.artists.len(), 2);
    // Albums keep disc order.
    let marees = s.albums.iter().find(|a| a.title == "Marées").unwrap();
    let titles: Vec<_> = marees
        .tracks
        .iter()
        .map(|&i| s.tracks[i].title.as_str())
        .collect();
    assert_eq!(titles, ["Sel", "Phare", "Écume"]);
}

#[test]
fn search_ignores_case_and_accents() {
    let mut s = app();
    s.search = rune::TextEdit::new("ECUME");
    let hits = s.filtered();
    assert_eq!(hits.len(), 1);
    assert_eq!(s.tracks[hits[0]].title, "Écume");
    s.search = rune::TextEdit::new("kaio");
    assert_eq!(s.filtered().len(), 3);
}

#[test]
fn phone_tabs_navigate_and_album_opens() {
    let mut rt = runtime((390.0, 844.0));
    assert!(rt.find("tabs").is_some(), "phone layout shows the tab bar");
    assert!(rt.find("sidebar").is_none());
    tap(&mut rt, "tab/1");
    assert_eq!(rt.state.view, View::Albums);
    tap(&mut rt, "sort-Album"); // tag albums (folders have their own test)
    let key = format!("album-{}", rt.state.albums[0].key);
    tap(&mut rt, &key);
    assert_eq!(rt.state.view, View::Album(0));
    tap(&mut rt, "back");
    assert_eq!(rt.state.view, View::Albums);
}

#[test]
fn desktop_uses_sidebar_and_player_bar() {
    let mut rt = runtime((1200.0, 800.0));
    assert!(rt.find("sidebar").is_some());
    assert!(rt.find("bar").is_some());
    assert!(rt.find("tabs").is_none());
    tap(&mut rt, "side/2");
    assert_eq!(rt.state.view, View::Artists);
}

#[test]
fn helpers() {
    assert_eq!(fmt_time(0.0), "0:00");
    assert_eq!(fmt_time(83.9), "1:23");
    assert_eq!(fmt_time(3725.0), "1:02:05");
    assert_eq!(normalize("Maëlle À"), "maelle a");
}

#[test]
fn folder_browser_picks_a_folder() {
    let root = std::env::temp_dir().join(format!("mp-browse-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("Musique/Album")).unwrap();
    std::fs::write(root.join("Musique/Album/a.mp3"), b"").unwrap();

    let mut rt = runtime((390.0, 844.0));
    rt.state.music_dir = rune::TextEdit::new(root.to_string_lossy().into_owned());
    // On a phone "Parcourir…" opens it; on desktop it is the system dialog.
    rt.state.open_browser();
    rt.invalidate();
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    let b = rt.state.browser.as_ref().expect("the browser opens");
    assert_eq!(b.path, root);
    assert_eq!(b.dirs[0].songs, 1);

    tap(&mut rt, "fb/d-Musique");
    assert_eq!(
        rt.state.browser.as_ref().unwrap().path,
        root.join("Musique")
    );
    tap(&mut rt, "fb/pick");
    assert!(rt.state.browser.is_none());
    assert_eq!(
        rt.state.music_dir.text,
        root.join("Musique").to_string_lossy()
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn sorting_follows_the_folder_tree_and_can_be_changed() {
    use crate::state::{Sort, natural};
    assert!(natural("2 Intro") < natural("10 Outro"));
    assert!(natural("Écume") < natural("phare"));

    let mut s = app();
    s.lib_root = PathBuf::from("/m");
    s.set_sort(Sort::Title);
    s.set_sort(Sort::Folders);
    let titles = |s: &App| {
        s.filtered()
            .iter()
            .map(|&i| s.tracks[i].title.clone())
            .collect::<Vec<_>>()
    };
    // /m/Marées/{Écume,Phare,Sel}.mp3 then /m/Soleil/…, file names in natural order.
    assert_eq!(
        titles(&s),
        ["Écume", "Phare", "Sel", "Chaleur", "Oasis", "Sable"]
    );
    assert_eq!(s.folder_of(s.filtered()[0]), "Marées");

    s.set_sort(Sort::Title);
    assert_eq!(
        titles(&s),
        ["Chaleur", "Écume", "Oasis", "Phare", "Sable", "Sel"]
    );
    s.set_sort(Sort::Artist);
    assert_eq!(titles(&s)[0], "Chaleur"); // Kaïo before Nova Lune, disc order inside
    let albums: Vec<_> = s
        .filtered_albums()
        .iter()
        .map(|&a| s.albums[a].title.clone())
        .collect();
    assert_eq!(albums, ["Soleil", "Marées"]);
    s.set_sort(Sort::Folders);
}

#[test]
fn sort_bar_changes_the_order() {
    let mut rt = runtime((390.0, 844.0));
    tap(&mut rt, "sort-Titre");
    assert_eq!(rt.state.sort, crate::state::Sort::Title);
    tap(&mut rt, "sort-Dossiers");
    assert_eq!(rt.state.sort, crate::state::Sort::Folders);
}

#[test]
fn albums_tab_lists_folders_and_opens_sub_albums() {
    let mut s = app();
    // A sub-folder inside "Marées": a sub-album.
    let mut tracks: Vec<Track> = s.tracks.clone();
    tracks.push(Track::new(
        "Bonus",
        "Nova Lune",
        "Marées",
        PathBuf::from("/m/Marées/Live/Bonus.mp3"),
    ));
    s.set_library(tracks);
    s.set_sort(crate::state::Sort::Folders);
    let names = |s: &App, ids: Vec<usize>| {
        ids.iter()
            .map(|&f| s.folders[f].name.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&s, s.filtered_folders(0)), ["Marées", "Soleil"]);
    let marees = s.filtered_folders(0)[0];
    assert_eq!(names(&s, s.filtered_folders(marees)), ["Live"]);
    assert_eq!(s.folders[marees].all.len(), 4);
    s.search = rune::TextEdit::new("bonus");
    assert_eq!(names(&s, s.filtered_folders(0)), ["Marées"]);

    let mut rt = Runtime::new(app(), crate::ui::view, (390.0, 844.0), Env::new(true, 1.0));
    rt.state.set_sort(crate::state::Sort::Folders);
    rt.state.go(View::Albums);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    let soleil = rt.state.filtered_folders(0)[1];
    tap(&mut rt, &format!("folder-{soleil}"));
    assert_eq!(rt.state.view, View::Folder(soleil));
    assert!(rt.find("folder-play").is_some());
    let order: Vec<_> = rt.state.folders[soleil]
        .all
        .iter()
        .map(|&t| rt.state.tracks[t].title.as_str())
        .collect();
    assert_eq!(order, ["Chaleur", "Oasis", "Sable"]);
    tap(&mut rt, "back");
    assert_eq!(rt.state.view, View::Albums);
}

#[cfg(not(target_os = "android"))]
#[test]
fn offline_root_is_under_data_dir() {
    assert!(
        crate::platform::offline_root().ends_with("listening-unicorns/Hors ligne"),
        "{:?}",
        crate::platform::offline_root()
    );
}

#[test]
fn offline_root_if_resolved_follows_offline_root() {
    let root = crate::platform::offline_root();
    #[cfg(not(target_os = "android"))]
    assert_eq!(
        crate::platform::offline_root_if_resolved(),
        Some(root.as_path())
    );
    #[cfg(target_os = "android")]
    let _ = root;
}

// ── Downloads ────────────────────────────────────────────────────────────────

mod downloads {
    use super::*;
    use application::usecases::download_usecase::DownloadEvent;
    use domain::entities::source::{RemoteRef, SourceId};
    use std::path::Path;
    use std::time::{Duration, Instant};

    /// Reports an event as the queue's worker does, then lets the UI see it.
    fn event(s: &mut App, e: DownloadEvent) {
        s.worker_event(e);
        s.drain();
    }

    fn queued(s: &mut App, id: u64, title: &str) {
        event(
            s,
            DownloadEvent::Queued {
                id,
                title: title.into(),
            },
        );
    }

    fn remote(item: &str) -> RemoteRef {
        RemoteRef {
            source: SourceId::new(),
            item: item.into(),
        }
    }

    /// One second of 8 kHz mono 16-bit silence, without any tag.
    fn wav(path: &Path) {
        let rate: u32 = 8000;
        let data_len: u32 = rate * 2;
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data_len).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&(rate * 2).to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&data_len.to_le_bytes());
        b.resize(b.len() + data_len as usize, 0);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b).unwrap();
    }

    fn wait_for(s: &mut App, done: impl Fn(&App) -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !done(s) {
            assert!(Instant::now() < end, "timed out");
            s.drain();
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lu-dl-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn download_badge_shows_pending_count() {
        let mut rt = runtime((390.0, 844.0));
        assert!(rt.find("downloads/badge").is_none());
        queued(&mut rt.state, 1, "Sel");
        queued(&mut rt.state, 2, "Phare");
        rt.invalidate();
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.find("downloads/badge").is_some());
        assert_eq!(rt.state.downloads.len(), 2);

        // The panel lists them and cancels.
        tap(&mut rt, "downloads/badge");
        assert!(rt.state.show_downloads);
        assert!(rt.find("downloads/panel").is_some());
        assert!(rt.find("downloads/cancel/1").is_some());
        assert!(rt.find("downloads/cancel-all").is_some());
        tap(&mut rt, "downloads/close");
        assert!(!rt.state.show_downloads);
    }

    #[test]
    fn badge_is_in_the_sidebar_on_desktop() {
        let mut rt = runtime((1200.0, 800.0));
        queued(&mut rt.state, 1, "Sel");
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        assert!(rt.find("downloads/badge").is_some());
    }

    #[test]
    fn download_rate_is_measured_over_a_second_and_smoothed() {
        use std::time::Instant;
        let mut r = crate::state::DownloadRow::new(1, "Sel".into());
        let t0 = Instant::now();
        r.note_progress(0, t0);
        r.note_progress(500_000, t0 + Duration::from_millis(500));
        assert_eq!(r.rate, None, "less than a second: not measured yet");
        r.note_progress(2_000_000, t0 + Duration::from_secs(1));
        assert_eq!(r.rate, Some(2_000_000));
        r.note_progress(6_000_000, t0 + Duration::from_secs(2));
        assert_eq!(r.rate, Some(3_000_000), "averaged with the last one");
        assert_eq!(r.done, 6_000_000);
    }

    #[test]
    fn download_sizes_read_in_megabytes() {
        use crate::ui::downloads::megabytes;
        assert_eq!(megabytes(850_000), "850 ko");
        assert_eq!(megabytes(3_140_000), "3,1 Mo");
        assert_eq!(megabytes(430_600_000), "430 Mo");
    }

    #[test]
    fn progress_only_redraws_when_the_percent_changes() {
        let mut s = app();
        queued(&mut s, 1, "Sel");
        let p = |done| DownloadEvent::Progress {
            id: 1,
            done,
            total: Some(1000),
        };
        assert!(s.on_download(p(10))); // Queued -> running
        assert!(!s.on_download(p(11)));
        assert!(!s.on_download(p(19)));
        assert!(s.on_download(p(20)));
        assert_eq!(s.downloads[0].done, 20);
    }

    #[test]
    fn finished_download_joins_library() {
        let dir = temp("finish");
        let file = dir.join("Serveurs/s/Artiste/Album/01 - Titre.wav");
        wav(&file);
        let mut s = app();
        queued(&mut s, 7, "Titre");
        event(
            &mut s,
            DownloadEvent::Finished {
                id: 7,
                path: file.clone(),
                r#ref: remote("t1"),
            },
        );
        assert!(s.downloads.is_empty());
        assert!(s.tracks.iter().any(|t| t.path == file));
        assert!(s.index_contains(&file));
        event(&mut s, DownloadEvent::Idle);
        assert!(s.toasts.iter().any(|t| t.text == "Téléchargé : Titre"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn batch_gets_a_single_toast() {
        let mut s = app();
        s.toasts.clear();
        for (i, t) in ["A", "B"].into_iter().enumerate() {
            queued(&mut s, i as u64, t);
            event(
                &mut s,
                DownloadEvent::Finished {
                    id: i as u64,
                    path: PathBuf::from("/absent/x.wav"),
                    r#ref: remote(t),
                },
            );
        }
        event(&mut s, DownloadEvent::Idle);
        event(&mut s, DownloadEvent::Idle);
        let n = s
            .toasts
            .iter()
            .filter(|t| t.text == "2 titres téléchargés")
            .count();
        assert_eq!(n, 1);
    }

    #[test]
    fn failed_download_toasts_and_clears_the_row() {
        let mut s = app();
        queued(&mut s, 3, "Sel");
        s.on_download(DownloadEvent::Failed {
            id: 3,
            title: "Sel".into(),
            error: "réseau coupé".into(),
        });
        assert!(s.downloads.is_empty());
        assert!(
            s.toasts
                .iter()
                .any(|t| t.text == "Échec : Sel (réseau coupé)")
        );
    }

    #[test]
    fn rescan_waits_for_running_downloads() {
        let mut s = app();
        s.music_dir = rune::TextEdit::new("/absent/lu-dl-scan");
        queued(&mut s, 1, "Sel");
        s.scan();
        assert!(!s.scanning, "no scan while a .part may be live");
        assert!(s.toasts.iter().any(|t| t.text.contains("téléchargements")));
        s.on_download(DownloadEvent::Cancelled { id: 1 });
        s.on_download(DownloadEvent::Idle);
        assert!(s.scanning, "the deferred scan runs once idle");
        // The scan runs on its own thread: let it end before the library is released.
        wait_for(&mut s, |s| !s.scanning);
    }

    #[test]
    fn automatic_rescan_defers_silently() {
        let mut s = app();
        s.toasts.clear();
        queued(&mut s, 1, "Sel");
        s.scan_quiet();
        assert!(!s.scanning);
        assert!(s.toasts.is_empty());
    }

    #[test]
    fn finished_album_indexes_every_file() {
        let dir = temp("album");
        let files: Vec<_> = ["01 - Un.wav", "02 - Deux.wav"]
            .iter()
            .map(|f| dir.join("Serveurs/s/Artiste/Album").join(f))
            .collect();
        files.iter().for_each(|f| wav(f));
        let mut s = app();
        let (a, b) = (remote("a1#1"), remote("a1#2"));
        queued(&mut s, 7, "Album");
        let msg = s.worker_event_msg(DownloadEvent::FinishedAlbum {
            id: 7,
            files: vec![(files[0].clone(), a.clone()), (files[1].clone(), b.clone())],
        });
        assert!(matches!(
            msg,
            crate::state::Msg::Landed {
                id: 7,
                landed: crate::state::Landed::Indexed
            }
        ));
        assert_eq!(s.book().index.contains_ref(&a), Some(files[0].as_path()));
        assert_eq!(s.book().index.contains_ref(&b), Some(files[1].as_path()));
        assert!(s.book().pending.is_empty());
        let lib = crate::state::services().library.get_all_tracks().unwrap();
        assert!(files.iter().all(|f| lib.iter().any(|t| &t.path == f)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn finished_album_of_removed_source_is_dropped() {
        use domain::entities::source::{Source, SourceKind};
        let dir = temp("album-removed");
        let files: Vec<_> = ["01 - Un.wav", "02 - Deux.wav"]
            .iter()
            .map(|f| dir.join("Serveurs/s/Artiste/Album").join(f))
            .collect();
        files.iter().for_each(|f| wav(f));
        let mut s = app();
        let id = SourceId::new();
        s.sources
            .add(
                Source {
                    id: id.clone(),
                    kind: SourceKind::Bandcamp,
                    name: "Bandcamp".into(),
                    base_url: "https://bandcamp.com".into(),
                    user: String::new(),
                    format: None,
                },
                "abc",
            )
            .unwrap();
        s.ask_delete_source(&id);
        assert!(s.sources.sources().is_empty());
        let r = |item: &str| RemoteRef {
            source: id.clone(),
            item: item.into(),
        };
        queued(&mut s, 8, "Album");
        let msg = s.worker_event_msg(DownloadEvent::FinishedAlbum {
            id: 8,
            files: vec![(files[0].clone(), r("a1#1")), (files[1].clone(), r("a1#2"))],
        });
        assert!(matches!(
            msg,
            crate::state::Msg::Landed {
                id: 8,
                landed: crate::state::Landed::Dropped
            }
        ));
        assert!(files.iter().all(|f| !f.exists()), "every file is deleted");
        assert!(s.book().index.paths_of_source(&id).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn failed_album_toast_names_the_album() {
        let mut s = app();
        queued(&mut s, 9, "Mon album");
        s.tx.send(crate::state::Msg::Landed {
            id: 9,
            landed: crate::state::Landed::Failed("illisible".into()),
        })
        .unwrap();
        s.drain();
        assert!(s.downloads.is_empty());
        assert!(
            s.toasts
                .iter()
                .any(|t| t.text == "Échec : Mon album (illisible)"),
            "{:?}",
            s.toasts.iter().map(|t| &t.text).collect::<Vec<_>>()
        );
    }

    #[test]
    fn finished_download_is_booked_without_the_ui() {
        let config = config_dir();
        let dir = temp("booked");
        let file = dir.join("Serveurs/s/Artiste/Album/01 - Titre.wav");
        wav(&file);
        let mut s = app_in(config.clone());
        let r = remote("t1");
        s.worker_event(DownloadEvent::Queued {
            id: 4,
            title: "Titre".into(),
        });
        {
            let book = s.book();
            assert_eq!((book.total, book.pending.len()), (1, 1));
        }
        s.worker_event(DownloadEvent::Finished {
            id: 4,
            path: file.clone(),
            r#ref: r.clone(),
        });
        // The UI has not polled: index, its file and the library are up to date.
        assert!(s.book().index.contains_path(&file));
        assert!(s.book().pending.is_empty());
        assert_eq!(s.book().done, 1);
        let saved = infrastructure::persistence::download_index::DownloadIndex::load(
            config.join("downloads.json"),
        );
        assert_eq!(saved.contains_ref(&r), Some(file.as_path()));
        assert!(
            crate::state::services()
                .library
                .get_all_tracks()
                .unwrap()
                .iter()
                .any(|t| t.path == file)
        );
        s.worker_event(DownloadEvent::Idle);
        {
            let book = s.book();
            assert_eq!((book.total, book.done), (0, 0), "batch over");
        }
        assert!(!s.tracks.iter().any(|t| t.path == file));

        // The UI catches up when it next runs.
        s.drain();
        assert!(s.tracks.iter().any(|t| t.path == file));
        assert!(s.toasts.iter().any(|t| t.text == "Téléchargé : Titre"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn idle_after_a_new_job_does_not_end_the_batch() {
        let mut s = app();
        s.worker_event(DownloadEvent::Queued {
            id: 1,
            title: "A".into(),
        });
        s.worker_event(DownloadEvent::Cancelled { id: 1 });
        // A new job is queued before the worker's Idle arrives.
        s.worker_event(DownloadEvent::Queued {
            id: 2,
            title: "B".into(),
        });
        s.worker_event(DownloadEvent::Idle);
        assert_eq!(s.book().total, 2, "the batch goes on");
        s.drain();
        assert_eq!(s.downloads.len(), 1);
        s.worker_event(DownloadEvent::Cancelled { id: 2 });
        s.worker_event(DownloadEvent::Idle);
        assert_eq!(s.book().total, 0);
        s.drain();
        assert!(s.downloads.is_empty());
    }

    #[test]
    fn scan_without_the_music_folder_keeps_the_downloads() {
        let config = config_dir();
        let mut s = app_in(config.clone());
        let offline = config.join("offline");
        let file = offline.join("Serveurs/s/Artiste/Album/01 - Titre.wav");
        let part = offline.join("Serveurs/s/Artiste/Album/02 - Autre.wav.part");
        wav(&file);
        std::fs::write(&part, b"x").unwrap();
        s.music_dir = rune::TextEdit::new("/absent/lu-no-music");
        s.toasts.clear();
        s.scan();
        assert!(s.scanning);
        wait_for(&mut s, |s| !s.scanning);
        assert_eq!(s.tracks.len(), 1, "only the download is left");
        assert_eq!(s.tracks[0].path, file);
        assert!(!part.exists());
        assert!(
            s.toasts
                .iter()
                .any(|t| t.text.contains("dossier introuvable")),
            "the music folder is reported"
        );
        std::fs::remove_dir_all(&config).unwrap();
    }

    #[test]
    fn scan_saves_the_library_index_next_to_the_configuration() {
        let config = config_dir();
        let music = temp("index-music");
        wav(&music.join("Album").join("01 - Un.wav"));
        let mut s = app_in(config.clone());
        s.music_dir = rune::TextEdit::new(music.to_string_lossy());
        s.scan();
        wait_for(&mut s, |s| !s.scanning);
        assert_eq!(s.tracks.len(), 1);
        let index = std::fs::read_to_string(config.join("library-index.json")).unwrap();
        assert!(index.contains("01 - Un.wav"), "{index}");
        std::fs::remove_dir_all(&config).ok();
        std::fs::remove_dir_all(&music).ok();
    }

    #[test]
    fn cached_library_shows_until_the_first_scan_ends() {
        let mut s = app();
        s.loaded = false;
        let cached = vec![Track::new("Indexé", "A", "B", PathBuf::from("/c/x.mp3"))];
        s.tx.send(crate::state::Msg::Cached {
            dir: PathBuf::from("/c"),
            tracks: cached.clone(),
        })
        .unwrap();
        s.drain();
        assert_eq!(s.tracks.len(), 1);
        assert_eq!(s.tracks[0].title, "Indexé");
        assert_eq!(s.lib_root, PathBuf::from("/c"));

        // Once a scan has ended, a late index is stale.
        s.loaded = true;
        s.tx.send(crate::state::Msg::Cached {
            dir: PathBuf::from("/old"),
            tracks: vec![Track::new("Vieux", "A", "B", PathBuf::from("/old/y.mp3"))],
        })
        .unwrap();
        s.drain();
        assert_eq!(s.tracks[0].title, "Indexé");
    }

    #[test]
    fn delete_download_refuses_files_outside_the_offline_folder() {
        let root = temp("s2-root");
        let outside = temp("s2-out").join("a.wav");
        wav(&outside);
        let mut s = app();
        s.set_offline_dir(root.clone());
        s.book().index.insert(outside.clone(), remote("a"));
        s.delete_download(&outside);
        assert!(outside.exists(), "a file outside is never deleted");
        assert!(!s.index_contains(&outside));
        assert!(s.toasts.iter().any(|t| t.text.contains("refusée")));
        // `..` cannot climb out either.
        let sneaky = root.join("..").join("lu-dl-s2-out-x").join("a.wav");
        s.book().index.insert(sneaky.clone(), remote("b"));
        s.delete_download(&sneaky);
        assert!(!s.index_contains(&sneaky));
        std::fs::remove_dir_all(outside.parent().unwrap()).unwrap();
    }

    #[test]
    fn delete_download_removes_file_track_and_index_entry_even_if_gone() {
        let dir = temp("delete");
        let file = dir.join("a.wav");
        wav(&file);
        let mut s = app();
        s.set_offline_dir(dir.clone());
        queued(&mut s, 1, "A");
        event(
            &mut s,
            DownloadEvent::Finished {
                id: 1,
                path: file.clone(),
                r#ref: remote("a"),
            },
        );
        assert!(s.tracks.iter().any(|t| t.path == file));
        // The file vanishes behind our back.
        std::fs::remove_file(&file).unwrap();
        s.delete_download(&file);
        assert!(!s.tracks.iter().any(|t| t.path == file));
        assert!(!s.index_contains(&file));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[test]
fn without_a_config_folder_settings_stay_in_memory_and_the_user_is_told_once() {
    use domain::entities::source::{Source, SourceId, SourceKind};
    init_services();
    let mut s = App::new_with_config(None);
    let id = SourceId::new();
    s.sources
        .add(
            Source {
                id: id.clone(),
                kind: SourceKind::Subsonic,
                name: "Maison".into(),
                base_url: "https://nas.local".into(),
                user: "alice".into(),
                format: None,
            },
            "pw",
        )
        .unwrap();
    assert_eq!(s.sources.secret(&id).as_deref(), Some("pw"));
    assert!(!s.sources.is_persistent());
    assert!(s.book().index.save().is_ok());
    assert!(!std::path::Path::new("sources.json").exists());
    assert!(!std::path::Path::new("downloads.json").exists());
    s.drain();
    s.drain();
    let warned = s
        .toasts
        .iter()
        .filter(|t| t.text == "Réglages non enregistrés : dossier de l'app introuvable")
        .count();
    assert_eq!(warned, 1);
}

// ── Sources (settings) ───────────────────────────────────────────────────────

mod sources {
    use super::*;
    use domain::entities::source::{Source, SourceId, SourceKind};
    use rune::TextEdit;

    fn fill(s: &mut App, name: &str, url: &str, user: &str, password: &str) {
        let f = s.source_form.as_mut().expect("the form is open");
        f.name = TextEdit::new(name);
        f.url = TextEdit::new(url);
        f.user = TextEdit::new(user);
        f.password = TextEdit::new(password);
    }

    /// The page scrolls, so the tests use a window tall enough for the whole form.
    fn settings(size: (f32, f32)) -> Runtime<App> {
        let mut rt = runtime((size.0, size.1.max(1800.0)));
        rt.state.view = View::Settings;
        rt.invalidate();
        rt.frame(0.0);
        rt
    }

    #[test]
    fn add_source_form_validates_url() {
        let mut s = app();
        s.open_source_form(None);
        for bad in ["", "   ", "serveur.local", "ftp://x"] {
            fill(&mut s, "Maison", bad, "alice", "pw");
            s.save_source();
            let f = s.source_form.as_ref().expect("the form stays open");
            assert_eq!(f.result, Some(Err("Adresse invalide".to_string())), "{bad}");
        }
        assert!(s.sources.sources().is_empty());
    }

    #[test]
    fn url_with_credentials_is_refused() {
        let mut s = app();
        s.open_source_form(None);
        let msg = "Adresse invalide : retire l'identifiant de l'adresse".to_string();
        for bad in [
            "https://alice:pw@nas.local",
            "http://alice@nas.local:4533/x",
        ] {
            fill(&mut s, "Maison", bad, "alice", "pw");
            s.save_source();
            assert_eq!(
                s.source_form.as_ref().unwrap().result,
                Some(Err(msg.clone())),
                "{bad}"
            );
            s.test_source();
            let f = s.source_form.as_ref().unwrap();
            assert_eq!(f.result, Some(Err(msg.clone())), "{bad}");
            assert!(!f.testing);
        }
        assert!(s.sources.sources().is_empty());
        // An @ after the host (path or query) is fine.
        fill(&mut s, "Maison", "https://nas.local/a@b", "alice", "pw");
        s.save_source();
        assert!(s.source_form.is_none());
    }

    #[test]
    fn http_url_shows_cleartext_warning() {
        let mut rt = settings((1120.0, 760.0));
        tap(&mut rt, "sources/add");
        assert!(rt.find("sources/form/cleartext").is_none());
        fill(&mut rt.state, "", "http://nas.local:4533", "", "");
        rt.invalidate();
        rt.frame(0.0);
        rt.frame(0.0);
        assert!(rt.find("sources/form/cleartext").is_some());
        fill(&mut rt.state, "", "https://nas.local", "", "");
        rt.invalidate();
        rt.frame(0.0);
        assert!(rt.find("sources/form/cleartext").is_none());
    }

    #[test]
    fn saved_source_appears_in_settings() {
        let mut rt = settings((1120.0, 760.0));
        tap(&mut rt, "sources/add");
        assert!(rt.find("sources/form/save").is_some());
        fill(&mut rt.state, "Maison", "https://nas.local/", "alice", "pw");
        rt.invalidate();
        rt.frame(0.0);
        tap(&mut rt, "sources/form/save");
        assert!(rt.state.source_form.is_none());
        let src = rt.state.sources.sources()[0].clone();
        assert_eq!(src.base_url, "https://nas.local");
        assert_eq!(rt.state.sources.secret(&src.id).as_deref(), Some("pw"));
        assert!(rt.find(&format!("sources/row/{}", src.id)).is_some());
        assert!(rt.find(&format!("sources/browse/{}", src.id)).is_some());
    }

    #[test]
    fn editing_with_empty_password_keeps_the_old_one() {
        let mut s = app();
        s.open_source_form(None);
        fill(&mut s, "Maison", "https://nas.local", "alice", "secret1");
        s.save_source();
        let id = s.sources.sources()[0].id.clone();

        s.open_source_form(Some(&id));
        let f = s.source_form.as_ref().unwrap();
        assert_eq!(f.name.text, "Maison");
        assert!(f.password.text.is_empty(), "never prefilled");
        fill(&mut s, "Salon", "https://nas.local", "alice", "");
        s.save_source();
        assert_eq!(s.sources.sources()[0].name, "Salon");
        assert_eq!(s.sources.secret(&id).as_deref(), Some("secret1"));

        s.open_source_form(Some(&id));
        fill(&mut s, "Salon", "https://nas.local", "alice", "secret2");
        s.save_source();
        assert_eq!(s.sources.secret(&id).as_deref(), Some("secret2"));
    }

    #[test]
    fn form_debug_hides_the_password() {
        let mut s = app();
        s.open_source_form(None);
        fill(&mut s, "Maison", "https://nas.local", "alice", "hunter2");
        let dbg = format!("{:?}", s.source_form.as_ref().unwrap());
        assert!(!dbg.contains("hunter2"));
    }

    #[test]
    fn test_result_comes_back_and_never_leaks_the_password() {
        let mut s = app();
        s.open_source_form(None);
        // Nothing listens on port 1: the test fails quickly.
        fill(&mut s, "Maison", "http://127.0.0.1:1", "alice", "hunter2");
        s.test_source();
        assert!(s.source_form.as_ref().unwrap().testing);
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while s.source_form.as_ref().unwrap().testing {
            assert!(std::time::Instant::now() < end, "timed out");
            s.drain();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let f = s.source_form.as_ref().unwrap();
        let Some(Err(msg)) = &f.result else {
            panic!("expected a failure, got {:?}", f.result)
        };
        assert!(!msg.contains("hunter2"));
        assert!(!msg.is_empty());
    }

    fn add(s: &mut App, name: &str) -> SourceId {
        let id = SourceId::new();
        s.sources
            .add(
                Source {
                    id: id.clone(),
                    kind: SourceKind::Subsonic,
                    name: name.into(),
                    base_url: "https://nas.local".into(),
                    user: "alice".into(),
                    format: None,
                },
                "pw",
            )
            .unwrap();
        id
    }

    fn indexed(s: &mut App, id: &SourceId, file: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("lu-src-{}-{file}", std::process::id()));
        std::fs::write(&path, b"x").unwrap();
        // The test files live directly in the temporary folder.
        s.set_offline_dir(std::env::temp_dir());
        s.book().index.insert(
            path.clone(),
            domain::entities::source::RemoteRef {
                source: id.clone(),
                item: file.into(),
            },
        );
        path
    }

    #[test]
    fn deleting_a_source_without_downloads_skips_the_question() {
        let mut s = app();
        let id = add(&mut s, "Maison");
        s.ask_delete_source(&id);
        assert!(s.pending_source_delete.is_none());
        assert!(s.sources.sources().is_empty());
        assert!(s.sources.secret(&id).is_none());
    }

    #[test]
    fn deleting_a_source_asks_then_keeps_or_deletes_files() {
        let mut s = app();
        let id = add(&mut s, "Maison");
        let kept = indexed(&mut s, &id, "kept.mp3");
        s.ask_delete_source(&id);
        assert_eq!(s.pending_source_delete.as_ref().map(|d| d.1), Some(1));
        assert_eq!(
            s.sources.sources().len(),
            1,
            "nothing happens before the answer"
        );

        s.cancel_delete_source();
        assert!(s.pending_source_delete.is_none());
        assert_eq!(s.sources.sources().len(), 1);

        s.ask_delete_source(&id);
        s.confirm_delete_source(false);
        assert!(s.sources.sources().is_empty());
        assert!(kept.exists(), "kept files stay");
        assert!(!s.index_contains(&kept), "but leave the index");
        let _ = std::fs::remove_file(&kept);

        let id = add(&mut s, "Bureau");
        let gone = indexed(&mut s, &id, "gone.mp3");
        s.ask_delete_source(&id);
        s.confirm_delete_source(true);
        assert!(s.sources.sources().is_empty());
        assert!(!gone.exists());
        assert!(!s.index_contains(&gone));
    }

    #[test]
    fn client_is_built_from_the_stored_source() {
        let mut s = app();
        let id = add(&mut s, "Maison");
        assert!(s.client(&id).is_some());
        assert!(s.client(&SourceId::new()).is_none());
    }

    #[test]
    fn delete_dialog_buttons_work() {
        let mut rt = settings((1120.0, 760.0));
        let id = add(&mut rt.state, "Maison");
        let kept = indexed(&mut rt.state, &id, "dialog.mp3");
        rt.invalidate();
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        tap(&mut rt, &format!("sources/delete/{id}"));
        assert!(rt.find("sources/delete/files").is_some());
        tap(&mut rt, "sources/delete/cancel");
        assert!(rt.find("sources/delete/files").is_none());
        assert_eq!(rt.state.sources.sources().len(), 1);
        tap(&mut rt, &format!("sources/delete/{id}"));
        tap(&mut rt, "sources/delete/keep");
        assert!(rt.state.sources.sources().is_empty());
        assert!(kept.exists());
        let _ = std::fs::remove_file(&kept);
    }

    fn wait_test(s: &mut App) {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while s.source_form.as_ref().unwrap().testing {
            assert!(std::time::Instant::now() < end, "timed out");
            s.drain();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[test]
    fn late_test_result_is_ignored_by_another_form() {
        let mut s = app();
        s.open_source_form(None);
        fill(&mut s, "A", "http://127.0.0.1:1", "alice", "pw");
        s.test_source();
        s.close_source_form();
        s.open_source_form(None);
        // Let form A's thread report back.
        std::thread::sleep(std::time::Duration::from_millis(1500));
        s.drain();
        let f = s.source_form.as_ref().unwrap();
        assert!(f.result.is_none());
        assert!(!f.testing);
    }

    #[test]
    fn late_test_result_does_not_stop_the_new_forms_own_test() {
        let mut s = app();
        s.open_source_form(None);
        fill(&mut s, "A", "http://127.0.0.1:1", "alice", "pw");
        s.test_source();
        s.close_source_form();
        s.open_source_form(None);
        fill(&mut s, "B", "http://127.0.0.1:1", "alice", "pw");
        s.test_source();
        wait_test(&mut s);
        assert!(matches!(
            s.source_form.as_ref().unwrap().result,
            Some(Err(_))
        ));
    }

    #[test]
    fn changing_host_requires_the_password_again() {
        let mut s = app();
        s.open_source_form(None);
        fill(
            &mut s,
            "Maison",
            "https://nas.local/music",
            "alice",
            "secret1",
        );
        s.save_source();
        let id = s.sources.sources()[0].id.clone();

        // Another host: save and test both refuse an empty password.
        s.open_source_form(Some(&id));
        fill(&mut s, "Maison", "https://autre.example", "alice", "");
        s.save_source();
        assert_eq!(
            s.source_form.as_ref().unwrap().result,
            Some(Err("Mot de passe requis".to_string()))
        );
        s.test_source();
        let f = s.source_form.as_ref().unwrap();
        assert_eq!(f.result, Some(Err("Mot de passe requis".to_string())));
        assert!(!f.testing);
        assert_eq!(s.sources.sources()[0].base_url, "https://nas.local/music");

        // A different port or scheme counts as another server too.
        for url in ["https://nas.local:8443", "http://nas.local"] {
            fill(&mut s, "Maison", url, "alice", "");
            s.save_source();
            assert_eq!(
                s.source_form.as_ref().unwrap().result,
                Some(Err("Mot de passe requis".to_string())),
                "{url}"
            );
        }

        // With a password typed, the move is allowed.
        fill(&mut s, "Maison", "https://autre.example", "alice", "neuf");
        s.save_source();
        assert!(s.source_form.is_none());
        assert_eq!(s.sources.secret(&id).as_deref(), Some("neuf"));
    }

    #[test]
    fn same_host_keeps_the_stored_password() {
        let mut s = app();
        s.open_source_form(None);
        fill(
            &mut s,
            "Maison",
            "https://NAS.local/music",
            "alice",
            "secret1",
        );
        s.save_source();
        let id = s.sources.sources()[0].id.clone();
        s.open_source_form(Some(&id));
        fill(&mut s, "Maison", "https://nas.local/autre", "alice", "");
        s.save_source();
        assert!(s.source_form.is_none());
        assert_eq!(s.sources.sources()[0].base_url, "https://nas.local/autre");
        assert_eq!(s.sources.secret(&id).as_deref(), Some("secret1"));
    }

    #[test]
    fn bandcamp_form_saves_kind_format_and_parsed_cookie() {
        let mut s = app();
        s.open_source_form_kind(SourceKind::Bandcamp);
        let f = s.source_form.as_ref().unwrap();
        assert_eq!(f.kind, SourceKind::Bandcamp);
        assert_eq!(f.name.text, "Bandcamp");
        assert_eq!(f.format, "flac");
        s.set_bandcamp_cookie(" identity=abc ".into());
        s.set_form_format("mp3-320");
        s.save_source();
        assert!(s.source_form.is_none(), "{:?}", s.source_form);
        let src = s.sources.sources()[0].clone();
        assert_eq!(src.kind, SourceKind::Bandcamp);
        assert_eq!(src.format.as_deref(), Some("mp3-320"));
        assert_eq!(src.base_url, "https://bandcamp.com");
        assert_eq!(src.user, "");
        assert_eq!(s.sources.secret(&src.id).as_deref(), Some("abc"));
        assert!(s.client(&src.id).is_some_and(|c| c.whole_albums()));

        // Editing with an empty cookie keeps the stored one.
        s.open_source_form(Some(&src.id));
        let f = s.source_form.as_ref().unwrap();
        assert_eq!(f.kind, SourceKind::Bandcamp);
        assert_eq!(f.format, "mp3-320");
        s.set_form_format("aac-hi");
        s.save_source();
        assert!(s.source_form.is_none());
        assert_eq!(s.sources.sources()[0].format.as_deref(), Some("aac-hi"));
        assert_eq!(s.sources.secret(&src.id).as_deref(), Some("abc"));
    }

    #[test]
    fn bandcamp_form_requires_cookie() {
        let mut s = app();
        s.open_source_form_kind(SourceKind::Bandcamp);
        for bad in ["", "  ", "session=1; other=2"] {
            s.set_bandcamp_cookie(bad.into());
            s.save_source();
            let f = s.source_form.as_ref().expect("the form stays open");
            assert_eq!(
                f.result,
                Some(Err("Cookie identity requis".to_string())),
                "{bad}"
            );
            s.test_source();
            let f = s.source_form.as_ref().unwrap();
            assert_eq!(
                f.result,
                Some(Err("Cookie identity requis".to_string())),
                "{bad}"
            );
            assert!(!f.testing);
        }
        assert!(s.sources.sources().is_empty());
    }

    #[test]
    fn set_bandcamp_cookie_fills_open_form() {
        let mut s = app();
        s.set_bandcamp_cookie("abc".into());
        assert!(s.source_form.is_none());
        s.open_source_form_kind(SourceKind::Bandcamp);
        s.set_bandcamp_cookie("abc".into());
        assert_eq!(s.source_form.as_ref().unwrap().password.text, "abc");
        s.open_source_form(None);
        s.set_bandcamp_cookie("abc".into());
        assert!(s.source_form.as_ref().unwrap().password.text.is_empty());
    }

    #[test]
    fn bandcamp_form_debug_hides_the_cookie() {
        let mut s = app();
        s.open_source_form_kind(SourceKind::Bandcamp);
        s.set_bandcamp_cookie("identity=hunter2".into());
        let dbg = format!("{:?}", s.source_form.as_ref().unwrap());
        assert!(!dbg.contains("hunter2"));
    }

    #[test]
    fn old_subsonic_form_unchanged() {
        let mut s = app();
        s.open_source_form(None);
        assert_eq!(s.source_form.as_ref().unwrap().kind, SourceKind::Subsonic);
        fill(&mut s, "Maison", "https://nas.local", "alice", "pw");
        s.save_source();
        let src = s.sources.sources()[0].clone();
        assert_eq!(src.kind, SourceKind::Subsonic);
        assert_eq!(src.format, None);
        assert_eq!(s.sources.secret(&src.id).as_deref(), Some("pw"));
        assert!(s.client(&src.id).is_some_and(|c| !c.whole_albums()));
    }

    #[test]
    fn bandcamp_row_shows_format_label() {
        let mut rt = settings((1120.0, 760.0));
        tap(&mut rt, "sources/add-bandcamp");
        assert!(rt.find("sources/form/format/mp3-v0").is_some());
        assert!(
            rt.find("sources/form/url").is_none(),
            "no address for Bandcamp"
        );
        tap(&mut rt, "sources/form/format/mp3-v0");
        rt.state.set_bandcamp_cookie("abc".into());
        rt.invalidate();
        rt.frame(0.0);
        tap(&mut rt, "sources/form/save");
        assert!(rt.state.source_form.is_none());
        rt.invalidate();
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        let texts: Vec<String> = rt
            .elements()
            .into_iter()
            .filter(|e| !e.exiting)
            .filter_map(|e| e.text)
            .collect();
        assert!(texts.iter().any(|t| t == "Bandcamp · MP3 V0"), "{texts:?}");
    }

    #[test]
    fn bandcamp_form_shows_stream_quality_line() {
        let mut rt = settings((1120.0, 760.0));
        tap(&mut rt, "sources/add-bandcamp");
        let shown = rt
            .elements()
            .into_iter()
            .filter(|e| !e.exiting)
            .any(|e| e.text.as_deref() == Some("Streaming : MP3 128 (Bandcamp)"));
        assert!(shown);
    }
}

// ── Browsing a server and downloading ────────────────────────────────────────

mod remote {
    use super::*;
    use application::ports::music_source_port::MusicSourcePort;
    use domain::entities::source::{
        RemoteAlbum, RemoteArtist, RemoteRef, RemoteTrack, SearchResults, Source, SourceId,
        SourceKind,
    };
    use domain::errors::SourceError;
    use std::io::Write;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
    use std::time::{Duration, Instant};

    /// A scripted server: a few artists, albums and titles, with switches to
    /// fail or to hold a call so the tests control the timing.
    struct FakeSource {
        id: SourceId,
        fail: AtomicBool,
        hold_browse: AtomicBool,
        browse_done: AtomicBool,
        hold_download: AtomicBool,
        downloads: AtomicUsize,
        pings: AtomicUsize,
        /// Sells whole albums only (like Bandcamp).
        whole: AtomicBool,
        /// The `skip` set of each `download_album` call.
        skips: std::sync::Mutex<Vec<std::collections::HashSet<RemoteRef>>>,
        /// Streams send nothing while set.
        hold_stream: Arc<AtomicBool>,
        /// Covers are served (`cover:<id>`) while set.
        covers: AtomicBool,
    }

    impl FakeSource {
        fn new(id: SourceId) -> Arc<Self> {
            Arc::new(Self {
                id,
                fail: AtomicBool::new(false),
                hold_browse: AtomicBool::new(false),
                browse_done: AtomicBool::new(false),
                hold_download: AtomicBool::new(false),
                downloads: AtomicUsize::new(0),
                pings: AtomicUsize::new(0),
                whole: AtomicBool::new(false),
                skips: std::sync::Mutex::new(Vec::new()),
                hold_stream: Arc::new(AtomicBool::new(false)),
                covers: AtomicBool::new(false),
            })
        }

        fn rref(&self, item: &str) -> RemoteRef {
            RemoteRef {
                source: self.id.clone(),
                item: item.into(),
            }
        }

        fn album(&self, item: &str, title: &str, artist: &str, n: u32) -> RemoteAlbum {
            RemoteAlbum {
                r#ref: self.rref(item),
                title: title.into(),
                artist: artist.into(),
                year: Some(2020),
                cover: None,
                track_count: n,
            }
        }

        fn track(&self, item: &str, title: &str, album: &str, n: u32) -> RemoteTrack {
            RemoteTrack {
                r#ref: self.rref(item),
                title: title.into(),
                artist: "Nova Lune".into(),
                album: album.into(),
                album_id: None,
                track_number: Some(n),
                duration: Some(Duration::from_secs(180)),
                size: Some(5),
                suffix: "mp3".into(),
                cover: None,
            }
        }

        fn tracks_of(&self, album: &str) -> Vec<RemoteTrack> {
            match album {
                "al1" => vec![
                    self.track("t1", "Sel", "Marées", 1),
                    self.track("t2", "Phare", "Marées", 2),
                    self.track("t3", "Écume", "Marées", 3),
                ],
                "al2" => vec![
                    self.track("u1", "Ressac", "Reflux", 1),
                    self.track("u2", "Jusant", "Reflux", 2),
                ],
                _ => Vec::new(),
            }
        }

        fn gate(&self) -> Result<(), SourceError> {
            while self.hold_browse.load(SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            if self.fail.load(SeqCst) {
                return Err(SourceError::Unreachable("hors ligne".into()));
            }
            Ok(())
        }

        fn finish<T>(&self, v: T) -> Result<T, SourceError> {
            self.browse_done.store(true, SeqCst);
            Ok(v)
        }
    }

    impl MusicSourcePort for FakeSource {
        fn ping(&self) -> Result<(), SourceError> {
            self.pings.fetch_add(1, SeqCst);
            Ok(())
        }

        fn artists(&self) -> Result<Vec<RemoteArtist>, SourceError> {
            self.gate()?;
            self.finish(vec![
                RemoteArtist {
                    r#ref: self.rref("ar1"),
                    name: "Nova Lune".into(),
                    album_count: 2,
                },
                RemoteArtist {
                    r#ref: self.rref("ar2"),
                    name: "Kaïo".into(),
                    album_count: 1,
                },
            ])
        }

        fn artist_albums(&self, artist: &RemoteRef) -> Result<Vec<RemoteAlbum>, SourceError> {
            self.gate()?;
            self.finish(match artist.item.as_str() {
                "ar1" => vec![
                    self.album("al1", "Marées", "Nova Lune", 3),
                    self.album("al2", "Reflux", "Nova Lune", 2),
                ],
                _ => vec![self.album("al3", "Soleil", "Kaïo", 0)],
            })
        }

        fn album_tracks(&self, album: &RemoteRef) -> Result<Vec<RemoteTrack>, SourceError> {
            self.gate()?;
            self.finish(self.tracks_of(&album.item))
        }

        fn search(&self, q: &str) -> Result<SearchResults, SourceError> {
            self.gate()?;
            let hit = q.to_lowercase().contains("sel");
            self.finish(SearchResults {
                artists: Vec::new(),
                albums: Vec::new(),
                tracks: if hit {
                    vec![self.track("t1", "Sel", "Marées", 1)]
                } else {
                    Vec::new()
                },
            })
        }

        fn cover(&self, cover: &str, _size: u32) -> Result<Vec<u8>, SourceError> {
            if self.covers.load(SeqCst) {
                return Ok(format!("cover:{cover}").into_bytes());
            }
            Err(SourceError::NotFound)
        }

        fn download(
            &self,
            _track: &RemoteRef,
            out: &mut dyn Write,
            progress: &mut dyn FnMut(u64, Option<u64>) -> bool,
        ) -> Result<(), SourceError> {
            while self.hold_download.load(SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            self.downloads.fetch_add(1, SeqCst);
            out.write_all(b"audio")
                .map_err(|e| SourceError::Io(e.to_string()))?;
            progress(5, Some(5));
            Ok(())
        }

        /// Marées (all three titles, which the test library has too, plus
        /// a fourth) and Reflux, which only the server has.
        fn catalog(
            &self,
            _progress: &mut dyn FnMut(usize),
        ) -> Result<Vec<RemoteTrack>, SourceError> {
            self.gate()?;
            let mut all = self.tracks_of("al1");
            let mut houle = self.track("t4", "Houle", "Marées", 4);
            houle.album_id = Some("al1".into());
            houle.cover = Some("cv-t4".into());
            all.push(houle);
            all.extend(self.tracks_of("al2"));
            Ok(all)
        }

        fn open_stream(
            &self,
            _track: &RemoteRef,
            _from: u64,
        ) -> Result<application::ports::music_source_port::StreamBody, SourceError> {
            struct Held(Arc<AtomicBool>);
            impl std::io::Read for Held {
                fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                    while self.0.load(SeqCst) {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(std::io::Error::other("coupé"))
                }
            }
            Ok(application::ports::music_source_port::StreamBody {
                reader: Box::new(Held(self.hold_stream.clone())),
                total: None,
                ext: "mp3".into(),
            })
        }

        fn whole_albums(&self) -> bool {
            self.whole.load(SeqCst)
        }

        fn album_of(&self, track: &RemoteRef) -> Option<RemoteAlbum> {
            if !self.whole_albums() {
                return None;
            }
            match track.item.as_str() {
                "al1" | "t1" | "t2" | "t3" => Some(self.album("al1", "Marées", "Nova Lune", 3)),
                "al2" | "u1" | "u2" => Some(self.album("al2", "Reflux", "Nova Lune", 2)),
                _ => None,
            }
        }

        fn download_album(
            &self,
            album: &RemoteRef,
            dir: &std::path::Path,
            skip: &std::collections::HashSet<RemoteRef>,
            progress: &mut dyn FnMut(u64, Option<u64>) -> bool,
        ) -> Result<Vec<(RemoteRef, PathBuf)>, SourceError> {
            while self.hold_download.load(SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            self.skips.lock().unwrap().push(skip.clone());
            std::fs::create_dir_all(dir).map_err(|e| SourceError::Io(e.to_string()))?;
            let mut files = Vec::new();
            for t in self.tracks_of(&album.item) {
                if skip.contains(&t.r#ref) {
                    continue;
                }
                self.downloads.fetch_add(1, SeqCst);
                let path = dir.join(format!("{} - {}.mp3", t.track_number.unwrap_or(0), t.title));
                std::fs::write(&path, b"audio").map_err(|e| SourceError::Io(e.to_string()))?;
                files.push((t.r#ref, path));
            }
            progress(5, Some(5));
            Ok(files)
        }
    }

    fn temp(name: &str) -> PathBuf {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, SeqCst);
        let d = std::env::temp_dir().join(format!("lu-rm-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// An app with one stored source served by a fake, its own download queue
    /// and an offline folder in a temporary directory.
    fn setup() -> (App, Arc<FakeSource>, SourceId, PathBuf) {
        let mut s = app();
        let id = SourceId::new();
        s.sources
            .add(
                Source {
                    id: id.clone(),
                    kind: SourceKind::Subsonic,
                    name: "Maison".into(),
                    base_url: "https://nas.local".into(),
                    user: "alice".into(),
                    format: None,
                },
                "pw",
            )
            .unwrap();
        let fake = FakeSource::new(id.clone());
        s.set_client_override(fake.clone());
        s.use_private_queue();
        let root = temp("offline");
        s.set_offline_dir(root.clone());
        (s, fake, id, root)
    }

    #[test]
    fn received_cookie_fills_form_and_pings_the_fake() {
        let (mut s, fake, _id, _root) = setup();
        s.open_source_form_kind(SourceKind::Bandcamp);
        s.receive_bandcamp_cookie("abc".into());
        let f = s.source_form.as_ref().unwrap();
        assert_eq!(f.password.text, "abc");
        assert!(f.testing);
        let end = Instant::now() + Duration::from_secs(2);
        while s.source_form.as_ref().unwrap().result.is_none() {
            assert!(Instant::now() < end, "no result");
            s.drain();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(fake.pings.load(SeqCst), 1);
    }

    fn browser(s: App, size: (f32, f32)) -> Runtime<App> {
        let mut rt = Runtime::new(s, crate::ui::view, size, Env::new(true, 1.0));
        rt.frame(0.0);
        rt
    }

    fn settle(rt: &mut Runtime<App>) {
        rt.invalidate();
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
    }

    fn pump(rt: &mut Runtime<App>, done: impl Fn(&App) -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !done(&rt.state) {
            assert!(Instant::now() < end, "timed out");
            rt.state.drain();
            std::thread::sleep(Duration::from_millis(10));
        }
        settle(rt);
    }

    fn wait_for(s: &mut App, done: impl Fn(&App) -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !done(s) {
            assert!(Instant::now() < end, "timed out");
            s.drain();
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn wav_file(path: &std::path::Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"audio").unwrap();
    }

    #[test]
    fn browse_lists_artists_then_albums_then_tracks() {
        let (s, _fake, id, _root) = setup();
        let mut rt = browser(s, (390.0, 844.0));
        rt.state.open_remote(id.clone());
        pump(&mut rt, |s| !s.remote.artists.is_empty());
        assert_eq!(rt.state.view, View::Remote(id.clone()));
        assert!(rt.find("remote/artist/ar2").is_some());

        tap(&mut rt, "remote/artist/ar1");
        assert!(matches!(&rt.state.view, View::RemoteArtist(_, r) if r.item == "ar1"));
        pump(&mut rt, |s| !s.remote.albums.is_empty());
        assert!(rt.find("remote/album/al2").is_some());

        tap(&mut rt, "remote/album/al1");
        assert!(matches!(&rt.state.view, View::RemoteAlbum(_, r) if r.item == "al1"));
        pump(&mut rt, |s| !s.remote.tracks.is_empty());
        for item in ["t1", "t2", "t3"] {
            assert!(rt.find(&format!("remote/track/{item}")).is_some(), "{item}");
        }

        tap(&mut rt, "back");
        assert!(matches!(&rt.state.view, View::RemoteArtist(..)));
        tap(&mut rt, "back");
        assert_eq!(rt.state.view, View::Remote(id));
    }

    #[test]
    fn download_album_enqueues_only_missing_tracks() {
        let (mut s, fake, id, _root) = setup();
        fake.hold_download.store(true, SeqCst);
        let tracks = fake.tracks_of("al1");
        s.book()
            .index
            .insert(PathBuf::from("/x/t1.mp3"), tracks[0].r#ref.clone());
        s.download_tracks(id, tracks);
        s.drain();
        let titles: Vec<_> = s.downloads.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(titles, ["Phare", "Écume"]);
        fake.hold_download.store(false, SeqCst);
        wait_for(&mut s, |s| s.downloads.is_empty());
        assert_eq!(fake.downloads.load(SeqCst), 2);
    }

    #[test]
    fn queued_titles_are_not_queued_twice() {
        let (mut s, fake, id, _root) = setup();
        fake.hold_download.store(true, SeqCst);
        s.download_tracks(id.clone(), fake.tracks_of("al1"));
        s.download_tracks(id, fake.tracks_of("al1"));
        s.drain();
        assert_eq!(s.downloads.len(), 3);
        fake.hold_download.store(false, SeqCst);
        wait_for(&mut s, |s| s.downloads.is_empty());
    }

    #[test]
    fn titles_colliding_after_sanitize_get_distinct_destinations() {
        let (mut s, fake, id, root) = setup();
        fake.hold_download.store(true, SeqCst);
        let mut a = fake.track("c1", "A/B", "Marées", 1);
        let mut b = fake.track("c2", "A?B", "Marées", 1);
        a.track_number = None;
        b.track_number = None;
        s.download_tracks(id, vec![a, b]);
        let mut dests = s.queued_destinations();
        dests.sort();
        assert_eq!(dests.len(), 2);
        let dir = root.join("Marées");
        let names: Vec<_> = dests
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["A_B (2).mp3", "A_B.mp3"]);
        assert!(dests.iter().all(|p| p.starts_with(&dir)));
        fake.hold_download.store(false, SeqCst);
        wait_for(&mut s, |s| s.downloads.is_empty());
    }

    #[test]
    fn destinations_held_during_a_scan_still_count_as_taken() {
        let (mut s, fake, id, _root) = setup();
        s.scanning = true;
        let mut a = fake.track("c1", "A/B", "Marées", 1);
        let mut b = fake.track("c2", "A?B", "Marées", 1);
        a.track_number = None;
        b.track_number = None;
        s.download_tracks(id.clone(), vec![a]);
        s.download_tracks(id, vec![b]);
        let dests = s.queued_destinations();
        assert_eq!(dests.len(), 2);
        assert_ne!(dests[0], dests[1]);
    }

    #[test]
    fn downloads_wait_for_the_scan_to_finish() {
        let (mut s, fake, id, _root) = setup();
        fake.hold_download.store(true, SeqCst);
        s.scanning = true;
        s.download_tracks(id, fake.tracks_of("al1"));
        s.drain();
        assert!(s.downloads.is_empty(), "nothing is queued during a scan");
        assert_eq!(s.queued_destinations().len(), 3, "the jobs are held");

        // The scan ends (this one with an error: nothing is saved).
        s.tx.send(crate::state::Msg::Scanned {
            dir: PathBuf::from("/absent"),
            tracks: None,
            error: Some("test".into()),
        })
        .unwrap();
        s.drain();
        assert!(!s.scanning);
        assert_eq!(s.downloads.len(), 3, "the held jobs start");
        fake.hold_download.store(false, SeqCst);
        wait_for(&mut s, |s| s.downloads.is_empty());
        assert_eq!(fake.downloads.load(SeqCst), 3);
    }

    #[test]
    fn download_artist_loads_albums_and_titles_then_queues_everything() {
        let (mut s, fake, id, _root) = setup();
        fake.hold_download.store(true, SeqCst);
        s.download_artist(id, fake.rref("ar1"));
        wait_for(&mut s, |s| s.downloads.len() == 5);
        fake.hold_download.store(false, SeqCst);
        wait_for(&mut s, |s| s.downloads.is_empty());
        assert_eq!(fake.downloads.load(SeqCst), 5);
    }

    #[test]
    fn downloaded_track_shows_badge() {
        let (mut s, fake, id, _root) = setup();
        let tracks = fake.tracks_of("al1");
        s.book()
            .index
            .insert(PathBuf::from("/x/t1.mp3"), tracks[0].r#ref.clone());
        let mut rt = {
            s.go(View::RemoteAlbum(id, fake.rref("al1")));
            browser(s, (390.0, 844.0))
        };
        pump(&mut rt, |s| !s.remote.tracks.is_empty());
        assert!(rt.find("remote/badge/t1").is_some());
        assert!(rt.find("remote/badge/t2").is_none());
        assert!(rt.find("remote/delete/track/t1").is_some());
        assert!(rt.find("remote/download/track/t1").is_none());
        assert!(rt.find("remote/download/track/t2").is_some());
        assert!(rt.find("remote/delete/track/t2").is_none());
    }

    #[test]
    fn delete_downloaded_album_removes_files_and_badges() {
        let (mut s, fake, id, root) = setup();
        let mut files = Vec::new();
        for t in fake.tracks_of("al1") {
            let f = root.join(format!("{}.mp3", t.r#ref.item));
            wav_file(&f);
            s.book().index.insert(f.clone(), t.r#ref.clone());
            files.push(f);
        }
        s.go(View::RemoteAlbum(id, fake.rref("al1")));
        let mut rt = browser(s, (390.0, 844.0));
        pump(&mut rt, |s| !s.remote.tracks.is_empty());
        assert!(rt.find("remote/badge/t2").is_some());

        tap(&mut rt, "remote/delete/album/al1");
        assert!(
            files.iter().all(|f| f.exists()),
            "nothing before the answer"
        );
        assert!(rt.find("remote/delete/confirm").is_some());
        tap(&mut rt, "remote/delete/cancel");
        assert!(rt.find("remote/delete/confirm").is_none());
        assert!(files.iter().all(|f| f.exists()));

        tap(&mut rt, "remote/delete/album/al1");
        tap(&mut rt, "remote/delete/confirm");
        assert!(files.iter().all(|f| !f.exists()));
        assert!(files.iter().all(|f| !rt.state.index_contains(f)));
        for item in ["t1", "t2", "t3"] {
            assert!(rt.find(&format!("remote/badge/{item}")).is_none(), "{item}");
        }
        assert!(rt.find("remote/delete/album/al1").is_none());
    }

    #[test]
    fn delete_a_single_track_asks_first() {
        let (mut s, fake, id, root) = setup();
        let t = fake.tracks_of("al1");
        let f = root.join("t1.mp3");
        wav_file(&f);
        s.book().index.insert(f.clone(), t[0].r#ref.clone());
        s.go(View::RemoteAlbum(id, fake.rref("al1")));
        let mut rt = browser(s, (390.0, 844.0));
        pump(&mut rt, |s| !s.remote.tracks.is_empty());
        tap(&mut rt, "remote/delete/track/t1");
        assert!(f.exists());
        assert_eq!(
            rt.state.pending_delete_count(),
            Some(1),
            "the dialog asks about one title"
        );
        tap(&mut rt, "remote/delete/confirm");
        assert!(!f.exists());
    }

    #[test]
    fn network_error_shows_retry() {
        let (s, fake, id, _root) = setup();
        fake.fail.store(true, SeqCst);
        let mut rt = browser(s, (390.0, 844.0));
        rt.state.open_remote(id);
        pump(&mut rt, |s| s.remote.error.is_some());
        let msg = rt.state.remote.error.clone().unwrap();
        assert!(msg.contains("hors ligne"), "{msg}");
        assert!(!msg.contains("pw"));
        assert!(rt.find("remote/retry").is_some());
        assert!(rt.state.remote.artists.is_empty());

        fake.fail.store(false, SeqCst);
        tap(&mut rt, "remote/retry");
        pump(&mut rt, |s| !s.remote.artists.is_empty());
        assert!(rt.state.remote.error.is_none());
        assert!(rt.find("remote/retry").is_none());
    }

    #[test]
    fn late_result_does_not_overwrite_another_view() {
        let (mut s, fake, id, _root) = setup();
        fake.hold_browse.store(true, SeqCst);
        s.open_remote(id);
        assert!(s.remote.loading);
        s.go(View::Settings);
        assert!(!s.remote.loading);
        fake.hold_browse.store(false, SeqCst);
        wait_for(&mut s, |_| fake.browse_done.load(SeqCst));
        std::thread::sleep(Duration::from_millis(150));
        s.drain();
        assert!(s.remote.artists.is_empty());
        assert!(!s.remote.loading);
    }

    #[test]
    fn late_result_of_a_previous_page_is_dropped() {
        let (mut s, fake, id, _root) = setup();
        fake.hold_browse.store(true, SeqCst);
        s.open_remote(id.clone());
        // The user moves on before the artists arrive.
        s.go(View::RemoteArtist(id, fake.rref("ar1")));
        fake.hold_browse.store(false, SeqCst);
        wait_for(&mut s, |s| !s.remote.albums.is_empty());
        std::thread::sleep(Duration::from_millis(150));
        s.drain();
        assert!(s.remote.artists.is_empty(), "the artists list is stale");
        assert_eq!(s.remote.albums.len(), 2);
    }

    #[test]
    fn search_lists_results_and_clearing_goes_back_to_artists() {
        let (s, _fake, id, _root) = setup();
        let mut rt = browser(s, (390.0, 844.0));
        rt.state.open_remote(id);
        pump(&mut rt, |s| !s.remote.artists.is_empty());
        rt.state.remote.query = rune::TextEdit::new("sel");
        rt.state.search_remote();
        pump(&mut rt, |s| !s.remote.tracks.is_empty());
        assert!(rt.state.remote.artists.is_empty());
        assert!(rt.find("remote/track/t1").is_some());
        rt.state.clear_remote_search();
        pump(&mut rt, |s| !s.remote.artists.is_empty());
        assert!(rt.state.remote.tracks.is_empty());
    }

    #[test]
    fn a_title_found_by_search_plays() {
        let (s, _fake, id, _root) = setup();
        let mut rt = browser(s, (390.0, 844.0));
        rt.state.open_remote(id);
        rt.state.remote.query = rune::TextEdit::new("sel");
        rt.state.search_remote();
        pump(&mut rt, |s| !s.remote.loading && !s.remote.tracks.is_empty());
        let found = application::catalog::to_track(&rt.state.remote.tracks[0]).id;
        let known = |id| {
            let map = crate::state::services().remote_tracks.read().unwrap();
            map.contains_key(id)
        };
        assert!(!known(&found));
        tap(&mut rt, "remote/track/t1");
        assert!(known(&found), "the tap hands the title to the player");
    }

    #[test]
    fn search_results_filter_and_fold() {
        use crate::state::RemoteSection::{Albums, Artists, Tracks};
        let (s, fake, id, _root) = setup();
        let mut rt = browser(s, (390.0, 844.0));
        rt.state.open_remote(id);
        pump(&mut rt, |s| !s.remote.artists.is_empty());
        assert!(rt.find("remote/filter/all").is_none(), "only on results");
        let artist = format!("remote/artist/{}", rt.state.remote.artists[0].r#ref.item);
        let artists = rt.state.remote.artists.clone();
        rt.state.remote.query = rune::TextEdit::new("sel");
        rt.state.search_remote();
        pump(&mut rt, |s| !s.remote.tracks.is_empty());
        rt.state.remote.artists = artists;
        settle(&mut rt);
        let title = "remote/track/t1";
        assert!(rt.find(title).is_some() && rt.find(&artist).is_some());

        tap(&mut rt, "remote/fold/artists");
        settle(&mut rt);
        assert_eq!(rt.state.remote.folded, [Artists]);
        assert!(rt.find(title).is_some() && rt.find(&artist).is_none());
        // Asked for alone, a folded section shows.
        tap(&mut rt, "remote/filter/artists");
        settle(&mut rt);
        assert!(rt.find(title).is_none() && rt.find(&artist).is_some());
        tap(&mut rt, "remote/filter/tracks");
        settle(&mut rt);
        assert_eq!(rt.state.remote.filter, Some(Tracks));
        assert!(rt.find(title).is_some() && rt.find(&artist).is_none());
        tap(&mut rt, "remote/filter/albums");
        settle(&mut rt);
        assert_eq!(rt.state.remote.count(Albums), 0);
        assert!(rt.find("remote/no-match").is_some());
        // The filter only concerns results: clearing the search shows the artists.
        rt.state.clear_remote_search();
        pump(&mut rt, |s| !s.remote.artists.is_empty());
        assert!(rt.find(&artist).is_some());
        drop(fake);
    }

    #[test]
    fn servers_button_is_on_both_albums_pages_and_needs_a_source() {
        use crate::state::Sort;
        for sort in [Sort::Album, Sort::Folders] {
            let mut rt = runtime((390.0, 844.0));
            rt.state.set_sort(sort);
            rt.state.go(View::Albums);
            settle(&mut rt);
            assert!(rt.find("albums/servers").is_none(), "{sort:?}: no source");

            let (mut s, _fake, id, _root) = setup();
            s.set_sort(sort);
            s.go(View::Albums);
            let mut rt = browser(s, (390.0, 844.0));
            settle(&mut rt);
            assert!(rt.find("albums/servers").is_some(), "{sort:?}");
            tap(&mut rt, "albums/servers");
            assert_eq!(rt.state.view, View::Remote(id), "{sort:?}");
        }
    }

    fn files_under(dir: &std::path::Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else {
                    out.push(p);
                }
            }
        }
        out
    }

    #[test]
    fn deleting_a_source_stops_its_downloads() {
        let (mut s, fake, id, root) = setup();
        fake.hold_download.store(true, SeqCst);
        s.download_tracks(id.clone(), fake.tracks_of("al1"));
        s.drain();
        assert_eq!(s.downloads.len(), 3);
        s.ask_delete_source(&id);
        assert!(s.sources.sources().is_empty());
        fake.hold_download.store(false, SeqCst);
        wait_for(&mut s, |s| s.downloads.is_empty());
        assert!(
            fake.downloads.load(SeqCst) <= 1,
            "only the running one got through"
        );
        assert!(s.book().index.paths_of_source(&id).is_empty());
        assert!(s.queued_destinations().is_empty());
        let left: Vec<_> = files_under(&root)
            .into_iter()
            .filter(|p| !p.ends_with(application::offline_path::ALBUM_MARKER))
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }

    #[test]
    fn deleting_a_source_drops_its_held_downloads() {
        let (mut s, fake, id, _root) = setup();
        s.scanning = true;
        s.download_tracks(id.clone(), fake.tracks_of("al1"));
        assert_eq!(s.queued_destinations().len(), 3);
        s.ask_delete_source(&id);
        assert!(s.queued_destinations().is_empty());
    }

    #[test]
    fn destinations_differing_only_by_case_are_distinct() {
        let (mut s, fake, id, root) = setup();
        fake.hold_download.store(true, SeqCst);
        let dir = root.join("Marées");
        // Another title already downloaded as "02 - PHARE.mp3".
        s.book()
            .index
            .insert(dir.join("02 - PHARE.mp3"), fake.rref("other"));
        let a = fake.track("c1", "Sel", "Marées", 1);
        let b = fake.track("c2", "SEL", "Marées", 1);
        let c = fake.track("c3", "Phare", "Marées", 2);
        s.download_tracks(id, vec![a, b, c]);
        let mut names: Vec<_> = s
            .queued_destinations()
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            ["01 - SEL (2).mp3", "01 - Sel.mp3", "02 - Phare (2).mp3"]
        );
        fake.hold_download.store(false, SeqCst);
        wait_for(&mut s, |s| s.downloads.is_empty());
    }

    #[test]
    fn server_covers_are_dropped_when_leaving_the_server_pages() {
        let (mut s, _fake, id, _root) = setup();
        s.open_remote(id.clone());
        s.request_remote_cover(id.clone(), "c1".into());
        s.request_remote_cover(id.clone(), "c2".into());
        assert_eq!(s.remote_cover_count(), 2);
        s.go(View::Albums);
        assert_eq!(s.remote_cover_count(), 0);
        // Answers still on their way are not kept either.
        std::thread::sleep(Duration::from_millis(200));
        s.drain();
        assert_eq!(s.remote_cover_count(), 0);
    }

    #[test]
    fn albums_of_the_same_name_get_their_own_folders() {
        let (mut s, fake, id, root) = setup();
        fake.hold_download.store(true, SeqCst);
        let a = fake.track("c1", "Sel", "Marées", 1);
        let mut b = fake.track("c2", "Sel", "Marées", 1);
        b.artist = "Autre".into();
        s.download_tracks(id.clone(), vec![a, b]);
        let mut dirs: Vec<_> = s
            .queued_destinations()
            .iter()
            .map(|p| p.parent().unwrap().to_path_buf())
            .collect();
        dirs.sort();
        assert_eq!(dirs, [root.join("Marées"), root.join("Marées (2)")]);
        // A later title of the first album goes back to its folder.
        s.download_tracks(id, vec![fake.track("c3", "Phare", "Marées", 2)]);
        let phare = root.join("Marées").join("02 - Phare.mp3");
        assert!(s.queued_destinations().contains(&phare));
        fake.hold_download.store(false, SeqCst);
        wait_for(&mut s, |s| s.downloads.is_empty());
    }

    #[test]
    fn whole_album_source_queues_one_album_job() {
        let (mut s, fake, id, root) = setup();
        fake.whole.store(true, SeqCst);
        fake.hold_download.store(true, SeqCst);
        s.download_album(id.clone(), fake.rref("al1"));
        wait_for(&mut s, |s| !s.downloads.is_empty());
        let titles: Vec<_> = s.downloads.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(titles, ["Marées"]);
        assert_eq!(s.queued_destinations(), [root.join("Marées")]);
        // Asking again while it runs queues nothing more.
        s.download_tracks(id, vec![fake.track("t2", "Phare", "Marées", 2)]);
        std::thread::sleep(Duration::from_millis(200));
        s.drain();
        assert_eq!(s.downloads.len(), 1);
        fake.hold_download.store(false, SeqCst);
        wait_for(&mut s, |s| s.downloads.is_empty());
        assert_eq!(fake.downloads.load(SeqCst), 3);
        assert_eq!(fake.skips.lock().unwrap().len(), 1);
    }

    #[test]
    fn whole_album_tracks_and_artist_are_grouped_by_album() {
        let (mut s, fake, id, _root) = setup();
        fake.whole.store(true, SeqCst);
        fake.hold_download.store(true, SeqCst);
        s.download_tracks(
            id.clone(),
            vec![
                fake.track("t1", "Sel", "Marées", 1),
                fake.track("t3", "Écume", "Marées", 3),
                fake.track("u2", "Jusant", "Reflux", 2),
            ],
        );
        wait_for(&mut s, |s| s.downloads.len() == 2);
        let mut titles: Vec<_> = s.downloads.iter().map(|r| r.title.clone()).collect();
        titles.sort();
        assert_eq!(titles, ["Marées", "Reflux"]);
        fake.hold_download.store(false, SeqCst);
        wait_for(&mut s, |s| s.downloads.is_empty());
        assert_eq!(fake.downloads.load(SeqCst), 5);
    }

    #[test]
    fn whole_album_artist_queues_one_job_per_album() {
        let (mut s, fake, id, _root) = setup();
        fake.whole.store(true, SeqCst);
        fake.hold_download.store(true, SeqCst);
        s.download_artist(id, fake.rref("ar1"));
        wait_for(&mut s, |s| s.downloads.len() == 2);
        fake.hold_download.store(false, SeqCst);
        wait_for(&mut s, |s| s.downloads.is_empty());
    }

    #[test]
    fn partly_downloaded_album_passes_skip() {
        let (mut s, fake, id, _root) = setup();
        fake.whole.store(true, SeqCst);
        let first = fake.rref("t1");
        s.book()
            .index
            .insert(PathBuf::from("/x/01 - Sel.mp3"), first.clone());
        s.download_album(id, fake.rref("al1"));
        wait_for(&mut s, |s| !s.downloads.is_empty());
        wait_for(&mut s, |s| s.downloads.is_empty());
        let skips = fake.skips.lock().unwrap().clone();
        assert_eq!(skips, [std::collections::HashSet::from([first])]);
        assert_eq!(fake.downloads.load(SeqCst), 2);
    }

    #[test]
    fn fully_downloaded_album_is_not_queued() {
        let (mut s, fake, id, _root) = setup();
        fake.whole.store(true, SeqCst);
        for (i, t) in fake.tracks_of("al1").into_iter().enumerate() {
            s.book()
                .index
                .insert(PathBuf::from(format!("/x/{i}.mp3")), t.r#ref);
        }
        s.download_album(id, fake.rref("al1"));
        wait_for(&mut s, |s| {
            s.toasts.iter().any(|t| t.text == "Déjà téléchargé")
        });
        assert!(s.downloads.is_empty());
        assert!(s.queued_destinations().is_empty());
    }

    #[test]
    fn whole_album_waits_for_the_scan_and_is_dropped_with_its_source() {
        let (mut s, fake, id, _root) = setup();
        fake.whole.store(true, SeqCst);
        s.scanning = true;
        s.download_album(id.clone(), fake.rref("al1"));
        wait_for(&mut s, |s| s.queued_destinations().len() == 1);
        assert!(s.downloads.is_empty(), "held during the scan");
        s.ask_delete_source(&id);
        assert!(s.queued_destinations().is_empty());
    }

    #[test]
    fn whole_album_track_button_downloads_the_album() {
        let (s, fake, id, _root) = setup();
        fake.whole.store(true, SeqCst);
        fake.hold_download.store(true, SeqCst);
        let mut rt = browser(s, (1120.0, 900.0));
        rt.state.go(View::RemoteAlbum(id, fake.rref("al1")));
        pump(&mut rt, |s| !s.remote.tracks.is_empty());
        tap(&mut rt, "remote/download/track/t2");
        assert!(
            rt.state
                .toasts
                .iter()
                .any(|t| t.text == "Bandcamp : l'album entier est téléchargé")
        );
        pump(&mut rt, |s| !s.downloads.is_empty());
        let titles: Vec<_> = rt
            .state
            .downloads
            .iter()
            .map(|r| r.title.as_str())
            .collect();
        assert_eq!(titles, ["Marées"]);
        fake.hold_download.store(false, SeqCst);
        pump(&mut rt, |s| s.downloads.is_empty());
    }

    #[test]
    fn browse_button_in_settings_opens_the_server() {
        let (mut s, _fake, id, _root) = setup();
        s.view = View::Settings;
        let mut rt = browser(s, (1120.0, 1800.0));
        settle(&mut rt);
        tap(&mut rt, &format!("sources/browse/{id}"));
        assert_eq!(rt.state.view, View::Remote(id));
    }

    // ── Servers' catalogs in the library ─────────────────────────────────────

    /// Syncs the catalog of `id` and waits for the answer.
    fn synced(s: &mut App, id: &SourceId) {
        s.sync_catalog(id);
        assert!(s.syncing.contains(id));
        wait_for(s, |s| !s.syncing.contains(id));
    }

    fn index_of(s: &App, title: &str) -> usize {
        s.tracks
            .iter()
            .position(|t| t.title == title)
            .unwrap_or_else(|| panic!("{title} in the library"))
    }

    fn album_titles(s: &App, title: &str) -> Vec<String> {
        let a = s.albums.iter().find(|a| a.title == title).unwrap();
        a.tracks
            .iter()
            .map(|&i| s.tracks[i].title.clone())
            .collect()
    }

    #[test]
    fn catalog_tracks_show_in_albums() {
        let (mut s, _fake, id, _root) = setup();
        synced(&mut s, &id);
        assert_eq!(s.catalogs[&id].tracks.len(), 6);
        // The three titles of Marées the library has stay local only.
        assert_eq!(s.tracks.len(), 6 + 3);
        assert_eq!(
            album_titles(&s, "Marées"),
            ["Sel", "Phare", "Écume", "Houle"]
        );
        let marees = s.albums.iter().find(|a| a.title == "Marées").unwrap();
        assert!(marees.has_local);
        assert!(s.is_remote(index_of(&s, "Houle")));
        assert!(!s.is_remote(index_of(&s, "Sel")));
        let reflux = s.albums.iter().find(|a| a.title == "Reflux").unwrap();
        assert!(!reflux.has_local);
        assert_eq!(album_titles(&s, "Reflux"), ["Ressac", "Jusant"]);
        // The player finds them.
        let houle = s.tracks[index_of(&s, "Houle")].id.clone();
        assert!(
            crate::state::services()
                .remote_tracks
                .read()
                .unwrap()
                .contains_key(&houle)
        );
    }

    #[test]
    fn local_filter_hides_remote_only_albums() {
        let (mut s, _fake, id, _root) = setup();
        synced(&mut s, &id);
        let titles = |s: &App| -> Vec<String> {
            s.filtered_albums()
                .iter()
                .map(|&a| s.albums[a].title.clone())
                .collect()
        };
        assert!(titles(&s).contains(&"Reflux".to_string()));
        s.set_library_filter(crate::state::LibraryFilter::Local);
        assert!(!titles(&s).contains(&"Reflux".to_string()));
        assert!(titles(&s).contains(&"Marées".to_string()));
        assert!(s.filtered().iter().all(|&i| !s.is_remote(i)));
        assert_eq!(s.filtered().len(), 6);
        s.search = rune::TextEdit::new("houle");
        assert!(s.filtered().is_empty(), "search hides remote titles too");
        s.search = rune::TextEdit::new("");
        // An artist with local albums stays.
        assert_eq!(s.filtered_artists().len(), 2);
        s.set_library_filter(crate::state::LibraryFilter::All);
        assert!(titles(&s).contains(&"Reflux".to_string()));
        assert_eq!(s.filtered().len(), 9);
    }

    #[test]
    fn scan_keeps_remote_tracks() {
        let (mut s, _fake, id, _root) = setup();
        synced(&mut s, &id);
        let local: Vec<Track> = s
            .tracks
            .iter()
            .filter(|t| t.remote.is_none())
            .cloned()
            .collect();
        s.tx.send(crate::state::Msg::Scanned {
            dir: PathBuf::from("/m"),
            tracks: Some(local),
            error: None,
        })
        .unwrap();
        s.drain();
        assert_eq!(s.tracks.len(), 9);
        assert!(s.is_remote(index_of(&s, "Ressac")));
    }

    #[test]
    fn failed_sync_keeps_the_old_catalog() {
        let (mut s, fake, id, _root) = setup();
        synced(&mut s, &id);
        let before = s.catalogs[&id].clone();
        assert!(s.online);
        fake.fail.store(true, SeqCst);
        let toasts = s.toasts.len();
        synced(&mut s, &id);
        assert_eq!(s.catalogs[&id], before);
        assert_eq!(s.tracks.len(), 9);
        assert!(!s.online, "the server could not be reached");
        assert_eq!(s.toasts.len(), toasts, "an automatic sync fails quietly");

        s.refresh_catalog(&id);
        wait_for(&mut s, |s| !s.syncing.contains(&id));
        assert_eq!(s.catalogs[&id], before);
        assert_eq!(s.toasts.len(), toasts + 1, "« Actualiser » says it failed");

        fake.fail.store(false, SeqCst);
        synced(&mut s, &id);
        assert!(s.online);
    }

    #[test]
    fn removing_a_source_drops_its_remote_tracks() {
        let (mut s, fake, id, _root) = setup();
        synced(&mut s, &id);
        s.connect_source(&id);
        // A title of the source is loading when the source goes.
        fake.hold_stream.store(true, SeqCst);
        let houle = index_of(&s, "Houle");
        let houle_id = s.tracks[houle].id.clone();
        let list = vec![houle, index_of(&s, "Ressac")];
        s.play_list(&list, 0);
        {
            let p = crate::state::services().player.lock().unwrap();
            assert_eq!(p.get_state().current_track_id.as_ref(), Some(&houle_id));
            assert!(p.get_state().loading);
        }
        s.ask_delete_source(&id);
        fake.hold_stream.store(false, SeqCst);
        assert!(s.catalogs.is_empty());
        assert_eq!(s.tracks.len(), 6);
        assert!(s.tracks.iter().all(|t| t.remote.is_none()));
        assert!(s.albums.iter().all(|a| a.title != "Reflux"));
        assert!(
            crate::state::services()
                .remote_tracks
                .read()
                .unwrap()
                .is_empty()
        );
        let p = crate::state::services().player.lock().unwrap();
        assert_eq!(p.get_state().current_track_id, None);
        assert!(!p.get_state().loading);
        assert!(p.queue().is_empty(), "its titles leave the queue");
    }

    #[test]
    fn queued_remote_titles_stay_playable_once_downloaded() {
        let (mut s, fake, id, _root) = setup();
        synced(&mut s, &id);
        s.connect_source(&id);
        fake.hold_stream.store(true, SeqCst);
        let list: Vec<usize> = ["Houle", "Ressac", "Jusant"]
            .iter()
            .map(|t| index_of(&s, t))
            .collect();
        let ids: Vec<_> = list.iter().map(|&i| s.tracks[i].id.clone()).collect();
        s.play_list(&list, 0);
        // The whole album lands on the device: its server copies leave the library.
        let mut local: Vec<Track> = s
            .tracks
            .iter()
            .filter(|t| t.remote.is_none())
            .cloned()
            .collect();
        for (item, title, album) in [
            ("t4", "Houle", "Marées"),
            ("u1", "Ressac", "Reflux"),
            ("u2", "Jusant", "Reflux"),
        ] {
            let path = PathBuf::from(format!("/m/Hors ligne/{album}/{title}.mp3"));
            local.push(Track::new(title, "Nova Lune", album, path.clone()));
            s.book().index.insert(path, fake_ref(&id, item));
        }
        s.set_library(local);
        assert!(s.tracks.iter().all(|t| t.remote.is_none()));
        {
            let remote = crate::state::services().remote_tracks.read().unwrap();
            assert!(
                ids.iter().all(|i| remote.contains_key(i)),
                "the queue still finds them"
            );
        }
        let mut p = crate::state::services().player.lock().unwrap();
        assert_eq!(p.current_track().map(|t| t.id), Some(ids[0].clone()));
        p.skip_to_next().unwrap();
        assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[1]));
        assert_eq!(
            p.current_track().map(|t| t.title),
            Some("Ressac".to_string())
        );
        p.stop().unwrap();
        p.set_queue(Vec::new());
        drop(p);
        fake.hold_stream.store(false, SeqCst);
    }

    #[test]
    fn removing_a_source_drops_its_hidden_queued_titles() {
        let (mut s, fake, id, _root) = setup();
        synced(&mut s, &id);
        s.connect_source(&id);
        fake.hold_stream.store(true, SeqCst);
        let list: Vec<usize> = ["Houle", "Ressac"]
            .iter()
            .map(|t| index_of(&s, t))
            .collect();
        s.play_list(&list, 0);
        // Ressac is downloaded: its server copy is hidden but still queued.
        let path = PathBuf::from("/m/Hors ligne/Reflux/Ressac.mp3");
        let mut local: Vec<Track> = s
            .tracks
            .iter()
            .filter(|t| t.remote.is_none())
            .cloned()
            .collect();
        local.push(Track::new("Ressac", "Nova Lune", "Reflux", path.clone()));
        s.book().index.insert(path.clone(), fake_ref(&id, "u1"));
        s.set_library(local);
        s.book().index.remove(&path);
        s.ask_delete_source(&id);
        fake.hold_stream.store(false, SeqCst);
        assert!(
            crate::state::services()
                .remote_tracks
                .read()
                .unwrap()
                .is_empty()
        );
        let p = crate::state::services().player.lock().unwrap();
        assert!(p.queue().is_empty(), "{:?}", p.queue().tracks());
        assert_eq!(p.get_state().current_track_id, None);
    }

    #[test]
    fn downloaded_remote_track_shows_once() {
        let (mut s, _fake, id, _root) = setup();
        // Downloaded without its number: only the download index ties it to the server.
        let path = PathBuf::from("/m/Hors ligne/Reflux/Ressac.mp3");
        let mut local: Vec<Track> = s.tracks.clone();
        local.push(Track::new("Ressac", "Nova Lune", "Reflux", path.clone()));
        s.set_library(local);
        s.book().index.insert(path, fake_ref(&id, "u1"));
        synced(&mut s, &id);
        let ressac: Vec<usize> = (0..s.tracks.len())
            .filter(|&i| s.tracks[i].title == "Ressac")
            .collect();
        assert_eq!(ressac.len(), 1);
        assert!(!s.is_remote(ressac[0]));
        assert_eq!(album_titles(&s, "Reflux"), ["Jusant", "Ressac"]);
    }

    fn fake_ref(id: &SourceId, item: &str) -> RemoteRef {
        RemoteRef {
            source: id.clone(),
            item: item.into(),
        }
    }

    #[test]
    fn offline_tap_on_remote_track_toasts() {
        let (mut s, _fake, id, _root) = setup();
        synced(&mut s, &id);
        s.online = false;
        let before = crate::state::services()
            .player
            .lock()
            .unwrap()
            .get_state()
            .current_track_id
            .clone();
        let houle = index_of(&s, "Houle");
        s.play_list(&[houle], 0);
        assert!(s.toasts.iter().any(|t| t.text == "Hors connexion"));
        let after = crate::state::services()
            .player
            .lock()
            .unwrap()
            .get_state()
            .current_track_id
            .clone();
        assert_eq!(after, before, "nothing starts");
    }

    /// The streaming toast once given while casting (now gone).
    const NOT_YET: &str = "Cast des titres en streaming : bientôt";

    #[test]
    fn cast_to_accepts_a_queue_with_streamed_tracks() {
        let (mut s, _fake, id, _root) = setup();
        synced(&mut s, &id);
        let services = crate::state::services();
        let ctx = crate::cast::CastContext {
            player: &services.player,
            audio: services.audio.clone(),
            tracks: services.repository.clone(),
            cover: Arc::new(|_| None),
            growing: None,
            streamed: Arc::new(|_| None),
            remote_cover: Arc::new(|_| None),
        };
        let opts = crate::cast::CastOptions {
            discovery: false,
            host: Some("127.0.0.1".into()),
            ..crate::cast::CastOptions::default()
        };
        let (tx, _rx) = std::sync::mpsc::channel();
        s.cast = crate::cast::CastHub::start_with(&temp("hub"), "Pixel 8", tx, ctx, opts);
        assert!(s.cast.is_some());
        // Nothing listens there: the cast fails once started, on its thread.
        let closed = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let ids = vec![
            s.tracks[index_of(&s, "Sel")].id.clone(),
            s.tracks[index_of(&s, "Houle")].id.clone(),
        ];
        services.player.lock().unwrap().set_queue(ids);
        s.cast_to(domain::entities::cast::CastDevice {
            id: "salon".into(),
            name: "Salon".into(),
            host: "127.0.0.1".into(),
            port: closed,
            proto: domain::entities::cast::CAST_PROTO,
            kind: domain::entities::cast::DeviceKind::Chromecast,
        });
        services.player.lock().unwrap().set_queue(Vec::new());
        assert!(
            !s.toasts.iter().any(|t| t.text == NOT_YET),
            "{:?}",
            s.toasts.iter().map(|t| &t.text).collect::<Vec<_>>()
        );
        assert_eq!(s.cast_waiting.as_deref(), Some("salon"), "the cast starts");
    }

    /// Puts the player's output on a silent stand-in for a cast device until
    /// dropped.
    struct FakeCast;

    impl FakeCast {
        fn start() -> FakeCast {
            let audio = &crate::state::services().audio;
            audio.set_output(Arc::new(crate::null_audio::NullAudio));
            assert!(audio.is_remote());
            FakeCast
        }
    }

    impl Drop for FakeCast {
        fn drop(&mut self) {
            let audio = &crate::state::services().audio;
            audio.set_output(audio.local());
        }
    }

    fn player_state() -> (Option<domain::entities::track::TrackId>, usize) {
        let p = crate::state::services().player.lock().unwrap();
        (
            p.get_state().current_track_id.clone(),
            p.queue().tracks().len(),
        )
    }

    #[test]
    fn enqueue_streamed_while_casting_is_accepted() {
        let (mut s, fake, id, _root) = setup();
        synced(&mut s, &id);
        s.connect_source(&id);
        // The titles stay loading: nothing reaches the output.
        fake.hold_stream.store(true, SeqCst);
        let (houle, ressac) = (index_of(&s, "Houle"), index_of(&s, "Ressac"));
        let _cast = FakeCast::start();

        s.play_list(&[houle, ressac], 0);
        s.enqueue(&[houle, ressac]);
        let (current, queued) = player_state();
        {
            let mut p = crate::state::services().player.lock().unwrap();
            let _ = p.stop();
            p.set_queue(Vec::new());
        }
        fake.hold_stream.store(false, SeqCst);
        assert!(!s.toasts.iter().any(|t| t.text == NOT_YET));
        assert_eq!(current, Some(s.tracks[houle].id.clone()), "it plays");
        assert_eq!(queued, 4, "both are added");
        assert!(
            s.toasts
                .iter()
                .any(|t| t.text == "2 titres ajoutés à la file")
        );
    }

    /// Waits until the session keeps `cover` for `id`.
    fn wait_cover(id: &domain::entities::track::TrackId, cover: Option<Vec<u8>>) {
        let end = Instant::now() + Duration::from_secs(10);
        while crate::session::cached_cover(id) != Some(cover.clone()) {
            assert!(Instant::now() < end, "timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn remote_track_cover_is_fetched_by_the_session() {
        let (mut s, fake, id, _root) = setup();
        synced(&mut s, &id);
        fake.covers.store(true, SeqCst);
        crate::state::services()
            .stream_cache
            .set_client(id.clone(), fake.clone());
        let houle = s.tracks[index_of(&s, "Houle")].id.clone();
        let sel = s.tracks[index_of(&s, "Sel")].id.clone();
        // Nothing is kept for a server's title before its cover arrives;
        // the session fetches it itself (the UI may be asleep).
        assert_eq!(crate::session::lookup_cover(Some(&houle), true), None);
        wait_cover(&houle, Some(b"cover:cv-t4".to_vec()));
        assert_eq!(
            crate::session::lookup_cover(Some(&houle), true),
            Some(b"cover:cv-t4".to_vec())
        );
        // A local title in between, then the server's title again.
        crate::session::lookup_cover(Some(&sel), false);
        assert_eq!(crate::session::cached_cover(&sel), Some(None));
        assert_eq!(crate::session::lookup_cover(Some(&houle), true), None);
        wait_cover(&houle, Some(b"cover:cv-t4".to_vec()));
        crate::state::services().stream_cache.remove_client(&id);
    }

    #[test]
    fn a_network_failure_puts_the_library_offline() {
        let (mut s, _fake, _id, _root) = setup();
        assert!(s.online);
        s.on_playback_error("Sel : lecture impossible (aucune sortie)".into());
        assert!(s.online, "not a network failure");
        s.on_playback_error("Houle : lecture impossible (réseau)".into());
        assert!(!s.online);
        assert!(
            s.toasts
                .iter()
                .any(|t| t.text == "Houle : lecture impossible (réseau)")
        );
        // Bytes from a server: back online.
        s.on_stream_bytes(0);
        assert!(!s.online, "nothing new received");
        s.on_stream_bytes(4096);
        assert!(s.online);
    }

    #[test]
    fn deleted_source_keeps_no_catalog_file_after_its_sync() {
        let (mut s, fake, id, _root) = setup();
        let file = s
            .config_dir
            .clone()
            .unwrap()
            .join(format!("catalog-{}.json", id.0.hyphenated()));
        synced(&mut s, &id);
        assert!(file.exists(), "saved by the sync");
        fake.hold_browse.store(true, SeqCst);
        s.sync_catalog(&id);
        s.ask_delete_source(&id);
        fake.hold_browse.store(false, SeqCst);
        // Written by the sync thread (now), or never (before): then gone.
        let end = Instant::now() + Duration::from_secs(1);
        while !file.exists() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        wait_for(&mut s, |_| !file.exists());
    }

    #[test]
    fn sync_is_due_every_6_hours_and_every_2_minutes_offline() {
        use crate::state::sync_due;
        let h: u64 = 3600;
        let min = |m: u64| Some(Duration::from_secs(m * 60));
        // Online: a catalog 6 h old, unless a sync was tried meanwhile.
        assert!(sync_due(true, None, 10 * h, None));
        assert!(!sync_due(true, Some(5 * h), 10 * h, None));
        assert!(sync_due(true, Some(4 * h), 10 * h, None));
        assert!(!sync_due(true, Some(4 * h), 10 * h, min(30)));
        // Offline: every 2 min, however fresh the catalog.
        assert!(!sync_due(false, Some(10 * h), 10 * h, min(1)));
        assert!(sync_due(false, Some(10 * h), 10 * h, min(2)));
    }

    #[test]
    fn filter_is_remembered() {
        use crate::state::LibraryFilter;
        let cfg = config_dir();
        let mut s = app_in(cfg.clone());
        assert_eq!(s.library_filter, LibraryFilter::All);
        s.demo = false;
        s.set_library_filter(LibraryFilter::Local);
        s.demo = true;
        let again = App::new_with_config_dir(cfg);
        assert_eq!(again.library_filter, LibraryFilter::Local);
    }

    // ── The library screens with the servers' titles ─────────────────────────

    fn album_index(s: &App, title: &str) -> usize {
        s.albums.iter().position(|a| a.title == title).unwrap()
    }

    fn opacity_of(rt: &Runtime<App>, key: &str) -> f32 {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
            .unwrap_or_else(|| panic!("{key} is on screen"))
            .opacity
    }

    /// The key of a title's row on an album page.
    fn row_key(s: &App, title: &str) -> String {
        format!("album-rows/{}", s.tracks[index_of(s, title)].id)
    }

    fn on_screen(rt: &Runtime<App>, text: &str) -> bool {
        rt.elements()
            .into_iter()
            .filter(|e| !e.exiting)
            .any(|e| e.text.as_deref() == Some(text))
    }

    /// The library of the fake server shown in a wide window, on `view`.
    fn library_rt(view: View) -> (Runtime<App>, SourceId, Arc<FakeSource>) {
        let (mut s, fake, id, _root) = setup();
        synced(&mut s, &id);
        s.set_sort(crate::state::Sort::Title);
        s.go(view);
        let mut rt = browser(s, (1120.0, 1800.0));
        settle(&mut rt);
        (rt, id, fake)
    }

    #[test]
    fn cloud_marks_remote_albums_and_tracks() {
        let (mut rt, _id, _fake) = library_rt(View::Albums);
        let s = &rt.state;
        let (reflux, marees) = (album_index(s, "Reflux"), album_index(s, "Marées"));
        let (houle, sel) = (index_of(s, "Houle"), index_of(s, "Sel"));
        assert!(rt.find(&format!("album/{reflux}/cloud")).is_some());
        assert!(rt.find(&format!("album/{marees}/cloud")).is_none());
        rt.state.go(View::Album(marees));
        settle(&mut rt);
        assert!(rt.find(&format!("track/{houle}/cloud")).is_some());
        assert!(rt.find(&format!("track/{sel}/cloud")).is_none());
    }

    #[test]
    fn filter_pills_switch_the_albums_page() {
        use crate::state::LibraryFilter;
        let (mut rt, _id, _fake) = library_rt(View::Albums);
        let reflux = album_index(&rt.state, "Reflux");
        let card = format!("album-{}", rt.state.albums[reflux].key);
        assert!(rt.find(&card).is_some());
        tap(&mut rt, "albums/filter/local");
        assert_eq!(rt.state.library_filter, LibraryFilter::Local);
        assert!(rt.find(&card).is_none(), "remote-only albums are hidden");
        tap(&mut rt, "albums/filter/all");
        assert_eq!(rt.state.library_filter, LibraryFilter::All);
        assert!(rt.find(&card).is_some());
        // The artists page has its own pills.
        rt.state.go(View::Artists);
        settle(&mut rt);
        tap(&mut rt, "artists/filter/local");
        assert_eq!(rt.state.library_filter, LibraryFilter::Local);
        assert!(rt.find("artists/filter/all").is_some());
    }

    #[test]
    fn local_filter_applies_to_the_detail_pages() {
        use crate::state::LibraryFilter;
        let (mut rt, _id, _fake) = library_rt(View::Albums);
        let s = &rt.state;
        let (marees, reflux) = (album_index(s, "Marées"), album_index(s, "Reflux"));
        let artist = s
            .artists
            .iter()
            .position(|a| a.albums.contains(&reflux))
            .unwrap();
        let reflux_card = format!("album-{}", s.albums[reflux].key);
        rt.state.go(View::Album(marees));
        settle(&mut rt);
        assert!(rt.find(&row_key(&rt.state, "Houle")).is_some());
        rt.state.set_library_filter(LibraryFilter::Local);
        settle(&mut rt);
        assert!(rt.find(&row_key(&rt.state, "Sel")).is_some());
        assert!(rt.find(&row_key(&rt.state, "Houle")).is_none());
        rt.state.go(View::Artist(artist));
        settle(&mut rt);
        assert!(rt.find(&reflux_card).is_none());
        rt.state.set_library_filter(LibraryFilter::All);
        settle(&mut rt);
        assert!(rt.find(&reflux_card).is_some());
    }

    /// Stops what the enqueue started and empties the shared player.
    fn clear_player(fake: &FakeSource) {
        let mut p = crate::state::services().player.lock().unwrap();
        let _ = p.stop();
        p.set_queue(Vec::new());
        drop(p);
        fake.hold_stream.store(false, SeqCst);
    }

    #[test]
    fn enqueue_button_adds_the_album() {
        let (mut rt, id, fake) = library_rt(View::Albums);
        fake.hold_stream.store(true, SeqCst);
        rt.state.connect_source(&id);
        let reflux = album_index(&rt.state, "Reflux");
        let n = rt.state.albums[reflux].tracks.len();
        assert_eq!(n, 2);
        rt.state.go(View::Album(reflux));
        settle(&mut rt);
        tap(&mut rt, "album/enqueue");
        let toasts: Vec<_> = rt.state.toasts.iter().map(|t| t.text.clone()).collect();
        clear_player(&fake);
        assert!(
            toasts.contains(&format!("{n} titres ajoutés à la file")),
            "{toasts:?}"
        );
    }

    #[test]
    fn right_click_enqueues_a_title() {
        let (mut rt, id, fake) = library_rt(View::Albums);
        fake.hold_stream.store(true, SeqCst);
        rt.state.connect_source(&id);
        let reflux = album_index(&rt.state, "Reflux");
        rt.state.go(View::Album(reflux));
        settle(&mut rt);
        let (x, y) = rt.find(&row_key(&rt.state, "Ressac")).unwrap();
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        // The title's menu: « Ajouter à la file ».
        assert!(rt.state.track_menu.is_some());
        tap(&mut rt, "track-menu/enqueue");
        assert!(rt.state.track_menu.is_none());
        let toasts: Vec<_> = rt.state.toasts.iter().map(|t| t.text.clone()).collect();
        clear_player(&fake);
        assert!(
            toasts.contains(&"Ajouté à la file".to_string()),
            "{toasts:?}"
        );
    }

    #[test]
    fn album_page_downloads_the_albums_remote_titles() {
        let (mut rt, _id, fake) = library_rt(View::Albums);
        let s = &rt.state;
        let marees = album_index(s, "Marées");
        let houle = index_of(s, "Houle");
        assert!(s.remote_track(houle).unwrap().album_id.is_some());
        fake.hold_download.store(true, SeqCst);
        rt.state.go(View::Album(marees));
        settle(&mut rt);
        tap(&mut rt, "album/download");
        pump(&mut rt, |s| !s.downloads.is_empty());
        fake.hold_download.store(false, SeqCst);
        pump(&mut rt, |s| s.downloads.is_empty());
        assert!(fake.downloads.load(SeqCst) > 0);
        // An album with nothing remote has no such button.
        let s = &rt.state;
        let local_only = s
            .albums
            .iter()
            .position(|a| !a.tracks.iter().any(|&t| s.is_remote(t)))
            .expect("a local album");
        rt.state.go(View::Album(local_only));
        settle(&mut rt);
        assert!(rt.find("album/download").is_none());
    }

    #[test]
    fn default_sort_albums_page_shows_remote_albums_and_pills() {
        use crate::state::{LibraryFilter, Sort};
        let (mut s, _fake, id, _root) = setup();
        synced(&mut s, &id);
        assert_eq!(s.sort, Sort::Folders, "the default sort");
        let reflux = album_index(&s, "Reflux");
        let card = format!("album-{}", s.albums[reflux].key);
        s.go(View::Albums);
        let mut rt = browser(s, (1120.0, 1800.0));
        settle(&mut rt);
        assert!(rt.find("albums/filter/all").is_some());
        assert!(rt.find(&card).is_some());
        assert!(rt.find(&format!("album/{reflux}/cloud")).is_some());
        tap(&mut rt, "albums/filter/local");
        assert_eq!(rt.state.library_filter, LibraryFilter::Local);
        assert!(rt.find(&card).is_none());
        tap(&mut rt, "albums/filter/all");
        rt.state.online = false;
        settle(&mut rt);
        assert!((opacity_of(&rt, &card) - 0.5).abs() < 0.01);
        tap(&mut rt, &card);
        assert_eq!(rt.state.view, View::Album(reflux));
    }

    #[test]
    fn mini_player_shows_chargement() {
        let (mut s, _fake, id, _root) = setup();
        synced(&mut s, &id);
        let t = index_of(&s, "Sel");
        s.player.current = Some(s.tracks[t].id.clone());
        let mut rt = browser(s, (390.0, 844.0));
        settle(&mut rt);
        assert!(rt.find("mini").is_some());
        assert!(!on_screen(&rt, "Chargement…"));
        rt.state.player.loading = true;
        settle(&mut rt);
        assert!(on_screen(&rt, "Chargement…"));
    }

    #[test]
    fn loading_shows_chargement() {
        let (mut rt, _id, _fake) = library_rt(View::Albums);
        let t = index_of(&rt.state, "Sel");
        rt.state.player.current = Some(rt.state.tracks[t].id.clone());
        rt.state.player.status = domain::entities::player_state::PlaybackStatus::Playing;
        settle(&mut rt);
        assert!(!on_screen(&rt, "Chargement…"));
        rt.state.player.loading = true;
        settle(&mut rt);
        assert!(on_screen(&rt, "Chargement…"));
    }

    #[test]
    fn offline_dims_remote_tiles() {
        let (mut rt, _id, _fake) = library_rt(View::Albums);
        let s = &rt.state;
        let (reflux, marees) = (album_index(s, "Reflux"), album_index(s, "Marées"));
        let (rk, mk) = (
            format!("album-{}", s.albums[reflux].key),
            format!("album-{}", s.albums[marees].key),
        );
        assert!((opacity_of(&rt, &rk) - 1.0).abs() < 0.01);
        rt.state.online = false;
        settle(&mut rt);
        assert!((opacity_of(&rt, &rk) - 0.5).abs() < 0.01);
        assert!((opacity_of(&rt, &mk) - 1.0).abs() < 0.01);
        rt.state.go(View::Album(marees));
        settle(&mut rt);
        assert!((opacity_of(&rt, &row_key(&rt.state, "Houle")) - 0.5).abs() < 0.01);
        assert!((opacity_of(&rt, &row_key(&rt.state, "Sel")) - 1.0).abs() < 0.01);
    }

    #[test]
    fn source_row_shows_count_and_age() {
        use infrastructure::persistence::catalog_store::Catalog;
        let (mut s, fake, id, _root) = setup();
        let tracks: Vec<RemoteTrack> = (0..12_430)
            .map(|i| {
                let mut t = fake.tracks_of("al1")[0].clone();
                t.r#ref = fake_ref(&id, &format!("x{i}"));
                t
            })
            .collect();
        let synced_at = crate::state::unix_now() - (2 * 3600 + 10 * 60);
        s.catalogs.insert(id.clone(), Catalog { synced_at, tracks });
        s.view = View::Settings;
        let mut rt = browser(s, (1120.0, 1800.0));
        settle(&mut rt);
        assert!(on_screen(&rt, "12 430 titres · il y a 2 h"));
        assert!(rt.find(&format!("sources/{id}/refresh")).is_some());
        assert!(on_screen(&rt, "Actualiser"));
        // A sync under way: the button says so and does not answer.
        rt.state.syncing.insert(id.clone());
        settle(&mut rt);
        assert!(on_screen(&rt, "Actualisation…"));
        tap(&mut rt, &format!("sources/{id}/refresh"));
        assert!(on_screen(&rt, "Actualisation…"));
    }

    #[test]
    fn age_is_rounded_down() {
        use crate::state::age_label;
        assert_eq!(age_label(59), "à l'instant");
        assert_eq!(age_label(60), "il y a 1 min");
        assert_eq!(age_label(3599), "il y a 59 min");
        assert_eq!(age_label(7800), "il y a 2 h");
        assert_eq!(age_label(86400 * 3 + 5), "il y a 3 j");
    }

    #[test]
    fn quality_selector_saves_the_format() {
        let (mut s, _fake, id, _root) = setup();
        s.view = View::Settings;
        s.open_source_form(Some(&id));
        let mut rt = browser(s, (1120.0, 2400.0));
        settle(&mut rt);
        for key in ["raw", "mp3-320", "mp3-192", "mp3-128"] {
            assert!(rt.find(&format!("source-form/quality/{key}")).is_some());
        }
        assert!(on_screen(&rt, "Qualité en streaming"));
        tap(&mut rt, "source-form/quality/mp3-192");
        tap(&mut rt, "sources/form/save");
        assert!(rt.state.source_form.is_none(), "saved");
        let format = |rt: &Runtime<App>| rt.state.sources.sources()[0].format.clone();
        assert_eq!(format(&rt).as_deref(), Some("mp3-192"));
        // Back to Origine.
        rt.state.open_source_form(Some(&id));
        settle(&mut rt);
        tap(&mut rt, "source-form/quality/raw");
        tap(&mut rt, "sources/form/save");
        assert_eq!(format(&rt), None);
    }

    #[test]
    fn changing_the_quality_empties_the_source_cache() {
        let (mut s, _fake, id, _root) = setup();
        let dir = crate::stream_cache_dir();
        std::fs::create_dir_all(&dir).unwrap();
        let key = infrastructure::remote::stream_cache::cache_key(&fake_ref(&id, "q1"));
        let (media, mark) = (
            dir.join(format!("{key}.mp3")),
            dir.join(format!("{key}.src")),
        );
        std::fs::write(&media, b"audio").unwrap();
        std::fs::write(&mark, id.0.to_string()).unwrap();
        // Saved again with the same quality: the cache stays.
        s.open_source_form(Some(&id));
        s.save_source();
        assert!(s.source_form.is_none());
        assert!(media.exists());
        // A new quality: the files in the old one go.
        s.open_source_form(Some(&id));
        s.set_form_quality("mp3-128");
        s.save_source();
        assert!(s.source_form.is_none());
        assert_eq!(s.sources.sources()[0].format.as_deref(), Some("mp3-128"));
        assert!(!media.exists());
        assert!(!mark.exists());
    }

    /// Release only (`cargo test --release -- --ignored`): about 330 ms in a
    /// debug build.
    #[test]
    #[ignore]
    fn merge_of_20k_remote_tracks_is_fast() {
        let (mut s, _fake, id, _root) = setup();
        let tracks: Vec<RemoteTrack> = (0..20_000)
            .map(|i| RemoteTrack {
                r#ref: fake_ref(&id, &format!("x{i}")),
                title: format!("Titre {i}"),
                artist: format!("Artiste {}", i / 200),
                album: format!("Album {}", i / 12),
                album_id: Some(format!("al{}", i / 12)),
                track_number: Some(i % 12 + 1),
                duration: Some(Duration::from_secs(200)),
                size: None,
                suffix: "mp3".into(),
                cover: Some(format!("al{}", i / 12)),
            })
            .collect();
        for i in 0..500 {
            s.book().index.insert(
                PathBuf::from(format!("/dl/{i}.mp3")),
                fake_ref(&id, &format!("x{}", i * 7)),
            );
        }
        s.catalogs.insert(
            id.clone(),
            infrastructure::persistence::catalog_store::Catalog {
                synced_at: 1,
                tracks,
            },
        );
        let local: Vec<Track> = s.tracks.clone();
        let start = Instant::now();
        s.set_library(local);
        let took = start.elapsed();
        assert_eq!(s.tracks.len(), 6 + 20_000 - 500);
        assert!(took < Duration::from_millis(200), "took {took:?}");
    }

    // ── Bandcamp purchases in the library ───────────────────────────────────

    /// A Bandcamp-like source: whole albums only, titles `"<key>#<n>"`, and a
    /// catalog the test sets.
    struct BandcampFake {
        catalog: std::sync::Mutex<Result<Vec<RemoteTrack>, SourceError>>,
    }

    impl MusicSourcePort for BandcampFake {
        fn ping(&self) -> Result<(), SourceError> {
            Ok(())
        }

        fn artists(&self) -> Result<Vec<RemoteArtist>, SourceError> {
            Ok(Vec::new())
        }

        fn artist_albums(&self, _: &RemoteRef) -> Result<Vec<RemoteAlbum>, SourceError> {
            Ok(Vec::new())
        }

        fn album_tracks(&self, _: &RemoteRef) -> Result<Vec<RemoteTrack>, SourceError> {
            Ok(Vec::new())
        }

        fn search(&self, _: &str) -> Result<SearchResults, SourceError> {
            Ok(SearchResults {
                artists: Vec::new(),
                albums: Vec::new(),
                tracks: Vec::new(),
            })
        }

        fn cover(&self, _: &str, _: u32) -> Result<Vec<u8>, SourceError> {
            Err(SourceError::NotFound)
        }

        fn download(
            &self,
            _: &RemoteRef,
            _: &mut dyn Write,
            _: &mut dyn FnMut(u64, Option<u64>) -> bool,
        ) -> Result<(), SourceError> {
            Err(SourceError::NotFound)
        }

        fn catalog(
            &self,
            _progress: &mut dyn FnMut(usize),
        ) -> Result<Vec<RemoteTrack>, SourceError> {
            self.catalog.lock().unwrap().clone()
        }

        fn whole_albums(&self) -> bool {
            true
        }
    }

    /// A title of the purchase `key`, as the Bandcamp client gives it.
    fn bc_track(id: &SourceId, key: &str, n: u32, title: &str, album: &str) -> RemoteTrack {
        RemoteTrack {
            r#ref: fake_ref(id, &format!("{key}#{n}")),
            title: title.into(),
            artist: "Lune Rousse".into(),
            album: album.into(),
            album_id: Some(key.into()),
            track_number: Some(n),
            duration: Some(Duration::from_secs(200)),
            size: None,
            suffix: "mp3".into(),
            cover: None,
        }
    }

    /// Brume (3 titles) and Givre (2 titles).
    fn bc_catalog(id: &SourceId) -> Vec<RemoteTrack> {
        vec![
            bc_track(id, "p1", 1, "Aube", "Brume"),
            bc_track(id, "p1", 2, "Rosée", "Brume"),
            bc_track(id, "p1", 3, "Bonus", "Brume"),
            bc_track(id, "p2", 1, "Gel", "Givre"),
            bc_track(id, "p2", 2, "Frimas", "Givre"),
        ]
    }

    /// An app with one stored Bandcamp source served by a fake.
    fn bandcamp_setup() -> (App, Arc<BandcampFake>, SourceId) {
        let mut s = app();
        let id = SourceId::new();
        s.sources
            .add(
                Source {
                    id: id.clone(),
                    kind: SourceKind::Bandcamp,
                    name: "Bandcamp".into(),
                    base_url: "https://bandcamp.com".into(),
                    user: String::new(),
                    format: Some("flac".into()),
                },
                "abc",
            )
            .unwrap();
        let fake = Arc::new(BandcampFake {
            catalog: std::sync::Mutex::new(Ok(bc_catalog(&id))),
        });
        s.set_client_override(fake.clone());
        (s, fake, id)
    }

    /// A Jamendo-like source: featured albums and, per album, its titles.
    struct DiscoveryFake {
        id: SourceId,
        artists_asked: AtomicBool,
        albums_asked: AtomicUsize,
    }

    impl MusicSourcePort for DiscoveryFake {
        fn ping(&self) -> Result<(), SourceError> {
            Ok(())
        }

        fn artists(&self) -> Result<Vec<RemoteArtist>, SourceError> {
            self.artists_asked.store(true, SeqCst);
            Ok(Vec::new())
        }

        fn artist_albums(&self, _: &RemoteRef) -> Result<Vec<RemoteAlbum>, SourceError> {
            Ok(Vec::new())
        }

        fn album_tracks(&self, album: &RemoteRef) -> Result<Vec<RemoteTrack>, SourceError> {
            self.albums_asked.fetch_add(1, SeqCst);
            Ok(vec![
                bc_track(&self.id, &album.item, 1, "Premier", "Aurore"),
                bc_track(&self.id, &album.item, 2, "Second", "Aurore"),
            ])
        }

        fn search(&self, _: &str) -> Result<SearchResults, SourceError> {
            Ok(SearchResults {
                artists: Vec::new(),
                albums: Vec::new(),
                tracks: Vec::new(),
            })
        }

        fn cover(&self, _: &str, _: u32) -> Result<Vec<u8>, SourceError> {
            Err(SourceError::NotFound)
        }

        fn download(
            &self,
            _: &RemoteRef,
            _: &mut dyn Write,
            _: &mut dyn FnMut(u64, Option<u64>) -> bool,
        ) -> Result<(), SourceError> {
            Err(SourceError::NotFound)
        }

        fn featured(&self) -> Result<Vec<RemoteAlbum>, SourceError> {
            Ok((1..=2).map(|n| disc_album(&self.id, &format!("al{n}"))).collect())
        }
    }

    fn disc_album(id: &SourceId, item: &str) -> RemoteAlbum {
        RemoteAlbum {
            r#ref: fake_ref(id, item),
            title: "Aurore".into(),
            artist: "Lune Rousse".into(),
            year: None,
            cover: None,
            track_count: 0,
        }
    }

    fn discovery_setup(kind: SourceKind) -> (App, Arc<DiscoveryFake>, SourceId) {
        let mut s = app();
        let id = SourceId::new();
        s.sources
            .add(
                Source {
                    id: id.clone(),
                    kind,
                    name: "Jamendo".into(),
                    base_url: "https://api.jamendo.com".into(),
                    user: String::new(),
                    format: Some("mp32".into()),
                },
                "cid",
            )
            .unwrap();
        let fake = Arc::new(DiscoveryFake {
            id: id.clone(),
            artists_asked: AtomicBool::new(false),
            albums_asked: AtomicUsize::new(0),
        });
        s.set_client_override(fake.clone());
        (s, fake, id)
    }

    #[test]
    fn jamendo_form_requires_client_id() {
        let mut s = app();
        s.open_source_form_kind(SourceKind::Jamendo);
        let f = s.source_form.as_ref().unwrap();
        assert_eq!(f.name.text, "Jamendo");
        assert_eq!(f.format, "mp32");
        s.save_source();
        assert!(s.source_form.is_some());
        assert!(s.sources.sources().is_empty());
        s.source_form.as_mut().unwrap().password = rune::TextEdit::new(" cid ").secure();
        s.set_form_format("flac");
        s.save_source();
        assert!(s.source_form.is_none());
        let src = s.sources.sources()[0].clone();
        assert_eq!(src.kind, SourceKind::Jamendo);
        assert_eq!(src.base_url, "https://api.jamendo.com");
        assert_eq!(src.format.as_deref(), Some("flac"));
        assert_eq!(s.sources.secret(&src.id).as_deref(), Some("cid"));
        // Editing with an empty field keeps the stored client id.
        s.open_source_form(Some(&src.id));
        s.save_source();
        assert!(s.source_form.is_none());
        assert_eq!(s.sources.secret(&src.id).as_deref(), Some("cid"));
    }

    #[test]
    fn archive_form_needs_no_secret() {
        let mut s = app();
        s.open_source_form_kind(SourceKind::InternetArchive);
        assert_eq!(s.source_form.as_ref().unwrap().format, "original");
        s.save_source();
        assert!(s.source_form.is_none(), "{:?}", s.source_form);
        let src = s.sources.sources()[0].clone();
        assert_eq!(src.kind, SourceKind::InternetArchive);
        assert_eq!(src.base_url, "https://archive.org");
        assert_eq!(src.format.as_deref(), Some("original"));
    }

    #[test]
    fn youtube_music_form_needs_only_a_name() {
        let mut s = app();
        s.open_source_form_kind(SourceKind::YouTubeMusic);
        s.save_source();
        assert!(s.source_form.is_none(), "{:?}", s.source_form);
        let src = s.sources.sources()[0].clone();
        assert_eq!(src.kind, SourceKind::YouTubeMusic);
        assert_eq!(src.name, "YouTube Music");
        assert_eq!(src.base_url, "https://music.youtube.com");
        assert_eq!(src.format, None);
        s.open_source_form(Some(&src.id));
        s.save_source();
        assert!(s.source_form.is_none(), "{:?}", s.source_form);
    }

    /// Same pages, with and without downloads.
    #[test]
    fn youtube_music_is_never_downloaded() {
        for (kind, offered) in [(SourceKind::Jamendo, true), (SourceKind::YouTubeMusic, false)] {
            let (mut s, _, id) = discovery_setup(kind);
            assert_eq!(s.can_download(&id), offered);
            s.go(View::Remote(id.clone()));
            wait_for(&mut s, |s| !s.remote.loading);
            let album = s.remote.albums[0].r#ref.clone();
            let button = format!("remote/download/album/{}", album.item);
            let mut rt = browser(s, (390.0, 844.0));
            settle(&mut rt);
            assert_eq!(rt.find(&button).is_some(), offered);
            rt.state.go(View::RemoteAlbum(id.clone(), album.clone()));
            wait_for(&mut rt.state, |s| !s.remote.loading);
            settle(&mut rt);
            assert!(rt.find(&format!("remote/play/album/{}", album.item)).is_some());
            assert_eq!(rt.find(&button).is_some(), offered);
            if !offered {
                let s = &mut rt.state;
                let tracks = s.remote.tracks.clone();
                s.download_tracks(id.clone(), tracks);
                s.download_album(id.clone(), album.clone());
                s.download_artist(id.clone(), album);
                assert!(s.queued_destinations().is_empty());
            }
        }
    }

    #[test]
    fn discovery_source_page_loads_featured() {
        let (mut s, fake, id) = discovery_setup(SourceKind::Jamendo);
        s.go(View::Remote(id));
        wait_for(&mut s, |s| !s.remote.loading);
        assert_eq!(s.remote.albums.len(), 2);
        assert!(s.remote.artists.is_empty());
        assert!(!fake.artists_asked.load(SeqCst));
    }

    #[test]
    fn discovery_sync_reads_saved_albums() {
        let (mut s, fake, id) = discovery_setup(SourceKind::Jamendo);
        // Nothing added: no request, no thread, an empty catalog.
        s.online = false;
        s.sync_catalog(&id);
        assert!(!s.syncing.contains(&id));
        assert!(s.catalogs[&id].tracks.is_empty());
        // No network was used: `online` is left as it was.
        assert!(!s.online);
        assert_eq!(fake.albums_asked.load(SeqCst), 0);
        s.saved_albums.insert(id.clone(), vec![disc_album(&id, "al1")]);
        synced(&mut s, &id);
        assert_eq!(fake.albums_asked.load(SeqCst), 1);
        assert_eq!(s.catalogs[&id].tracks.len(), 2);
        assert!(s.is_remote(index_of(&s, "Premier")));
    }

    #[test]
    fn deleting_discovery_source_forgets_saved_albums() {
        let (mut s, _fake, id) = discovery_setup(SourceKind::Jamendo);
        s.saved_albums.insert(id.clone(), vec![disc_album(&id, "al1")]);
        s.ask_delete_source(&id);
        assert!(s.sources.sources().is_empty());
        assert!(!s.saved_albums.contains_key(&id));
    }

    fn album_tracks_of(id: &SourceId, item: &str) -> Vec<RemoteTrack> {
        vec![
            bc_track(id, item, 1, "Premier", "Aurore"),
            bc_track(id, item, 2, "Second", "Aurore"),
        ]
    }

    fn queued() -> (Vec<domain::entities::track::TrackId>, Option<usize>) {
        let p = crate::state::services().player.lock().unwrap();
        (p.queue().tracks().to_vec(), p.queue().current_index())
    }

    #[test]
    fn play_remote_queues_unsaved_album() {
        let (mut s, _fake, id) = discovery_setup(SourceKind::Jamendo);
        let tracks = album_tracks_of(&id, "al1");
        s.play_remote(&tracks, 1);
        let ids: Vec<domain::entities::track::TrackId> = tracks.iter().map(|t| application::catalog::to_track(t).id).collect();
        let (queue, at) = queued();
        assert_eq!(queue, ids);
        assert_eq!(at, Some(1));
        // The player's repository finds them through this map.
        let known = crate::state::services().remote_tracks.read().unwrap();
        assert!(ids.iter().all(|id| known.contains_key(id)));
    }

    #[test]
    fn explored_album_is_shown_as_playing() {
        let (mut s, _fake, id) = discovery_setup(SourceKind::Jamendo);
        s.play_remote(&album_tracks_of(&id, "al1"), 0);
        // (The fake has no audio: the player may already have moved on.)
        let at = s.player.queue_index.unwrap();
        let now = s.now_track().expect("the playing title resolves");
        assert_eq!(Some(&now.id), s.player.current.as_ref());
        assert!(["Premier", "Second"].contains(&now.title.as_str()));
        assert_eq!(s.up_next_tracks().len(), s.player.queue.len() - at - 1);
        assert!(s.current().is_none());
        // The library rebuilds: the player still holds them.
        s.rebuild_library();
        assert!(s.now_track().is_some());
    }

    #[test]
    fn removed_album_keeps_playing_shown() {
        let (mut s, _fake, id) = discovery_setup(SourceKind::Jamendo);
        let album = disc_album(&id, "al1");
        let tracks = album_tracks_of(&id, "al1");
        s.toggle_saved_album(id.clone(), album.clone(), &tracks);
        s.play_remote(&tracks, 0);
        assert!(s.current().is_some());
        s.toggle_saved_album(id.clone(), album, &tracks);
        assert!(s.current().is_none());
        let at = s.player.queue_index.unwrap();
        assert!(s.now_track().is_some());
        assert_eq!(s.up_next_tracks().len(), s.player.queue.len() - at - 1);
    }

    #[test]
    fn manual_sync_does_not_linger_after_stale_result() {
        let (mut s, _fake, id) = discovery_setup(SourceKind::Jamendo);
        s.saved_albums.insert(id.clone(), vec![disc_album(&id, "al2")]);
        s.manual_sync.insert(id.clone());
        s.sync_catalog(&id);
        assert!(s.syncing.contains(&id));
        let album = disc_album(&id, "al1");
        s.toggle_saved_album(id.clone(), album, &album_tracks_of(&id, "al1"));
        s.catalogs_loading = true;
        // The re-sync waits for the launch reads: no entry is left behind.
        for _ in 0..50 {
            s.drain();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!s.syncing.contains(&id));
        assert!(!s.manual_sync.contains(&id));
    }

    #[test]
    fn play_remote_offline_toasts() {
        let (mut s, _fake, id) = discovery_setup(SourceKind::Jamendo);
        s.play_remote(&album_tracks_of(&id, "al1"), 0);
        let before = queued();
        s.online = false;
        s.play_remote(&album_tracks_of(&id, "al2"), 0);
        assert_eq!(queued(), before);
        assert_eq!(s.toasts.last().unwrap().text, "Hors connexion");
    }

    #[test]
    fn enqueue_remote_toasts_count() {
        let (mut s, _fake, id) = discovery_setup(SourceKind::Jamendo);
        s.enqueue_remote(&album_tracks_of(&id, "al1"));
        assert_eq!(s.toasts.last().unwrap().text, "2 titres ajoutés à la file");
    }

    #[test]
    fn save_album_adds_it_to_library() {
        let (mut s, _fake, id) = discovery_setup(SourceKind::Jamendo);
        let album = disc_album(&id, "al1");
        let tracks = album_tracks_of(&id, "al1");
        assert!(!s.is_saved_album(&id, &album.r#ref));
        s.toggle_saved_album(id.clone(), album.clone(), &tracks);
        assert!(s.is_saved_album(&id, &album.r#ref));
        assert_eq!(s.toasts.last().unwrap().text, "Ajouté à la bibliothèque");
        assert_eq!(album_titles(&s, "Aurore"), ["Premier", "Second"]);
        assert!(s.is_remote(index_of(&s, "Premier")));
        // Twice the same titles do not double.
        s.toggle_saved_album(id.clone(), album.clone(), &tracks);
        assert!(!s.is_saved_album(&id, &album.r#ref));
        assert_eq!(s.toasts.last().unwrap().text, "Retiré de la bibliothèque");
        assert!(s.albums.iter().all(|a| a.title != "Aurore"));
        assert!(s.catalogs[&id].tracks.is_empty());
    }

    #[test]
    fn toggle_waits_for_saved_albums_to_load() {
        let (mut s, _fake, id) = discovery_setup(SourceKind::Jamendo);
        let dir = s.config_dir.clone().unwrap();
        s.catalogs_loading = true;
        s.toggle_saved_album(id.clone(), disc_album(&id, "al1"), &album_tracks_of(&id, "al1"));
        assert!(s.saved_albums.is_empty());
        assert!(!s.catalogs.contains_key(&id));
        let store = infrastructure::persistence::saved_albums_store::SavedAlbumsStore::new(dir);
        assert!(store.load(&id).is_empty());
        assert_eq!(s.toasts.last().unwrap().text, "Bibliothèque en cours de chargement");
    }

    #[test]
    fn offline_tick_does_not_rewrite_empty_discovery_catalog() {
        let (mut s, _fake, id) = discovery_setup(SourceKind::Jamendo);
        s.online = false;
        s.sync_due_catalogs();
        assert!(s.catalogs[&id].tracks.is_empty());
        // A marker: a second pass that rewrote the catalog would reset it.
        s.catalogs.get_mut(&id).unwrap().synced_at = 7;
        s.sync_due_catalogs();
        s.sync_catalog(&id);
        assert_eq!(s.catalogs[&id].synced_at, 7);
        assert!(!s.online);
    }

    #[test]
    fn remote_page_load_brings_back_online() {
        let (mut s, _fake, id) = discovery_setup(SourceKind::Jamendo);
        s.online = false;
        s.go(View::Remote(id));
        wait_for(&mut s, |s| !s.remote.loading);
        assert!(s.online);
    }

    #[test]
    fn saved_album_survives_restart() {
        let (mut s, _fake, id) = discovery_setup(SourceKind::Jamendo);
        let dir = s.config_dir.clone().unwrap();
        let album = disc_album(&id, "al1");
        s.toggle_saved_album(id.clone(), album.clone(), &album_tracks_of(&id, "al1"));
        let store = infrastructure::persistence::saved_albums_store::SavedAlbumsStore::new(dir);
        assert_eq!(store.load(&id), vec![album]);
    }

    #[test]
    fn save_album_ignored_for_subsonic() {
        let (mut s, _fake, id) = discovery_setup(SourceKind::Subsonic);
        let album = disc_album(&id, "al1");
        s.toggle_saved_album(id.clone(), album.clone(), &album_tracks_of(&id, "al1"));
        assert!(!s.is_saved_album(&id, &album.r#ref));
        assert!(s.saved_albums.is_empty());
        assert!(s.toasts.is_empty());
    }

    #[test]
    fn add_during_sync_is_not_overwritten_by_it() {
        let (mut s, _fake, id) = discovery_setup(SourceKind::Jamendo);
        // The sync starts from one saved album; its result waits in the channel.
        s.saved_albums.insert(id.clone(), vec![disc_album(&id, "al0")]);
        s.sync_catalog(&id);
        assert!(s.syncing.contains(&id));
        let album = disc_album(&id, "al1");
        s.toggle_saved_album(id.clone(), album.clone(), &album_tracks_of(&id, "al1"));
        // The stale result arrives: dropped, and a new sync follows.
        wait_for(&mut s, |s| !s.syncing.contains(&id));
        assert!(s.is_saved_album(&id, &album.r#ref));
        let of_al1 = |s: &App| {
            s.catalogs[&id]
                .tracks
                .iter()
                .filter(|t| t.album_id.as_deref() == Some("al1"))
                .count()
        };
        assert_eq!(of_al1(&s), 2);
    }

    #[test]
    fn bandcamp_catalog_appears_in_albums() {
        let (mut s, _fake, id) = bandcamp_setup();
        synced(&mut s, &id);
        assert_eq!(s.catalogs[&id].tracks.len(), 5);
        let (brume, givre) = (album_index(&s, "Brume"), album_index(&s, "Givre"));
        assert_eq!(album_titles(&s, "Brume"), ["Aube", "Rosée", "Bonus"]);
        // Synced 2 h ago.
        s.catalogs.get_mut(&id).unwrap().synced_at -= 2 * 3600;
        s.go(View::Albums);
        let mut rt = browser(s, (1120.0, 1800.0));
        settle(&mut rt);
        for a in [brume, givre] {
            let card = format!("album-{}", rt.state.albums[a].key);
            assert!(rt.find(&card).is_some(), "{card}");
            assert!(rt.find(&format!("album/{a}/cloud")).is_some());
        }
        rt.state.view = View::Settings;
        settle(&mut rt);
        assert!(rt.find(&format!("sources/{id}/catalog")).is_some());
        let texts: Vec<String> = rt
            .elements()
            .into_iter()
            .filter(|e| !e.exiting)
            .filter_map(|e| e.text)
            .collect();
        assert!(
            texts.iter().any(|t| t == "5 titres · il y a 2 h"),
            "{texts:?}"
        );
        assert!(rt.find(&format!("sources/{id}/refresh")).is_some());
    }

    #[test]
    fn downloaded_bandcamp_album_is_listed_once() {
        let (mut s, _fake, id) = bandcamp_setup();
        let mut local: Vec<Track> = s.tracks.clone();
        for (n, title) in [(1, "Aube"), (2, "Rosée"), (3, "Bonus")] {
            let path = PathBuf::from(format!("/m/Hors ligne/Brume/{title}.mp3"));
            let mut t = Track::new(title, "Lune Rousse", "Brume", path.clone());
            t.track_number = Some(n);
            local.push(t);
            s.book()
                .index
                .insert(path, fake_ref(&id, &format!("p1#{n}")));
        }
        s.set_library(local);
        synced(&mut s, &id);
        let brumes = s.albums.iter().filter(|a| a.title == "Brume").count();
        assert_eq!(brumes, 1, "one tile");
        let brume = album_index(&s, "Brume");
        assert!(s.albums[brume].has_local);
        assert_eq!(album_titles(&s, "Brume"), ["Aube", "Rosée", "Bonus"]);
        assert!(s.albums[brume].tracks.iter().all(|&t| !s.is_remote(t)));
        // Givre, never downloaded, comes from the catalog.
        let givre = album_index(&s, "Givre");
        assert!(!s.albums[givre].has_local);
        s.go(View::Albums);
        let mut rt = browser(s, (1120.0, 1800.0));
        settle(&mut rt);
        assert!(rt.find(&format!("album/{brume}/cloud")).is_none());
        assert!(rt.find(&format!("album/{givre}/cloud")).is_some());
    }

    #[test]
    fn bandcamp_sync_failure_keeps_catalog_and_online() {
        let (mut s, fake, id) = bandcamp_setup();
        synced(&mut s, &id);
        let before = s.catalogs[&id].clone();
        assert!(s.online);
        *fake.catalog.lock().unwrap() = Err(SourceError::Plain(
            infrastructure::remote::bandcamp::AUTH.into(),
        ));
        s.refresh_catalog(&id);
        wait_for(&mut s, |s| !s.syncing.contains(&id));
        assert_eq!(s.catalogs[&id], before);
        assert!(s.online, "an expired session is not a lost network");
        assert!(
            s.toasts.iter().any(|t| t.text
                == "Actualisation impossible : Session Bandcamp expirée : reconnecte-toi"),
            "{:?}",
            s.toasts.iter().map(|t| &t.text).collect::<Vec<_>>()
        );
    }

    #[test]
    fn unavailable_title_does_not_go_offline() {
        let (mut s, _fake, _id) = bandcamp_setup();
        assert!(s.online);
        s.on_playback_error("Bonus : écoute indisponible".into());
        assert!(s.online);
        assert!(
            s.toasts
                .iter()
                .any(|t| t.text == "Bonus : écoute indisponible")
        );
    }

    #[test]
    fn bandcamp_relogin_reconnects_the_stream_cache() {
        let (mut s, _fake, old) = bandcamp_setup();
        s.sources.remove(&old).unwrap();
        let cache = &crate::state::services().stream_cache;
        s.open_source_form_kind(SourceKind::Bandcamp);
        s.set_bandcamp_cookie("identity=abc".into());
        s.save_source();
        assert!(s.source_form.is_none(), "{:?}", s.source_form);
        let id = s.sources.sources()[0].id.clone();
        assert!(cache.client(&id).is_some(), "connected once saved");
        assert!(s.syncing.contains(&id), "synced once saved");
        wait_for(&mut s, |s| !s.syncing.contains(&id));
        assert_eq!(s.catalogs[&id].tracks.len(), 5);

        // Signed in again with a new cookie.
        cache.remove_client(&id);
        s.open_source_form(Some(&id));
        s.set_bandcamp_cookie("identity=def".into());
        s.save_source();
        assert!(s.source_form.is_none(), "{:?}", s.source_form);
        assert_eq!(s.sources.secret(&id).as_deref(), Some("def"));
        assert!(cache.client(&id).is_some(), "connected again");
        assert!(s.syncing.contains(&id), "synced again");
        wait_for(&mut s, |s| !s.syncing.contains(&id));
        cache.remove_client(&id);
    }
}

// ── Album artist ─────────────────────────────────────────────────────────────

mod album_artist {
    use super::*;
    use std::path::Path;

    /// A silent WAV file carrying the given tags (RIFF INFO), when not empty.
    fn tagged_wav(path: &Path, title: &str, artist: &str, album: &str) {
        let rate: u32 = 8000;
        let data_len: u32 = rate * 2;
        let mut info = b"INFO".to_vec();
        for (id, value) in [(b"INAM", title), (b"IART", artist), (b"IPRD", album)] {
            if value.is_empty() {
                continue;
            }
            let mut v = value.as_bytes().to_vec();
            v.push(0);
            if v.len() % 2 == 1 {
                v.push(0);
            }
            info.extend_from_slice(id);
            info.extend_from_slice(&(v.len() as u32).to_le_bytes());
            info.extend_from_slice(&v);
        }
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data_len + 8 + info.len() as u32).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&(rate * 2).to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&data_len.to_le_bytes());
        b.resize(b.len() + data_len as usize, 0);
        b.extend_from_slice(b"LIST");
        b.extend_from_slice(&(info.len() as u32).to_le_bytes());
        b.extend_from_slice(&info);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b).unwrap();
    }

    /// An app whose library repository holds these files `(path, title,
    /// artist, album)`, scanned from a fresh folder.
    fn library_app(config: PathBuf, files: &[(&str, &str, &str, &str)]) -> App {
        init_services();
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let root = std::env::temp_dir().join(format!("lu-aa-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (path, title, artist, album) in files {
            tagged_wav(&root.join(path), title, artist, album);
        }
        crate::state::services()
            .library
            .scan_and_index(&root)
            .unwrap();
        let mut s = app_in(config);
        s.lib_root = root;
        reload(&mut s);
        s
    }

    /// The app's library, read again from the repository.
    fn reload(s: &mut App) {
        let tracks = crate::state::services().library.get_all_tracks().unwrap();
        s.set_library(tracks);
    }

    fn split_album() -> [(&'static str, &'static str, &'static str, &'static str); 3] {
        [
            ("Compil/1.wav", "Un", "Ada", "Compil"),
            ("Compil/2.wav", "Deux", "Bob", "Compil"),
            ("Compil/3.wav", "Trois", "Cléo", "Compil"),
        ]
    }

    fn album_index(s: &App, title: &str) -> usize {
        s.albums.iter().position(|a| a.title == title).unwrap()
    }

    #[test]
    fn assigning_an_artist_merges_a_split_album() {
        let mut s = library_app(config_dir(), &split_album());
        assert_eq!(s.albums.len(), 3);
        s.assign_album_artist(0, "Divers".into());
        assert_eq!(s.albums.len(), 1);
        assert_eq!(s.albums[0].tracks.len(), 3);
        assert_eq!(s.albums[0].artist, "Divers");
        assert_eq!(s.artists.len(), 1);
        assert_eq!(s.artists[0].name, "Divers");
        // The tracks keep their own artists.
        let mut artists: Vec<_> = s.tracks.iter().map(|t| t.artist.clone()).collect();
        artists.sort();
        assert_eq!(artists, ["Ada", "Bob", "Cléo"]);
    }

    #[test]
    fn assignment_covers_every_folder_of_the_album() {
        let config = config_dir();
        let files = [
            ("Live/CD1/a.wav", "A", "", "Live"),
            ("Live/CD1/b.wav", "B", "", "Live"),
            ("Live/CD2/c.wav", "C", "", "Live"),
        ];
        let mut s = library_app(config.clone(), &files);
        assert_eq!(s.albums.len(), 1);
        assert_eq!(s.albums[0].artist, "Unknown Artist");
        s.assign_album_artist(0, "Les Licornes".into());
        assert_eq!(s.albums.len(), 1);
        assert_eq!(s.albums[0].artist, "Les Licornes");
        assert_eq!(s.albums[0].tracks.len(), 3);
        assert_eq!(s.artists[0].name, "Les Licornes");
        // It survives a restart: a new app on the same configuration folder.
        let mut again = app_in(config);
        reload(&mut again);
        assert_eq!(again.albums.len(), 1);
        assert_eq!(again.albums[0].artist, "Les Licornes");
    }

    #[test]
    fn reset_restores_the_original_albums() {
        let config = config_dir();
        let mut s = library_app(config.clone(), &split_album());
        s.assign_album_artist(0, "Divers".into());
        assert_eq!(s.albums.len(), 1);
        s.clear_album_artist(0);
        assert_eq!(s.albums.len(), 3);
        let mut artists: Vec<_> = s.albums.iter().map(|a| a.artist.clone()).collect();
        artists.sort();
        assert_eq!(artists, ["Ada", "Bob", "Cléo"]);
        let mut again = app_in(config);
        reload(&mut again);
        assert_eq!(again.albums.len(), 3);

        // An untagged album gets its "Unknown Artist" back, not the chosen name.
        let files = [("Solo/a.wav", "A", "", "Solo")];
        let mut s = library_app(config_dir(), &files);
        s.assign_album_artist(0, "Moi".into());
        assert_eq!(s.albums[0].artist, "Moi");
        s.clear_album_artist(0);
        assert_eq!(s.albums[0].artist, "Unknown Artist");
        assert_eq!(s.tracks[0].artist, "Unknown Artist");
    }

    #[test]
    fn album_artist_sheet_picks_an_existing_artist() {
        let files = [
            ("Marées/1.wav", "Sel", "Nova Lune", "Marées"),
            ("Soleil/1.wav", "Sable", "Kaïo", "Soleil"),
        ];
        let mut s = library_app(config_dir(), &files);
        let marees = album_index(&s, "Marées");
        s.go(View::Album(marees));
        let mut rt = Runtime::new(s, crate::ui::view, (390.0, 844.0), Env::new(true, 1.0));
        rt.frame(0.0);
        tap(&mut rt, "album/artist");
        assert!(rt.find("album-artist/sheet").is_some());
        assert!(
            rt.find("album-artist/reset").is_none(),
            "nothing to reset yet"
        );
        tap(&mut rt, "album-artist/pick/0");
        assert!(rt.find("album-artist/sheet").is_none(), "the sheet closes");
        let s = &rt.state;
        let marees = album_index(s, "Marées");
        assert_eq!(s.albums[marees].artist, "Kaïo");
        assert_eq!(s.artists.len(), 1);
        // Still on the page of the reassigned album.
        assert_eq!(s.view, View::Album(marees));

        // Now there is something to reset.
        tap(&mut rt, "album/artist");
        assert!(rt.find("album-artist/reset").is_some());
        tap(&mut rt, "album-artist/reset");
        assert!(rt.find("album-artist/sheet").is_none());
        let s = &rt.state;
        let marees = album_index(s, "Marées");
        assert_eq!(s.albums[marees].artist, "Nova Lune");
        assert_eq!(s.view, View::Album(marees));
    }

    #[test]
    fn empty_artist_name_is_refused() {
        let config = config_dir();
        let mut s = library_app(config.clone(), &split_album());
        s.assign_album_artist(0, "   ".into());
        assert_eq!(s.albums.len(), 3);
        assert!(
            !config
                .join(crate::album_artists::ALBUM_ARTISTS_FILE)
                .exists()
        );

        // From the sheet: the field stays open and nothing changes.
        s.open_album_artist_sheet(0);
        s.save_album_artist_sheet();
        assert!(s.album_artist_sheet.is_some());
        assert_eq!(s.albums.len(), 3);
        s.album_artist_sheet.as_mut().unwrap().name = rune::TextEdit::new("Divers");
        s.save_album_artist_sheet();
        assert!(s.album_artist_sheet.is_none());
        assert_eq!(s.albums.len(), 1);
    }
}

// ── Cast between devices ─────────────────────────────────────────────────────

mod cast {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::mpsc::{Receiver, channel};
    use std::sync::{Arc, Mutex, RwLock};
    use std::time::{Duration, Instant};

    use application::cast::SwitchableAudio;
    use application::ports::audio_port::AudioPort;
    use application::ports::media_resolver_port::{MediaResolver, Resolved};
    use application::usecases::player_usecase::PlayerUseCase;
    use domain::entities::cast::{CAST_PROTO, CastDevice, DeviceKind};
    use domain::entities::player_state::PlaybackStatus;
    use domain::entities::source::{RemoteRef, SourceId};
    use domain::entities::track::Track;
    use domain::errors::DomainError;
    use domain::repositories::track_repository::TrackRepository;
    use infrastructure::cast::chromecast::fake::FakeChromecast;
    use infrastructure::cast::server::CoverFetch;
    use infrastructure::persistence::in_memory_repository::InMemoryTrackRepository;
    use infrastructure::remote::stream_cache::cache_key;

    use crate::cast::{
        CastContext, CastHub, CastOptions, RemoteCoverSource, StreamedLookup, skipped_message,
    };
    use crate::state::Msg;

    /// An output that plays nothing and remembers what it was asked.
    #[derive(Default)]
    struct FakeAudio {
        plays: Mutex<Vec<(PathBuf, Duration)>>,
        position: Mutex<Duration>,
        playing: AtomicBool,
        paused: AtomicBool,
        volume: Mutex<Option<f32>>,
    }

    impl FakeAudio {
        fn plays(&self) -> Vec<(PathBuf, Duration)> {
            self.plays.lock().unwrap().clone()
        }
    }

    impl AudioPort for FakeAudio {
        fn play(&self, path: &Path, start: Duration) -> Result<(), DomainError> {
            self.plays.lock().unwrap().push((path.to_path_buf(), start));
            *self.position.lock().unwrap() = start;
            self.playing.store(true, Ordering::SeqCst);
            self.paused.store(false, Ordering::SeqCst);
            Ok(())
        }
        fn pause(&self) -> Result<(), DomainError> {
            self.playing.store(false, Ordering::SeqCst);
            self.paused.store(true, Ordering::SeqCst);
            Ok(())
        }
        fn resume(&self) -> Result<(), DomainError> {
            self.playing.store(true, Ordering::SeqCst);
            self.paused.store(false, Ordering::SeqCst);
            Ok(())
        }
        fn stop(&self) -> Result<(), DomainError> {
            self.playing.store(false, Ordering::SeqCst);
            self.paused.store(false, Ordering::SeqCst);
            Ok(())
        }
        fn seek(&self, position: Duration) -> Result<(), DomainError> {
            *self.position.lock().unwrap() = position;
            Ok(())
        }
        fn set_volume(&self, volume: f32) -> Result<(), DomainError> {
            *self.volume.lock().unwrap() = Some(volume);
            Ok(())
        }
        fn position(&self) -> Duration {
            *self.position.lock().unwrap()
        }
        fn is_playing(&self) -> bool {
            self.playing.load(Ordering::SeqCst)
        }
        fn is_paused(&self) -> bool {
            self.paused.load(Ordering::SeqCst)
        }
        fn is_finished(&self) -> bool {
            false
        }
    }

    /// One device: its hub, player, outputs and message channel.
    struct Device {
        hub: CastHub,
        player: &'static Mutex<PlayerUseCase>,
        audio: Arc<SwitchableAudio>,
        local: Arc<FakeAudio>,
        rx: Receiver<Msg>,
        config: PathBuf,
    }

    impl Device {
        fn new(name: &str, tracks: Vec<Track>) -> Device {
            Device::new_in(super::config_dir(), name, tracks)
        }

        /// A device on this configuration folder (prepared by the caller).
        fn new_in(config: PathBuf, name: &str, tracks: Vec<Track>) -> Device {
            Device::with(config, name, tracks, Duration::from_secs(30))
        }

        /// A device that ends a reception after `idle` without news of the
        /// sender.
        fn with(config: PathBuf, name: &str, tracks: Vec<Track>, idle: Duration) -> Device {
            Device::build(
                config,
                name,
                tracks,
                idle,
                CastOptions::default().paused_limit,
            )
        }

        /// A device whose paused casts stop after `paused_limit`.
        fn with_limit(
            config: PathBuf,
            name: &str,
            tracks: Vec<Track>,
            paused_limit: Duration,
        ) -> Device {
            Device::build(config, name, tracks, Duration::from_secs(30), paused_limit)
        }

        /// A device whose player streams the servers' titles of `tracks`
        /// through `stream`.
        fn streaming(name: &str, tracks: Vec<Track>, stream: Arc<FakeStream>) -> Device {
            Device::build_with(
                super::config_dir(),
                name,
                tracks,
                Duration::from_secs(30),
                CastOptions::default().paused_limit,
                Some(stream),
            )
        }

        fn build(
            config: PathBuf,
            name: &str,
            tracks: Vec<Track>,
            idle: Duration,
            paused_limit: Duration,
        ) -> Device {
            Device::build_with(config, name, tracks, idle, paused_limit, None)
        }

        fn build_with(
            config: PathBuf,
            name: &str,
            tracks: Vec<Track>,
            idle: Duration,
            paused_limit: Duration,
            stream: Option<Arc<FakeStream>>,
        ) -> Device {
            std::fs::create_dir_all(&config).unwrap();
            let repo: Arc<RwLock<dyn TrackRepository>> =
                Arc::new(RwLock::new(InMemoryTrackRepository::new()));
            repo.write().unwrap().save_many(tracks).unwrap();
            let local = Arc::new(FakeAudio::default());
            let audio = Arc::new(SwitchableAudio::new(local.clone()));
            let mut use_case = PlayerUseCase::new(audio.clone(), repo.clone());
            if let Some(stream) = &stream {
                use_case.set_resolver(stream.clone());
            }
            let player: &'static Mutex<PlayerUseCase> = Box::leak(Box::new(Mutex::new(use_case)));
            let (tx, rx) = channel();
            let (streamed, remote_cover): (StreamedLookup, RemoteCoverSource) = match stream {
                Some(stream) => {
                    let covers = stream.clone();
                    (
                        Arc::new(move |path: &Path| stream.track_of(path)),
                        Arc::new(move |track: &Track| {
                            let (covers, track) = (covers.clone(), track.clone());
                            let fetch: CoverFetch = Arc::new(move || covers.cover(&track));
                            Some(fetch)
                        }),
                    )
                }
                None => (Arc::new(|_: &Path| None), Arc::new(|_: &Track| None)),
            };
            let ctx = CastContext {
                player,
                audio: audio.clone(),
                tracks: repo,
                cover: Arc::new(|_| None),
                growing: None,
                streamed,
                remote_cover,
            };
            let opts = CastOptions {
                discovery: false,
                host: Some("127.0.0.1".into()),
                idle,
                gone: idle,
                real_name: true,
                paused_limit,
            };
            let hub = CastHub::start_with(&config, name, tx, ctx, opts).expect("hub starts");
            Device {
                hub,
                player,
                audio,
                local,
                rx,
                config,
            }
        }

        /// How the others see this device (no mDNS in tests).
        fn device(&self) -> CastDevice {
            CastDevice {
                id: self.hub.id().to_string(),
                name: self.hub.name().to_string(),
                host: "127.0.0.1".into(),
                port: self.hub.port(),
                proto: CAST_PROTO,
                kind: DeviceKind::Unicorns,
            }
        }

        /// The next message matching `pick`, the others dropped.
        fn wait<T>(&self, mut pick: impl FnMut(Msg) -> Option<T>) -> T {
            let end = Instant::now() + Duration::from_secs(10);
            loop {
                let left = end.saturating_duration_since(Instant::now());
                let msg = self.rx.recv_timeout(left).expect("message in time");
                if let Some(v) = pick(msg) {
                    return v;
                }
            }
        }

        /// Whether a message matching `pick` comes within `time`.
        fn sees(&self, time: Duration, mut pick: impl FnMut(&Msg) -> bool) -> bool {
            let end = Instant::now() + time;
            while let Ok(msg) = self
                .rx
                .recv_timeout(end.saturating_duration_since(Instant::now()))
            {
                if pick(&msg) {
                    return true;
                }
            }
            false
        }

        fn started(&self) -> String {
            self.wait(|m| match m {
                Msg::CastStarted(name) => Some(name),
                Msg::CastFailed(e) => panic!("cast failed: {e}"),
                _ => None,
            })
        }

        /// Answers the next pairing request on this device.
        fn answer_pair(&self, accept: bool) -> String {
            self.wait(|m| match m {
                Msg::PairAsked { name, reply, .. } => {
                    reply.send(accept).unwrap();
                    Some(name)
                }
                _ => None,
            })
        }
    }

    fn until(what: &str, done: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < end, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn song(dir: &Path, title: &str, present: bool) -> Track {
        let path = dir.join(format!("{title}.wav"));
        if present {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(&path, b"RIFF0000WAVEfake audio").unwrap();
        }
        let mut t = Track::new(title, "Nova Lune", "Marées", path);
        t.duration = Some(Duration::from_secs(180));
        t
    }

    /// Sender `a` with the given tracks, receiver `b`, paired and casting.
    fn casting(tracks: Vec<Track>, start: Duration) -> (Device, Device) {
        casting_from(tracks, start, false)
    }

    /// `casting`, from a player that is paused if `paused`.
    fn casting_from(tracks: Vec<Track>, start: Duration, paused: bool) -> (Device, Device) {
        let a = Device::new("Pixel 8", tracks.clone());
        let b = Device::new("Salon", Vec::new());
        {
            let mut p = a.player.lock().unwrap();
            p.play_queue(tracks.iter().map(|t| t.id.clone()).collect(), 0)
                .unwrap();
            p.seek(start).unwrap();
            if paused {
                p.toggle_play_pause().unwrap();
            }
        }
        a.hub.cast_to(b.device());
        assert_eq!(b.answer_pair(true), "Pixel 8");
        assert_eq!(a.started(), "Salon");
        (a, b)
    }

    #[test]
    fn pairing_accepted_then_remembered() {
        let a = Device::new("Pixel 8", Vec::new());
        let b = Device::new("Salon", Vec::new());
        a.hub.cast_to(b.device());
        assert_eq!(
            a.wait(|m| match m {
                Msg::CastWaiting { name, .. } => Some(name),
                _ => None,
            }),
            "Salon"
        );
        assert_eq!(b.answer_pair(true), "Pixel 8");
        assert_eq!(a.started(), "Salon");
        assert!(a.config.join("cast-paired.json").exists());
        assert!(b.config.join("cast-trusted.json").exists());

        a.hub.cast_back();
        a.hub.cast_to(b.device());
        let mut waited = false;
        let name = a.wait(|m| match m {
            Msg::CastWaiting { .. } => {
                waited = true;
                None
            }
            Msg::CastStarted(name) => Some(name),
            Msg::CastFailed(e) => panic!("cast failed: {e}"),
            _ => None,
        });
        assert_eq!(name, "Salon");
        assert!(!waited, "a known device is not asked again");
        assert!(!b.sees(Duration::from_millis(300), |m| matches!(
            m,
            Msg::PairAsked { .. }
        )));
    }

    #[test]
    fn pairing_refused_reports_reason() {
        let a = Device::new("Pixel 8", Vec::new());
        let b = Device::new("Salon", Vec::new());
        a.hub.cast_to(b.device());
        b.answer_pair(false);
        let reason = a.wait(|m| match m {
            Msg::CastFailed(reason) => Some(reason),
            Msg::CastStarted(_) => panic!("a refused cast does not start"),
            _ => None,
        });
        assert!(reason.contains("Salon"), "readable reason: {reason}");
        assert!(!a.audio.is_remote());
        assert!(!a.config.join("cast-paired.json").exists());
    }

    #[test]
    fn cast_to_plays_on_receiver_at_same_position() {
        let dir = super::config_dir().join("music");
        let tracks = vec![song(&dir, "Sel", true)];
        let (a, b) = casting(tracks, Duration::from_secs(42));
        until("the receiver plays", || !b.local.plays().is_empty());
        let (path, start) = b.local.plays()[0].clone();
        assert!(start.abs_diff(Duration::from_secs(42)) <= Duration::from_secs(1));
        assert!(path.starts_with(b.config.join("cast-cache")));
        assert_eq!(std::fs::read(&path).unwrap(), b"RIFF0000WAVEfake audio");
        {
            let p = b.player.lock().unwrap();
            assert_eq!(p.external().map(|t| t.title.as_str()), Some("Sel"));
        }
        assert_eq!(
            b.wait(|m| match m {
                Msg::Receiving(name) => Some(name),
                _ => None,
            }),
            "Pixel 8"
        );
        assert!(a.audio.is_remote());
        assert!(a.local.is_paused(), "the local output is paused");
    }

    #[test]
    fn cast_right_after_restore_starts_at_the_restored_position() {
        let dir = super::config_dir().join("music");
        let tracks = vec![song(&dir, "Sel", true), song(&dir, "Phare", true)];
        let a = Device::new("Pixel 8", tracks.clone());
        let b = Device::new("Salon", Vec::new());
        {
            let ids: Vec<_> = tracks.iter().map(|t| t.id.clone()).collect();
            let saved = domain::entities::playback::SavedPlayback {
                tracks: ids.clone(),
                original: ids,
                index: Some(1),
                shuffle: false,
                repeat: domain::entities::player_state::RepeatMode::None,
                position_secs: 42.0,
                explored: Vec::new(),
            };
            a.player.lock().unwrap().restore(&saved, &|_| true);
        }
        a.hub.cast_to(b.device());
        assert_eq!(b.answer_pair(true), "Pixel 8");
        assert_eq!(a.started(), "Salon");
        until("the receiver loads it", || !b.local.plays().is_empty());
        let (_, start) = b.local.plays()[0].clone();
        assert!(
            start.abs_diff(Duration::from_secs(42)) <= Duration::from_secs(1),
            "starts at the restored position, not {start:?}"
        );
    }

    #[test]
    fn cast_back_resumes_locally() {
        let dir = super::config_dir().join("music");
        let tracks = vec![song(&dir, "Sel", true)];
        let (a, b) = casting(tracks.clone(), Duration::from_secs(42));
        until("the receiver plays", || !b.local.plays().is_empty());

        a.hub.cast_back();
        assert!(!a.audio.is_remote());
        let (path, start) = a.local.plays().last().cloned().unwrap();
        assert_eq!(path, tracks[0].path);
        assert!(start.abs_diff(Duration::from_secs(42)) <= Duration::from_millis(2500));
        assert!(a.local.is_playing());
        assert_eq!(
            a.player.lock().unwrap().get_state().status,
            PlaybackStatus::Playing
        );
        until("the receiver stops", || {
            b.player.lock().unwrap().external().is_none()
        });
    }

    #[test]
    fn cast_back_stays_paused_when_the_remote_was() {
        let dir = super::config_dir().join("music");
        let tracks = vec![song(&dir, "Sel", true)];
        let (a, b) = casting(tracks, Duration::from_secs(42));
        until("the receiver plays", || !b.local.plays().is_empty());
        a.player.lock().unwrap().toggle_play_pause().unwrap();
        until("the receiver pauses", || b.local.is_paused());

        a.hub.cast_back();
        assert!(!a.audio.is_remote());
        assert!(a.local.is_paused());
        assert_eq!(
            a.player.lock().unwrap().get_state().status,
            PlaybackStatus::Paused
        );
    }

    /// The streaming cache as the player and the cast see it: a server's
    /// title loads until `ready`, then its file is `<dir>/<cache key>.mp3`.
    struct FakeStream {
        dir: PathBuf,
        tracks: Vec<Track>,
        ready: AtomicBool,
        /// Covers asked for.
        covers: AtomicUsize,
        /// The source's verdict on the next title asked for: failed, with
        /// this message (once).
        fail: Mutex<Option<String>>,
    }

    impl FakeStream {
        fn new(dir: PathBuf, tracks: Vec<Track>) -> Arc<FakeStream> {
            Arc::new(FakeStream {
                dir,
                tracks,
                ready: AtomicBool::new(false),
                covers: AtomicUsize::new(0),
                fail: Mutex::new(None),
            })
        }

        /// The next title asked for failed (its download cut), with `message`.
        fn fail_next(&self, message: &str) {
            *self.fail.lock().unwrap() = Some(message.to_string());
        }

        fn file_of(&self, track: &Track) -> PathBuf {
            let key = cache_key(track.remote.as_ref().expect("a server's title"));
            self.dir.join(format!("{key}.mp3"))
        }

        /// The files are there: the titles play.
        fn set_ready(&self) {
            std::fs::create_dir_all(&self.dir).unwrap();
            for t in &self.tracks {
                std::fs::write(self.file_of(t), b"RIFF0000WAVEfake audio").unwrap();
            }
            self.ready.store(true, Ordering::SeqCst);
        }

        fn track_of(&self, path: &Path) -> Option<Track> {
            self.tracks
                .iter()
                .find(|t| self.file_of(t) == path)
                .cloned()
        }

        fn cover(&self, _: &Track) -> Option<Vec<u8>> {
            self.covers.fetch_add(1, Ordering::SeqCst);
            None
        }
    }

    impl MediaResolver for FakeStream {
        fn resolve(&self, track: &Track) -> Resolved {
            if track.remote.is_none() {
                return Resolved::Ready(track.path.clone());
            }
            if let Some(message) = self.fail.lock().unwrap().take() {
                return Resolved::Failed(message);
            }
            if self.ready.load(Ordering::SeqCst) {
                Resolved::Ready(self.file_of(track))
            } else {
                Resolved::Pending
            }
        }
        fn prefetch(&self, _: Option<&Track>) {}
    }

    /// A server's title (its path is not a file here).
    fn streamed_song(title: &str) -> Track {
        let mut t = Track::new(
            title,
            "Nova Lune",
            "Marées",
            PathBuf::from(format!("/serveur/{title}.mp3")),
        );
        t.remote = Some(RemoteRef {
            source: SourceId::new(),
            item: title.to_lowercase(),
        });
        t.duration = Some(Duration::from_secs(180));
        t
    }

    #[test]
    fn cast_while_a_streamed_track_loads_plays_it_on_the_device() {
        let houle = streamed_song("Houle");
        let stream = FakeStream::new(super::config_dir().join("stream"), vec![houle.clone()]);
        let a = Device::streaming("Pixel 8", vec![houle.clone()], stream.clone());
        let b = Device::new("Salon", Vec::new());
        a.player
            .lock()
            .unwrap()
            .play_queue(vec![houle.id.clone()], 0)
            .unwrap();
        assert!(a.player.lock().unwrap().get_state().loading);

        a.hub.cast_to(b.device());
        assert_eq!(b.answer_pair(true), "Pixel 8");
        assert_eq!(a.started(), "Salon");
        assert!(a.audio.is_remote());
        a.player.lock().unwrap().tick();
        std::thread::sleep(Duration::from_millis(300));
        assert!(b.local.plays().is_empty(), "nothing is sent while it loads");
        assert!(a.local.plays().is_empty(), "nor played here");

        stream.set_ready();
        a.player.lock().unwrap().tick();
        until("the receiver plays", || !b.local.plays().is_empty());
        let (path, _) = b.local.plays()[0].clone();
        assert_eq!(std::fs::read(&path).unwrap(), b"RIFF0000WAVEfake audio");
        assert_eq!(
            b.player.lock().unwrap().external().map(|t| t.title.clone()),
            Some("Houle".to_string())
        );
        assert!(a.local.plays().is_empty(), "never played here");
    }

    #[test]
    fn cast_back_resumes_a_streamed_track_here() {
        let houle = streamed_song("Houle");
        let stream = FakeStream::new(super::config_dir().join("stream"), vec![houle.clone()]);
        stream.set_ready();
        let a = Device::streaming("Pixel 8", vec![houle.clone()], stream.clone());
        let b = Device::new("Salon", Vec::new());
        {
            let mut p = a.player.lock().unwrap();
            p.play_queue(vec![houle.id.clone()], 0).unwrap();
            p.seek(Duration::from_secs(42)).unwrap();
        }
        a.hub.cast_to(b.device());
        assert_eq!(b.answer_pair(true), "Pixel 8");
        assert_eq!(a.started(), "Salon");
        until("the receiver plays", || !b.local.plays().is_empty());
        let (_, start) = b.local.plays()[0].clone();
        assert!(start.abs_diff(Duration::from_secs(42)) <= Duration::from_secs(1));
        a.player.lock().unwrap().toggle_play_pause().unwrap();
        until("the receiver pauses", || b.local.is_paused());
        let before = a.local.plays().len();

        a.hub.cast_back();
        assert!(!a.audio.is_remote());
        let plays = a.local.plays();
        assert_eq!(plays.len(), before + 1, "played again here");
        assert_eq!(plays[before].0, stream.file_of(&houle));
        assert!(
            a.local.position().abs_diff(Duration::from_secs(42)) <= Duration::from_millis(2500)
        );
        assert!(a.local.is_paused());
        assert_eq!(
            a.player.lock().unwrap().get_state().status,
            PlaybackStatus::Paused
        );
    }

    #[test]
    fn streamed_track_cut_during_the_cast_is_reported_as_here() {
        let dir = super::config_dir().join("music");
        let houle = streamed_song("Houle");
        let sel = song(&dir, "Sel", true);
        let stream = FakeStream::new(super::config_dir().join("stream"), vec![houle.clone()]);
        stream.set_ready();
        let a = Device::streaming("Pixel 8", vec![houle.clone(), sel.clone()], stream.clone());
        let b = Device::new("Salon", Vec::new());
        // The receiver cannot finish its download: the phone's file is cut.
        std::fs::write(b.config.join("cast-cache"), b"not a folder").unwrap();
        a.player
            .lock()
            .unwrap()
            .play_queue(vec![houle.id.clone(), sel.id.clone()], 0)
            .unwrap();
        a.hub.cast_to(b.device());
        b.answer_pair(true);
        assert_eq!(a.started(), "Salon");
        stream.fail_next("Houle : lecture impossible (réseau)");
        let reason = a.wait(|m| match m {
            Msg::CastStopped(reason) => Some(reason),
            _ => None,
        });
        assert_eq!(reason, "Diffusion sur Salon arrêtée");
        assert!(!a.audio.is_remote());
        let mut p = a.player.lock().unwrap();
        // The same message as here (the library goes offline with it).
        assert_eq!(
            p.take_error().as_deref(),
            Some("Houle : lecture impossible (réseau)")
        );
        // The queue moved on, paused.
        assert_eq!(p.current_track().map(|t| t.id), Some(sel.id.clone()));
        assert_eq!(p.get_state().status, PlaybackStatus::Paused);
    }

    #[test]
    fn missing_file_is_skipped_with_message() {
        let dir = super::config_dir().join("music");
        let tracks = vec![
            song(&dir, "Sel", true),
            song(&dir, "Phare", false),
            song(&dir, "Écume", true),
        ];
        let (a, b) = casting(tracks.clone(), Duration::ZERO);
        until("the receiver plays", || b.local.plays().len() == 1);

        a.player.lock().unwrap().skip_to_next().unwrap();
        assert_eq!(
            a.wait(|m| match m {
                Msg::CastSkipped(title) => Some(title),
                _ => None,
            }),
            "Phare"
        );
        assert_eq!(
            skipped_message("Phare"),
            "Phare n'est pas sur cet appareil : sauté"
        );
        // The next tick moves on to the following track.
        a.player.lock().unwrap().tick();
        until("the receiver plays the next one", || {
            b.local.plays().len() == 2
        });
        let p = b.player.lock().unwrap();
        assert_eq!(p.external().map(|t| t.title.as_str()), Some("Écume"));
        drop(p);
        assert_eq!(
            a.player.lock().unwrap().current_track().map(|t| t.id),
            Some(tracks[2].id.clone())
        );
    }

    #[test]
    fn cast_to_from_paused_player_stays_paused_on_receiver() {
        let dir = super::config_dir().join("music");
        let tracks = vec![song(&dir, "Sel", true)];
        let (_a, b) = casting_from(tracks, Duration::from_secs(42), true);
        until("the receiver loads the track", || {
            b.player.lock().unwrap().external().is_some()
        });
        let (_, start) = b.local.plays()[0].clone();
        assert!(start.abs_diff(Duration::from_secs(42)) <= Duration::from_secs(1));
        // Whatever the timing of the pause, it ends paused.
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(
            b.player.lock().unwrap().get_state().status,
            PlaybackStatus::Paused
        );
        assert!(b.local.is_paused());
    }

    #[test]
    fn recast_right_after_cast_back_keeps_playing() {
        let dir = super::config_dir().join("music");
        let tracks = vec![song(&dir, "Sel", true)];
        let (a, b) = casting(tracks, Duration::from_secs(10));
        until("the receiver plays", || b.local.plays().len() == 1);
        a.hub.cast_back();
        a.hub.cast_to(b.device());
        assert_eq!(a.started(), "Salon");
        until("the receiver plays again", || b.local.plays().len() == 2);
        std::thread::sleep(Duration::from_millis(500));
        assert!(
            b.player.lock().unwrap().external().is_some(),
            "the stop of the first cast does not end the second"
        );
    }

    #[test]
    fn controls_from_another_device_are_ignored() {
        use application::ports::cast_port::CastClientPort;
        use domain::entities::cast::{CastControl, ControlAction, PairRequest};
        use infrastructure::cast::client::{HttpCastClient, pair};

        let dir = super::config_dir().join("music");
        let tracks = vec![song(&dir, "Sel", true)];
        let (_a, b) = casting(tracks, Duration::ZERO);
        until("the receiver plays", || b.local.plays().len() == 1);
        // A third device, trusted too, tries to pause.
        let target = b.device();
        let asking = std::thread::spawn(move || {
            pair(
                &target,
                PairRequest {
                    id: "autre".into(),
                    name: "Tablette".into(),
                },
            )
        });
        assert_eq!(b.answer_pair(true), "Tablette");
        let token = asking.join().unwrap().unwrap();
        let other = HttpCastClient::new(&b.device(), token);
        other
            .control(&CastControl {
                action: ControlAction::Pause,
                value: None,
            })
            .unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(
            b.player.lock().unwrap().get_state().status,
            PlaybackStatus::Playing
        );
    }

    #[test]
    fn repeat_one_on_a_missing_file_stops_casting_once() {
        let dir = super::config_dir().join("music");
        let tracks = vec![song(&dir, "Sel", true), song(&dir, "Phare", false)];
        let (a, b) = casting(tracks, Duration::ZERO);
        until("the receiver plays", || b.local.plays().len() == 1);
        {
            let mut p = a.player.lock().unwrap();
            p.cycle_repeat(); // all
            p.cycle_repeat(); // one
            p.skip_to_next().unwrap();
        }
        for _ in 0..5 {
            a.player.lock().unwrap().tick();
        }
        let reason = a.wait(|m| match m {
            Msg::CastStopped(reason) => Some(reason),
            _ => None,
        });
        assert!(
            reason.ends_with("arrêtée : les titres à suivre ne sont pas sur cet appareil"),
            "{reason}"
        );
        until("back on this device", || !a.audio.is_remote());
        assert_eq!(
            a.player.lock().unwrap().get_state().status,
            PlaybackStatus::Paused
        );
        for _ in 0..5 {
            a.player.lock().unwrap().tick();
        }
        assert!(!a.sees(Duration::from_millis(300), |m| matches!(
            m,
            Msg::CastSkipped(_)
        )));
    }

    #[test]
    fn volume_set_while_cast_goes_to_the_receiver_then_here() {
        let dir = super::config_dir().join("music");
        let tracks = vec![song(&dir, "Sel", true)];
        let (a, b) = casting(tracks, Duration::ZERO);
        until("the receiver plays", || {
            b.player.lock().unwrap().external().is_some()
        });
        a.player.lock().unwrap().set_volume(0.4).unwrap();
        until("the receiver takes the volume", || {
            *b.local.volume.lock().unwrap() == Some(0.4)
        });
        assert_ne!(*a.local.volume.lock().unwrap(), Some(0.4));
        a.hub.cast_back();
        assert_eq!(
            *a.local.volume.lock().unwrap(),
            Some(0.4),
            "the local output plays at the volume chosen meanwhile"
        );
    }

    #[test]
    fn receiver_gets_its_own_track_back_paused_after_the_cast() {
        let dir = super::config_dir().join("music");
        let mine = song(&dir.join("salon"), "Houle", true);
        let tracks = vec![song(&dir, "Sel", true)];
        let a = Device::new("Pixel 8", tracks.clone());
        let b = Device::new("Salon", vec![mine.clone()]);
        {
            let mut p = b.player.lock().unwrap();
            p.play_queue(vec![mine.id.clone()], 0).unwrap();
            p.seek(Duration::from_secs(25)).unwrap();
        }
        a.player
            .lock()
            .unwrap()
            .play_queue(vec![tracks[0].id.clone()], 0)
            .unwrap();
        a.hub.cast_to(b.device());
        b.answer_pair(true);
        assert_eq!(a.started(), "Salon");
        until("the receiver plays the cast", || {
            b.player.lock().unwrap().external().is_some()
        });
        b.hub.stop_receiving();
        let p = b.player.lock().unwrap();
        assert_eq!(p.get_state().current_track_id.as_ref(), Some(&mine.id));
        assert_eq!(p.get_state().status, PlaybackStatus::Paused);
        drop(p);
        let (path, start) = b.local.plays().last().cloned().unwrap();
        assert_eq!(path, mine.path);
        assert_eq!(start, Duration::from_secs(25));
        assert!(b.local.is_paused());
    }

    #[test]
    fn leftover_downloads_are_removed_at_start() {
        let config = super::config_dir();
        let cache = config.join("cast-cache");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join("cast-1-0.mp3"), b"left by a crash").unwrap();
        let _d = Device::new_in(config, "Salon", Vec::new());
        assert!(!cache.join("cast-1-0.mp3").exists());
    }

    #[test]
    fn paused_reception_ends_when_the_sender_is_gone() {
        let dir = super::config_dir().join("music");
        let tracks = vec![song(&dir, "Sel", true)];
        let a = Device::new("Pixel 8", tracks.clone());
        let b = Device::with(
            super::config_dir(),
            "Salon",
            Vec::new(),
            Duration::from_secs(2),
        );
        {
            let mut p = a.player.lock().unwrap();
            p.play_queue(vec![tracks[0].id.clone()], 0).unwrap();
            p.toggle_play_pause().unwrap();
        }
        a.hub.cast_to(b.device());
        b.answer_pair(true);
        assert_eq!(a.started(), "Salon");
        until("the receiver holds the track, paused", || {
            let p = b.player.lock().unwrap();
            p.external().is_some() && p.get_state().status == PlaybackStatus::Paused
        });
        drop(a);
        b.wait(|m| matches!(m, Msg::ReceivingEnded).then_some(()));
        assert!(b.player.lock().unwrap().external().is_none());
    }

    #[test]
    fn playing_reception_ends_when_the_sender_is_gone() {
        // The sender's app was closed while the receiver was playing: the
        // receiver must not play on until the end of the track.
        let dir = super::config_dir().join("music");
        let tracks = vec![song(&dir, "Sel", true)];
        let a = Device::new("Pixel 8", tracks.clone());
        let b = Device::with(
            super::config_dir(),
            "Salon",
            Vec::new(),
            Duration::from_secs(2),
        );
        a.player
            .lock()
            .unwrap()
            .play_queue(vec![tracks[0].id.clone()], 0)
            .unwrap();
        a.hub.cast_to(b.device());
        b.answer_pair(true);
        assert_eq!(a.started(), "Salon");
        until("the receiver plays the track", || {
            let p = b.player.lock().unwrap();
            p.external().is_some() && p.get_state().status == PlaybackStatus::Playing
        });
        drop(a);
        b.wait(|m| matches!(m, Msg::ReceivingEnded).then_some(()));
        assert!(b.player.lock().unwrap().external().is_none());
    }

    #[test]
    fn this_device_chosen_during_pairing_cancels_the_cast() {
        let dir = super::config_dir().join("music");
        let tracks = vec![song(&dir, "Sel", true)];
        let a = Device::new("Pixel 8", tracks.clone());
        let b = Device::new("Salon", Vec::new());
        a.player
            .lock()
            .unwrap()
            .play_queue(vec![tracks[0].id.clone()], 0)
            .unwrap();
        a.hub.cast_to(b.device());
        a.wait(|m| matches!(m, Msg::CastWaiting { .. }).then_some(()));
        a.hub.cast_back();
        b.answer_pair(true);
        assert!(!a.sees(Duration::from_millis(1500), |m| matches!(
            m,
            Msg::CastStarted(_)
        )));
        assert!(!a.audio.is_remote());
        assert!(b.player.lock().unwrap().external().is_none());
        assert_eq!(
            a.player.lock().unwrap().get_state().status,
            PlaybackStatus::Playing
        );
    }

    #[test]
    fn switching_directly_to_another_device_plays_there() {
        let dir = super::config_dir().join("music");
        let tracks = vec![song(&dir, "Sel", true)];
        let (a, b) = casting(tracks, Duration::from_secs(10));
        until("the first receiver plays", || b.local.plays().len() == 1);
        let c = Device::new("Bureau", Vec::new());
        a.hub.cast_to(c.device());
        assert_eq!(c.answer_pair(true), "Pixel 8");
        assert_eq!(a.started(), "Bureau");
        until("the new receiver plays", || {
            c.player.lock().unwrap().external().is_some()
        });
        until("the first receiver stops", || {
            b.player.lock().unwrap().external().is_none()
        });
        assert_eq!(a.hub.casting_to().map(|d| d.name), Some("Bureau".into()));
    }

    /// The URL of the track `a` casts to `b`, as `b` reports it.
    fn cast_url(a: &Device, b: &Device) -> String {
        use application::ports::cast_port::CastClientPort;
        use infrastructure::cast::client::HttpCastClient;
        use infrastructure::persistence::cast_store::TrustStore;
        let paired = TrustStore::load(a.config.join("cast-paired.json"));
        let token = paired.get(b.hub.id()).expect("a is paired").token.clone();
        let status = HttpCastClient::new(&b.device(), token).status().unwrap();
        status.track_url.expect("b plays a's track")
    }

    #[test]
    fn receiver_stopping_brings_playback_back_paused() {
        let dir = super::config_dir().join("music");
        let tracks = vec![song(&dir, "Sel", true)];
        let (a, b) = casting(tracks.clone(), Duration::from_secs(10));
        until("the receiver plays", || b.local.plays().len() == 1);
        b.hub.stop_receiving();
        let reason = a.wait(|m| match m {
            Msg::CastStopped(reason) => Some(reason),
            _ => None,
        });
        assert_eq!(reason, "Salon a arrêté la lecture");
        assert!(!a.audio.is_remote());
        assert!(a.hub.casting_to().is_none());
        assert_eq!(
            a.player.lock().unwrap().get_state().status,
            PlaybackStatus::Paused
        );
        let (path, start) = a.local.plays().last().cloned().unwrap();
        assert_eq!(path, tracks[0].path);
        assert!(start >= Duration::from_secs(10));
        assert!(a.local.is_paused());
    }

    #[test]
    fn receiver_pause_and_resume_are_followed() {
        let dir = super::config_dir().join("music");
        let tracks = vec![song(&dir, "Sel", true)];
        let (a, b) = casting(tracks, Duration::from_secs(10));
        until("the receiver plays", || {
            b.player.lock().unwrap().get_state().status == PlaybackStatus::Playing
        });
        b.player.lock().unwrap().toggle_play_pause().unwrap();
        until("the sender shows the pause", || {
            a.player.lock().unwrap().get_state().status == PlaybackStatus::Paused
        });
        assert!(a.audio.is_remote(), "still cast");
        b.player.lock().unwrap().toggle_play_pause().unwrap();
        until("the sender shows the playback", || {
            a.player.lock().unwrap().get_state().status == PlaybackStatus::Playing
        });
        assert!(a.audio.is_remote());
        assert_eq!(
            b.player.lock().unwrap().get_state().status,
            PlaybackStatus::Playing,
            "following does not send the command back"
        );
    }

    #[test]
    fn receiver_failing_to_load_brings_playback_back() {
        let dir = super::config_dir().join("music");
        let tracks = vec![song(&dir, "Sel", true)];
        let a = Device::new("Pixel 8", tracks.clone());
        let b = Device::new("Salon", Vec::new());
        // The receiver cannot write the download.
        std::fs::write(b.config.join("cast-cache"), b"not a folder").unwrap();
        a.player
            .lock()
            .unwrap()
            .play_queue(vec![tracks[0].id.clone()], 0)
            .unwrap();
        a.hub.cast_to(b.device());
        b.answer_pair(true);
        assert_eq!(a.started(), "Salon");
        let reason = a.wait(|m| match m {
            Msg::CastStopped(reason) => Some(reason),
            _ => None,
        });
        assert_eq!(reason, "Salon n'a pas pu lire le morceau");
        assert!(!a.audio.is_remote());
        assert_eq!(
            a.player.lock().unwrap().get_state().status,
            PlaybackStatus::Paused
        );
    }

    #[test]
    fn taken_over_cast_stops_sharing_its_file() {
        let dir = super::config_dir().join("music");
        let tracks = vec![song(&dir, "Sel", true)];
        let (a, b) = casting(tracks.clone(), Duration::ZERO);
        until("the receiver plays", || b.local.plays().len() == 1);
        let url = cast_url(&a, &b);
        assert!(ureq::get(&url).call().is_ok(), "shared while cast");

        let c = Device::new("Tablette", tracks.clone());
        c.player
            .lock()
            .unwrap()
            .play_queue(vec![tracks[0].id.clone()], 0)
            .unwrap();
        c.hub.cast_to(b.device());
        assert_eq!(b.answer_pair(true), "Tablette");
        assert_eq!(c.started(), "Salon");
        assert_eq!(
            a.wait(|m| match m {
                Msg::CastTakenOver(name) => Some(name),
                _ => None,
            }),
            "Salon"
        );
        assert!(
            matches!(ureq::get(&url).call(), Err(ureq::Error::Status(404, _))),
            "no longer shared"
        );
    }

    // ── Interface ─────────────────────────────────────────────────────────────

    #[test]
    fn trusted_devices_can_be_removed() {
        use infrastructure::persistence::cast_store::TrustStore;
        let config = super::config_dir();
        let trusted = config.join("cast-trusted.json");
        let mut t = TrustStore::load(trusted.clone());
        t.insert("pixel".into(), "Pixel 8".into(), "jeton-a".into());
        t.insert("tablette".into(), "Tablette".into(), "jeton-b".into());
        t.save().unwrap();
        let d = Device::new_in(config, "Salon", Vec::new());

        let mut rt = super::runtime((1200.0, 1800.0));
        rt.state.view = crate::state::View::Settings;
        rt.state.cast = Some(d.hub);
        rt.invalidate();
        rt.frame(0.0);
        assert!(rt.find("settings/trusted/pixel/remove").is_some());
        super::tap(&mut rt, "settings/trusted/tablette/remove");

        let ids: Vec<_> = rt
            .state
            .trusted_devices()
            .into_iter()
            .map(|d| d.id)
            .collect();
        assert_eq!(ids, ["pixel"]);
        let saved: Vec<_> = TrustStore::load(trusted)
            .list()
            .into_iter()
            .map(|d| d.id)
            .collect();
        assert_eq!(saved, ["pixel"], "the removal is saved");
        assert!(rt.find("settings/trusted/tablette/remove").is_none());
        assert!(rt.find("settings/trusted/pixel/remove").is_some());
    }

    /// A receiver that accepts nothing: only the media routes are used.
    struct NoReceiver;

    impl application::ports::cast_port::CastReceiverPort for NoReceiver {
        fn pair(
            &self,
            _: domain::entities::cast::PairRequest,
        ) -> Result<domain::entities::cast::PairReply, String> {
            Err("no".into())
        }
        fn authorized(&self, _: &str) -> bool {
            false
        }
        fn cast(&self, _: domain::entities::cast::CastMedia) -> Result<(), String> {
            Err("no".into())
        }
        fn control(&self, _: domain::entities::cast::CastControl) {}
        fn status(&self) -> domain::entities::cast::CastStatus {
            unreachable!()
        }
    }

    #[test]
    fn cover_is_shared_and_removed() {
        use application::cast::MediaPublisher;
        use infrastructure::cast::server::{CastServer, MediaShare};

        let media = MediaShare::new();
        let server = CastServer::start(Arc::new(NoReceiver), media.clone()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let audio = dir.path().join("a.mp3");
        std::fs::write(&audio, b"AUDIO").unwrap();
        let covers = dir.path().join("covers");
        let publisher = crate::cast::SharePublisher::new(
            media,
            "127.0.0.1".into(),
            server.port(),
            Arc::new(|_| Some(b"\xFF\xD8IMG".to_vec())),
            covers.clone(),
        );
        let (url, cover) = publisher.publish(&audio).expect("published");
        assert!(url.contains("/media/"));
        let cover = cover.expect("cover url");
        let r = ureq::get(&cover).call().unwrap();
        assert_eq!(r.header("Content-Type"), Some("image/jpeg"));
        let mut body = Vec::new();
        std::io::Read::read_to_end(&mut r.into_reader(), &mut body).unwrap();
        assert_eq!(body, b"\xFF\xD8IMG");
        assert_eq!(std::fs::read_dir(&covers).unwrap().count(), 1);
        publisher.clear();
        assert!(matches!(
            ureq::get(&cover).call(),
            Err(ureq::Error::Status(404, _))
        ));
        assert_eq!(std::fs::read_dir(&covers).unwrap().count(), 0);

        // No picture: no cover URL.
        let none = crate::cast::SharePublisher::new(
            MediaShare::new(),
            "127.0.0.1".into(),
            server.port(),
            Arc::new(|_| None),
            covers,
        );
        assert_eq!(none.publish(&audio).expect("published").1, None);
        // Bytes that are not an image: no cover either.
        let junk = crate::cast::SharePublisher::new(
            MediaShare::new(),
            "127.0.0.1".into(),
            server.port(),
            Arc::new(|_| Some(b"IMG".to_vec())),
            dir.path().join("junk"),
        );
        assert_eq!(junk.publish(&audio).expect("published").1, None);
    }

    #[test]
    fn streamed_track_is_published_with_a_lazy_cover() {
        use application::cast::MediaPublisher;
        use infrastructure::cast::server::{CastServer, MediaShare};

        let media = MediaShare::new();
        let server = CastServer::start(Arc::new(NoReceiver), media.clone()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("0123456789abcdef.mp3");
        std::fs::write(&file, b"AUDIO").unwrap();
        let covers = dir.path().join("covers");
        let houle = streamed_song("Houle");
        let asked = Arc::new(AtomicUsize::new(0));
        let publisher = crate::cast::SharePublisher::new(
            media,
            "127.0.0.1".into(),
            server.port(),
            Arc::new(|_| panic!("a server's title has no embedded picture here")),
            covers.clone(),
        )
        .streaming(
            {
                let (file, houle) = (file.clone(), houle.clone());
                Arc::new(move |p: &Path| (p == file).then(|| houle.clone()))
            },
            {
                let asked = asked.clone();
                Arc::new(move |t: &Track| {
                    assert_eq!(t.title, "Houle");
                    let asked = asked.clone();
                    let fetch: CoverFetch = Arc::new(move || {
                        asked.fetch_add(1, Ordering::SeqCst);
                        Some(b"\x89PNG\r\n\x1a\nIMG".to_vec())
                    });
                    Some(fetch)
                })
            },
        );
        let (_, cover) = publisher.publish(&file).expect("published");
        let cover = cover.expect("cover url");
        assert_eq!(asked.load(Ordering::SeqCst), 0, "fetched only when asked");
        let r = ureq::get(&cover).call().unwrap();
        assert_eq!(r.header("Content-Type"), Some("image/png"));
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        assert!(!covers.exists(), "no cover file written");
    }

    #[test]
    fn streamed_track_without_a_known_cover_has_no_cover_url() {
        use application::cast::MediaPublisher;
        use infrastructure::cast::server::{CastServer, MediaShare};

        let media = MediaShare::new();
        let server = CastServer::start(Arc::new(NoReceiver), media.clone()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("0123456789abcdef.mp3");
        std::fs::write(&file, b"AUDIO").unwrap();
        let houle = streamed_song("Houle");
        let publisher = crate::cast::SharePublisher::new(
            media,
            "127.0.0.1".into(),
            server.port(),
            Arc::new(|_| None),
            dir.path().join("covers"),
        )
        .streaming(
            {
                let file = file.clone();
                Arc::new(move |p: &Path| (p == file).then(|| houle.clone()))
            },
            // Neither the session nor the server knows a cover for it.
            Arc::new(|_: &Track| None),
        );
        let (_, cover) = publisher.publish(&file).expect("published");
        assert_eq!(cover, None);
    }

    // ── Chromecast ──────────────────────────────────────────────────────────

    /// A track whose file (`<title>.<ext>`) exists.
    fn file_song(dir: &Path, title: &str, ext: &str) -> Track {
        let path = dir.join(format!("{title}.{ext}"));
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(&path, b"fake audio").unwrap();
        let mut t = Track::new(title, "Nova Lune", "Marées", path);
        t.duration = Some(Duration::from_secs(180));
        t
    }

    /// Sender `a` playing `tracks` (paused if `paused`), casting to `fake`.
    fn casting_chromecast_with(
        a: Device,
        fake: &FakeChromecast,
        tracks: &[Track],
        paused: bool,
    ) -> Device {
        {
            let mut p = a.player.lock().unwrap();
            p.play_queue(tracks.iter().map(|t| t.id.clone()).collect(), 0)
                .unwrap();
            if paused {
                p.toggle_play_pause().unwrap();
            }
        }
        a.hub.cast_to(fake.device());
        assert_eq!(a.started(), "Faux Chromecast");
        a
    }

    fn casting_chromecast(fake: &FakeChromecast, tracks: &[Track]) -> Device {
        let a = Device::new("Pixel 8", tracks.to_vec());
        casting_chromecast_with(a, fake, tracks, false)
    }

    /// The LOAD requests the fake received.
    fn loads(fake: &FakeChromecast) -> Vec<serde_json::Value> {
        fake.received()
            .into_iter()
            .filter(|v| v["type"] == "LOAD")
            .collect()
    }

    fn toast(a: &Device) -> String {
        a.wait(|m| match m {
            Msg::CastToast(text) => Some(text),
            _ => None,
        })
    }

    #[test]
    fn casting_to_a_chromecast_loads_the_current_track() {
        let fake = FakeChromecast::start();
        let dir = super::config_dir().join("music");
        let tracks = vec![file_song(&dir, "Sel", "mp3")];
        let a = Device::new("Pixel 8", tracks.clone());
        a.player
            .lock()
            .unwrap()
            .play_queue(vec![tracks[0].id.clone()], 0)
            .unwrap();
        a.hub.cast_to(fake.device());
        let mut waited = false;
        let name = a.wait(|m| match m {
            Msg::CastWaiting { .. } => {
                waited = true;
                None
            }
            Msg::CastStarted(name) => Some(name),
            Msg::CastFailed(e) => panic!("cast failed: {e}"),
            _ => None,
        });
        assert_eq!(name, "Faux Chromecast");
        assert!(!waited, "no pairing with a Chromecast");
        let loads = loads(&fake);
        assert_eq!(loads.len(), 1);
        assert!(
            loads[0].to_string().contains("\"title\":\"Sel\""),
            "the title goes with the LOAD: {}",
            loads[0]
        );
        assert!(a.audio.is_remote());
        assert!(!a.config.join("cast-paired.json").exists());
        assert_eq!(
            a.hub.casting_to().map(|d| d.name),
            Some("Faux Chromecast".into())
        );
    }

    #[test]
    fn queue_advances_on_the_chromecast_without_reloading() {
        let fake = FakeChromecast::start();
        let dir = super::config_dir().join("music");
        let tracks = vec![file_song(&dir, "A", "mp3"), file_song(&dir, "B", "mp3")];
        let a = casting_chromecast(&fake, &tracks);
        until("the fake has both tracks queued", || {
            fake.queue().len() == 2
        });
        let urls: Vec<String> = fake.queue().into_iter().map(|(_, u)| u).collect();
        assert_ne!(urls[0], urls[1]);

        fake.advance();
        until("the player moves to B", || {
            let mut p = a.player.lock().unwrap();
            p.tick();
            p.current_track().map(|t| t.id) == Some(tracks[1].id.clone())
        });
        assert_eq!(loads(&fake).len(), 1, "B is not loaded again");
        assert_eq!(
            a.player.lock().unwrap().get_state().status,
            PlaybackStatus::Playing
        );
    }

    #[test]
    fn unsupported_track_is_skipped_with_message() {
        let fake = FakeChromecast::start();
        let dir = super::config_dir().join("music");
        let tracks = vec![file_song(&dir, "A", "wma"), file_song(&dir, "B", "mp3")];
        let a = Device::new("Pixel 8", tracks.clone());
        a.player
            .lock()
            .unwrap()
            .play_queue(tracks.iter().map(|t| t.id.clone()).collect(), 0)
            .unwrap();
        a.hub.cast_to(fake.device());
        // A, the current track, is skipped as the cast starts.
        let mut toasts = Vec::new();
        a.wait(|m| match m {
            Msg::CastToast(text) => {
                toasts.push(text);
                None
            }
            Msg::CastStarted(_) => Some(()),
            Msg::CastFailed(e) => panic!("cast failed: {e}"),
            _ => None,
        });
        assert_eq!(toasts, ["A : format non lu par Faux Chromecast : sauté"]);
        until("B is loaded", || {
            a.player.lock().unwrap().tick();
            loads(&fake).len() == 1
        });
        assert!(loads(&fake)[0].to_string().contains("\"title\":\"B\""));
        assert_eq!(
            a.player.lock().unwrap().current_track().map(|t| t.id),
            Some(tracks[1].id.clone())
        );
    }

    #[test]
    fn streamed_track_cut_on_a_chromecast_is_reported_as_here() {
        let fake = FakeChromecast::start();
        let dir = super::config_dir().join("music");
        let houle = streamed_song("Houle");
        let b = file_song(&dir, "B", "mp3");
        let stream = FakeStream::new(super::config_dir().join("stream"), vec![houle.clone()]);
        stream.set_ready();
        let tracks = vec![houle.clone(), b.clone()];
        let a = Device::streaming("Pixel 8", tracks.clone(), stream.clone());
        let a = casting_chromecast_with(a, &fake, &tracks, false);
        assert_eq!(loads(&fake).len(), 1);
        // The download fails: the server cuts the response, the Chromecast
        // reports an error.
        stream.fail_next("Houle : lecture impossible (réseau)");
        fake.set_player_state("IDLE", Some("ERROR"));
        let toasts = Mutex::new(Vec::new());
        let collect = || {
            while let Ok(m) = a.rx.try_recv() {
                if let Msg::CastToast(text) = m {
                    toasts.lock().unwrap().push(text);
                }
            }
        };
        until("the player moves to B", || {
            collect();
            let mut p = a.player.lock().unwrap();
            p.tick();
            p.current_track().map(|t| t.id) == Some(b.id.clone())
        });
        // The same message as here, not a refusal by the device.
        assert_eq!(
            a.player.lock().unwrap().take_error().as_deref(),
            Some("Houle : lecture impossible (réseau)")
        );
        std::thread::sleep(Duration::from_millis(300));
        collect();
        let toasts = toasts.into_inner().unwrap();
        assert!(toasts.is_empty(), "{toasts:?}");
        assert!(a.audio.is_remote(), "the cast goes on");
    }

    #[test]
    fn three_refusals_stop_the_cast() {
        let fake = FakeChromecast::start();
        let dir = super::config_dir().join("music");
        let tracks: Vec<Track> = ["A", "B", "C", "D"]
            .iter()
            .map(|t| file_song(&dir, t, "mp3"))
            .collect();
        let a = casting_chromecast(&fake, &tracks);
        for n in 1..=3 {
            until("the next track is loaded", || {
                a.player.lock().unwrap().tick();
                loads(&fake).len() == n
            });
            fake.set_player_state("IDLE", Some("ERROR"));
            if n == 1 {
                assert_eq!(toast(&a), "A : format non lu par Faux Chromecast : sauté");
            }
        }
        let reason = a.wait(|m| match m {
            Msg::CastStopped(reason) => Some(reason),
            _ => None,
        });
        assert_eq!(
            reason,
            "Diffusion sur Faux Chromecast arrêtée : trois morceaux refusés"
        );
        assert!(!a.audio.is_remote());
        assert!(a.hub.casting_to().is_none());
    }

    /// The reason the cast stops, the player ticking meanwhile.
    fn stopped_while_ticking(a: &Device) -> String {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            assert!(Instant::now() < end, "timed out");
            a.player.lock().unwrap().tick();
            match a.rx.recv_timeout(Duration::from_millis(20)) {
                Ok(Msg::CastStopped(reason)) => return reason,
                Ok(Msg::CastFailed(e)) => panic!("cast failed: {e}"),
                _ => {}
            }
        }
    }

    #[test]
    fn track_refused_at_load_is_skipped_with_message() {
        let fake = FakeChromecast::start();
        let dir = super::config_dir().join("music");
        let tracks = vec![file_song(&dir, "A", "m4a"), file_song(&dir, "B", "mp3")];
        let a = Device::new("Pixel 8", tracks.clone());
        a.player
            .lock()
            .unwrap()
            .play_queue(tracks.iter().map(|t| t.id.clone()).collect(), 0)
            .unwrap();
        // A (ALAC, say): the Chromecast answers its LOAD with LOAD_FAILED.
        fake.fail_load(true);
        a.hub.cast_to(fake.device());
        let mut toasts = Vec::new();
        a.wait(|m| match m {
            Msg::CastToast(text) => {
                toasts.push(text);
                None
            }
            Msg::CastStarted(_) => Some(()),
            Msg::CastFailed(e) => panic!("cast failed: {e}"),
            _ => None,
        });
        assert_eq!(toasts, ["A : format non lu par Faux Chromecast : sauté"]);
        fake.fail_load(false);
        until("B is loaded", || {
            a.player.lock().unwrap().tick();
            loads(&fake)
                .last()
                .is_some_and(|l| l.to_string().contains("\"title\":\"B\""))
        });
        assert_eq!(
            a.player.lock().unwrap().current_track().map(|t| t.id),
            Some(tracks[1].id.clone())
        );
        assert!(a.audio.is_remote());
    }

    #[test]
    fn three_refusals_at_load_stop_the_cast() {
        let fake = FakeChromecast::start();
        let dir = super::config_dir().join("music");
        let tracks: Vec<Track> = ["A", "B", "C", "D"]
            .iter()
            .map(|t| file_song(&dir, t, "mp3"))
            .collect();
        fake.fail_load(true);
        let a = Device::new("Pixel 8", tracks.clone());
        a.player
            .lock()
            .unwrap()
            .play_queue(tracks.iter().map(|t| t.id.clone()).collect(), 0)
            .unwrap();
        a.hub.cast_to(fake.device());
        let reason = stopped_while_ticking(&a);
        assert_eq!(
            reason,
            "Diffusion sur Faux Chromecast arrêtée : trois morceaux refusés"
        );
        until("back on this device", || !a.audio.is_remote());
        assert!(a.hub.casting_to().is_none());
    }

    #[test]
    fn loop_of_unplayable_formats_says_so() {
        let fake = FakeChromecast::start();
        let dir = super::config_dir().join("music");
        let tracks = vec![file_song(&dir, "A", "wma"), file_song(&dir, "B", "wma")];
        let a = Device::new("Pixel 8", tracks.clone());
        {
            let mut p = a.player.lock().unwrap();
            p.cycle_repeat(); // all
            p.play_queue(tracks.iter().map(|t| t.id.clone()).collect(), 0)
                .unwrap();
        }
        a.hub.cast_to(fake.device());
        let reason = stopped_while_ticking(&a);
        assert_eq!(
            reason,
            "Diffusion sur Faux Chromecast arrêtée : les titres à suivre ne sont pas lisibles par cet appareil"
        );
    }

    #[test]
    fn paused_cast_stops_after_the_limit() {
        let fake = FakeChromecast::start();
        let dir = super::config_dir().join("music");
        let tracks = vec![file_song(&dir, "Sel", "mp3")];
        let a = Device::with_limit(
            super::config_dir(),
            "Pixel 8",
            tracks.clone(),
            Duration::from_secs(2),
        );
        let started = Instant::now();
        let a = casting_chromecast_with(a, &fake, &tracks, true);
        let reason = a.wait(|m| match m {
            Msg::CastStopped(reason) => Some(reason),
            _ => None,
        });
        assert!(started.elapsed() >= Duration::from_secs(2));
        assert_eq!(reason, "Diffusion arrêtée après 15 minutes de pause");
        assert!(!a.audio.is_remote());
        assert!(a.hub.casting_to().is_none());
        assert_eq!(
            a.player.lock().unwrap().get_state().status,
            PlaybackStatus::Paused
        );
        until("the Chromecast stops", || {
            fake.received().iter().any(|v| v["type"] == "STOP")
        });
    }

    #[test]
    fn playing_cast_is_not_stopped_by_the_pause_limit() {
        let fake = FakeChromecast::start();
        let dir = super::config_dir().join("music");
        let tracks = vec![file_song(&dir, "Sel", "mp3")];
        let a = Device::with_limit(
            super::config_dir(),
            "Pixel 8",
            tracks.clone(),
            Duration::from_secs(1),
        );
        let a = casting_chromecast_with(a, &fake, &tracks, false);
        assert!(!a.sees(Duration::from_millis(2500), |m| matches!(
            m,
            Msg::CastStopped(_)
        )));
        assert!(a.audio.is_remote());
    }

    #[test]
    fn stop_now_stops_the_chromecast() {
        let fake = FakeChromecast::start();
        let dir = super::config_dir().join("music");
        let tracks = vec![file_song(&dir, "Sel", "mp3")];
        let a = casting_chromecast(&fake, &tracks);
        a.hub.stop_now(Duration::from_secs(1));
        assert!(fake.received().iter().any(|v| v["type"] == "STOP"));
        assert!(!a.audio.is_remote());
        assert!(a.hub.casting_to().is_none());
        assert_eq!(
            a.player.lock().unwrap().get_state().status,
            PlaybackStatus::Paused
        );
    }

    #[test]
    fn stop_now_gives_up_after_the_budget() {
        let fake = FakeChromecast::start();
        let dir = super::config_dir().join("music");
        let tracks = vec![file_song(&dir, "Sel", "mp3")];
        let a = casting_chromecast(&fake, &tracks);
        fake.go_silent();
        let t = Instant::now();
        a.hub.stop_now(Duration::from_secs(1));
        assert!(
            t.elapsed() < Duration::from_millis(1500),
            "{:?}",
            t.elapsed()
        );
        assert!(!a.audio.is_remote());
    }

    #[test]
    fn stop_now_does_not_wait_for_a_busy_player() {
        let fake = FakeChromecast::start();
        let dir = super::config_dir().join("music");
        let tracks = vec![file_song(&dir, "Sel", "mp3")];
        let a = casting_chromecast(&fake, &tracks);
        // Another thread holds the player (a request to the Chromecast).
        let (held, wait) = channel();
        let player = a.player;
        let holder = std::thread::spawn(move || {
            let _p = player.lock().unwrap();
            held.send(()).unwrap();
            std::thread::sleep(Duration::from_secs(3));
        });
        wait.recv().unwrap();
        let t = Instant::now();
        a.hub.stop_now(Duration::from_secs(1));
        assert!(
            t.elapsed() < Duration::from_millis(1500),
            "{:?}",
            t.elapsed()
        );
        assert!(fake.received().iter().any(|v| v["type"] == "STOP"));
        assert!(a.hub.casting_to().is_none());
        holder.join().unwrap();
    }

    #[test]
    fn stop_now_does_not_play_here() {
        let fake = FakeChromecast::start();
        let dir = super::config_dir().join("music");
        let tracks = vec![file_song(&dir, "Sel", "mp3")];
        let a = casting_chromecast(&fake, &tracks);
        let plays = a.local.plays().len();
        a.hub.stop_now(Duration::from_secs(1));
        assert_eq!(a.local.plays().len(), plays, "nothing played on exit");
        assert!(!a.local.is_playing());
        assert!(!a.audio.is_remote());
    }

    #[test]
    fn chromecast_volume_change_is_followed() {
        let fake = FakeChromecast::start();
        let dir = super::config_dir().join("music");
        let tracks = vec![file_song(&dir, "Sel", "mp3")];
        let a = casting_chromecast(&fake, &tracks);
        // Past the first status (the reference reading).
        std::thread::sleep(Duration::from_millis(1500));
        fake.set_volume(0.3);
        until("the player follows the volume", || {
            (a.player.lock().unwrap().get_state().volume - 0.3).abs() < 0.01
        });
        let set_volume = fake
            .received()
            .iter()
            .filter(|v| v["type"] == "SET_VOLUME")
            .count();
        assert_eq!(set_volume, 0, "nothing sent back");
    }
}

/// The « Diffuser sur… » sheet, the pairing question and the banner.
mod cast_ui {
    use domain::entities::cast::{CAST_PROTO, CastDevice, DeviceKind};
    use rune::Runtime;

    use super::{runtime, tap};
    use crate::cast::PairAsk;
    use crate::state::App;

    fn device(id: &str, name: &str, proto: u32) -> CastDevice {
        CastDevice {
            id: id.into(),
            name: name.into(),
            host: "192.168.1.20".into(),
            port: 4242,
            proto,
            kind: DeviceKind::Unicorns,
        }
    }

    /// The texts on screen.
    fn texts(rt: &Runtime<App>) -> Vec<String> {
        rt.elements()
            .into_iter()
            .filter(|e| !e.exiting)
            .filter_map(|e| e.text)
            .collect()
    }

    /// Redraws, then lets the entering panels finish sliding in.
    fn settle(rt: &mut Runtime<App>) {
        rt.invalidate();
        rt.frame(0.0);
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
    }

    fn y(rt: &Runtime<App>, key: &str) -> f32 {
        rt.find(key)
            .unwrap_or_else(|| panic!("{key} is on screen"))
            .1
    }

    /// A phone with the full player open.
    fn playing() -> Runtime<App> {
        let mut rt = runtime((390.0, 844.0));
        // The files do not exist: the player is shown as if it played.
        rt.state.player.current = Some(rt.state.tracks[0].id.clone());
        rt.state.player.status = domain::entities::player_state::PlaybackStatus::Playing;
        rt.state.now_playing = true;
        settle(&mut rt);
        rt
    }

    #[test]
    fn cast_button_opens_device_sheet_with_this_device_first() {
        let mut rt = playing();
        rt.state.demo_devices = vec![
            device("salon", "Salon", CAST_PROTO),
            device("vieux", "Vieux PC", CAST_PROTO + 1),
            CastDevice {
                kind: DeviceKind::Chromecast,
                ..device("tv", "Télé", 0)
            },
        ];
        assert!(rt.find("cast/sheet").is_none());
        tap(&mut rt, "cast/open");
        assert!(rt.state.cast_sheet);
        assert!(rt.find("cast/sheet").is_some());
        let here = y(&rt, "cast/here");
        assert!(
            here < y(&rt, "cast/device/salon"),
            "this device comes first"
        );
        assert!(here < y(&rt, "cast/device/vieux"));
        let shown = texts(&rt);
        assert!(shown.iter().any(|t| t == "Cet appareil"), "{shown:?}");
        assert!(shown.iter().any(|t| t == "Salon"));
        // A device on another version is listed, greyed, and does nothing.
        assert!(
            shown.iter().any(|t| t == "Mise à jour nécessaire"),
            "{shown:?}"
        );
        assert!(shown.iter().any(|t| t == "Chromecast"), "{shown:?}");
        assert!(rt.find("cast/device/tv").is_some());
        tap(&mut rt, "cast/device/vieux");
        assert!(
            rt.state.cast_sheet,
            "an incompatible device cannot be chosen"
        );
        tap(&mut rt, "cast/here");
        assert!(!rt.state.cast_sheet);
    }

    #[test]
    fn empty_device_list_explains_why() {
        let mut rt = playing();
        tap(&mut rt, "cast/open");
        assert!(rt.find("cast/here").is_some());
        let shown = texts(&rt);
        assert!(
            shown
                .iter()
                .any(|t| t.starts_with("Aucun appareil trouvé") && t.contains("même Wi-Fi")),
            "{shown:?}"
        );
        assert!(shown.iter().any(|t| t == "Recherche…"), "{shown:?}");
    }

    #[test]
    fn waiting_is_shown_by_device_id_and_cleared_when_lost() {
        use crate::state::Msg;
        let mut rt = playing();
        // Two devices with the same name: only the one asked waits.
        rt.state.demo_devices = vec![
            device("salon", "Salon", CAST_PROTO),
            device("salon-2", "Salon", CAST_PROTO),
        ];
        rt.state.open_cast_sheet();
        rt.state
            .tx
            .send(Msg::CastWaiting {
                id: "salon-2".into(),
                name: "Salon".into(),
            })
            .unwrap();
        rt.state.drain();
        assert_eq!(rt.state.cast_waiting.as_deref(), Some("salon-2"));
        settle(&mut rt);
        let waiting = texts(&rt)
            .iter()
            .filter(|t| *t == "En attente d'acceptation…")
            .count();
        assert_eq!(waiting, 1);

        rt.state.tx.send(Msg::CastLost("Salon".into())).unwrap();
        rt.state.drain();
        assert!(rt.state.cast_waiting.is_none());

        rt.state.cast_waiting = Some("salon".into());
        rt.state.cast_here();
        assert!(
            rt.state.cast_waiting.is_none(),
            "« Cet appareil » forgets it"
        );
    }

    #[test]
    fn chromecast_connecting_is_shown_and_cannot_be_tapped_again() {
        use crate::state::Msg;
        let mut rt = playing();
        rt.state.demo_devices = vec![CastDevice {
            kind: DeviceKind::Chromecast,
            ..device("tv", "Télé", 0)
        }];
        rt.state.open_cast_sheet();
        rt.state.cast_waiting = Some("tv".into());
        settle(&mut rt);
        let shown = texts(&rt);
        assert!(shown.iter().any(|t| t == "Connexion…"), "{shown:?}");
        assert!(!shown.iter().any(|t| t == "Chromecast"), "{shown:?}");
        tap(&mut rt, "cast/device/tv");
        assert_eq!(rt.state.cast_waiting.as_deref(), Some("tv"));

        rt.state
            .tx
            .send(Msg::CastFailed("Diffusion sur Télé impossible".into()))
            .unwrap();
        rt.state.drain();
        assert!(rt.state.cast_waiting.is_none());
        settle(&mut rt);
        assert!(texts(&rt).iter().any(|t| t == "Chromecast"));
    }

    #[test]
    fn pair_sheet_accept_answers_true() {
        let mut rt = runtime((390.0, 844.0));
        let (reply, answer) = std::sync::mpsc::sync_channel(1);
        rt.state.pair_ask = Some(PairAsk {
            id: "pixel".into(),
            name: "Pixel 8".into(),
            reply,
        });
        settle(&mut rt);
        assert!(rt.find("cast/pair/refuse").is_some());
        let shown = texts(&rt);
        assert!(
            shown.iter().any(|t| t == "Accepter « Pixel 8 » ?"),
            "{shown:?}"
        );
        tap(&mut rt, "cast/pair/accept");
        assert_eq!(answer.try_recv(), Ok(true));
        assert!(rt.state.pair_ask.is_none());
        assert!(rt.find("cast/pair/accept").is_none());
    }

    #[test]
    fn pair_sheet_refuse_answers_false() {
        let mut rt = runtime((1200.0, 800.0));
        let (reply, answer) = std::sync::mpsc::sync_channel(1);
        rt.state.pair_ask = Some(PairAsk {
            id: "pixel".into(),
            name: "Pixel 8".into(),
            reply,
        });
        settle(&mut rt);
        tap(&mut rt, "cast/pair/refuse");
        assert_eq!(answer.try_recv(), Ok(false));
        assert!(rt.state.pair_ask.is_none());
    }

    #[test]
    fn casting_shows_target_and_receiving_shows_banner() {
        let mut rt = playing();
        rt.state.casting_to = Some("Salon".into());
        settle(&mut rt);
        assert!(texts(&rt).iter().any(|t| t == "Sur Salon"));
        rt.state.now_playing = false;
        settle(&mut rt);
        assert!(
            texts(&rt).iter().any(|t| t == "Sur Salon"),
            "the mini player too"
        );

        rt.state.casting_to = None;
        rt.state.receiving_from = Some("Pixel 8".into());
        settle(&mut rt);
        assert!(texts(&rt).iter().any(|t| t == "Diffusé depuis Pixel 8"));
        tap(&mut rt, "cast/stop");
        assert!(rt.state.receiving_from.is_none());
        assert!(rt.find("cast/stop").is_none());
    }
}

mod resume {
    use super::*;
    use crate::state::services;
    use domain::entities::playback::SavedPlayback;
    use domain::entities::player_state::{PlaybackStatus, RepeatMode};
    use domain::entities::source::{RemoteRef, RemoteTrack, SourceId};
    use domain::entities::track::TrackId;
    use infrastructure::persistence::playback_store::PlaybackStore;
    use std::time::{Duration, Instant};

    /// The shared player, emptied: a test starts from nothing playing.
    fn reset_player() {
        let mut p = services().player.lock().unwrap();
        let _ = p.stop();
        p.set_queue(Vec::new());
    }

    fn saved(ids: Vec<TrackId>, index: usize, secs: f64) -> SavedPlayback {
        SavedPlayback {
            tracks: ids.clone(),
            original: ids,
            index: Some(index),
            shuffle: false,
            repeat: RepeatMode::All,
            position_secs: secs,
            explored: Vec::new(),
        }
    }

    fn explored_track(title: &str) -> RemoteTrack {
        RemoteTrack {
            r#ref: RemoteRef {
                source: SourceId::new(),
                item: format!("al/{title}"),
            },
            title: title.into(),
            artist: "Lune Rousse".into(),
            album: "Aurore".into(),
            album_id: Some("al".into()),
            track_number: Some(1),
            duration: Some(Duration::from_secs(200)),
            size: None,
            suffix: "mp3".into(),
            cover: None,
        }
    }

    /// An app on a folder holding `playback.json`, launch reads done.
    fn app_with(playback: Option<&SavedPlayback>) -> (App, PathBuf) {
        let dir = config_dir();
        let s = app_in(dir.clone());
        reset_player();
        if let Some(p) = playback {
            PlaybackStore::new(dir.clone()).save(p).unwrap();
        }
        (s, dir)
    }

    fn library_ids(s: &App) -> Vec<TrackId> {
        s.tracks.iter().take(3).map(|t| t.id.clone()).collect()
    }

    fn on_disk(dir: &std::path::Path) -> Option<SavedPlayback> {
        PlaybackStore::new(dir.to_path_buf()).load()
    }

    /// Waits for the writer thread to put `want` on disk.
    fn wait_disk(dir: &std::path::Path, want: impl Fn(Option<SavedPlayback>) -> bool) {
        let end = Instant::now() + Duration::from_secs(3);
        while Instant::now() < end {
            if want(on_disk(dir)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("playback.json never reached the expected state: {:?}", on_disk(dir));
    }

    #[test]
    fn playback_is_restored_paused_once_library_and_catalogs_are_read() {
        let (mut s, dir) = app_with(None);
        let ids = library_ids(&s);
        PlaybackStore::new(dir).save(&saved(ids.clone(), 1, 30.0)).unwrap();
        s.catalogs_loading = true;
        s.restore_playback();
        assert!(services().player.lock().unwrap().queue().is_empty());
        s.catalogs_loading = false;
        s.restore_playback();
        let p = services().player.lock().unwrap();
        assert_eq!(p.queue().tracks(), &ids[..]);
        assert_eq!(p.get_state().status, PlaybackStatus::Paused);
        assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[1]));
        assert_eq!(p.get_state().position, Duration::from_secs(30));
        drop(p);
        // Once only: a second call leaves a newer queue alone.
        services().player.lock().unwrap().set_queue(vec![ids[0].clone()]);
        s.restore_playback();
        assert_eq!(services().player.lock().unwrap().queue().len(), 1);
    }

    #[test]
    fn explored_tracks_come_back_with_the_queue() {
        let (mut s, dir) = app_with(None);
        let ids = library_ids(&s);
        let t = explored_track("Premier");
        let tid = application::catalog::to_track(&t).id;
        let mut p = saved(vec![ids[0].clone(), tid.clone()], 1, 12.0);
        p.explored = vec![t];
        PlaybackStore::new(dir).save(&p).unwrap();
        s.restore_playback();
        assert_eq!(
            services().player.lock().unwrap().queue().tracks(),
            &[ids[0].clone(), tid.clone()][..]
        );
        s.refresh();
        let now = s.now_track().expect("the explored title is described");
        assert_eq!(now.title, "Premier");
    }

    #[test]
    fn missing_tracks_are_dropped_on_restore() {
        let (mut s, dir) = app_with(None);
        let ids = library_ids(&s);
        let gone = TrackId::new();
        PlaybackStore::new(dir)
            .save(&saved(vec![ids[0].clone(), gone, ids[1].clone()], 2, 3.0))
            .unwrap();
        s.restore_playback();
        let p = services().player.lock().unwrap();
        assert_eq!(p.queue().tracks(), &[ids[0].clone(), ids[1].clone()][..]);
        assert_eq!(p.get_state().current_track_id.as_ref(), Some(&ids[1]));
    }

    #[test]
    fn nothing_is_saved_before_restore() {
        let (mut s, dir) = app_with(None);
        let ids = library_ids(&s);
        let original = saved(ids.clone(), 0, 5.0);
        PlaybackStore::new(dir.clone()).save(&original).unwrap();
        services().player.lock().unwrap().set_queue(vec![ids[2].clone()]);
        s.save_playback_if_changed();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(on_disk(&dir), Some(original));
    }

    #[test]
    fn a_queue_started_before_restore_is_kept() {
        let (mut s, dir) = app_with(None);
        let ids = library_ids(&s);
        PlaybackStore::new(dir.clone()).save(&saved(ids.clone(), 0, 5.0)).unwrap();
        services().player.lock().unwrap().set_queue(vec![ids[2].clone()]);
        s.restore_playback();
        assert_eq!(services().player.lock().unwrap().queue().tracks(), &[ids[2].clone()][..]);
        s.save_playback_if_changed();
        let want = ids[2].clone();
        wait_disk(&dir, |d| d.is_some_and(|d| d.tracks == vec![want.clone()]));
    }

    #[test]
    fn saves_on_change_and_every_5_seconds_of_play() {
        let (mut s, dir) = app_with(None);
        let ids = library_ids(&s);
        PlaybackStore::new(dir.clone()).save(&saved(ids.clone(), 0, 0.0)).unwrap();
        s.restore_playback();
        s.save_playback_if_changed();
        std::thread::sleep(Duration::from_millis(50));
        // Restored and unchanged: the file is what was restored.
        assert_eq!(on_disk(&dir).unwrap().index, Some(0));
        // A change of track is written.
        let _ = services().player.lock().unwrap().play_queue_at(1);
        s.save_playback_if_changed();
        wait_disk(&dir, |d| d.is_some_and(|d| d.index == Some(1)));

        // Position moves while playing: under 5 s nothing, at 5 s written.
        // (The 5 s / 1 s rule itself: `resume::tests`.)
    }

    #[test]
    fn a_change_of_play_state_is_saved() {
        // (No sound file plays in tests: a stop stands for a pause, both
        // change the same compared status.)
        let (mut s, dir) = app_with(None);
        let ids = library_ids(&s);
        PlaybackStore::new(dir.clone()).save(&saved(ids.clone(), 0, 0.0)).unwrap();
        s.restore_playback();
        std::fs::remove_file(dir.join("playback.json")).unwrap();
        s.save_playback_if_changed();
        std::thread::sleep(Duration::from_millis(50));
        assert!(on_disk(&dir).is_none(), "unchanged: nothing written");
        let _ = services().player.lock().unwrap().stop();
        s.save_playback_if_changed();
        wait_disk(&dir, |d| d.is_some_and(|d| d.tracks == ids));
    }

    #[test]
    fn the_playback_thread_saves_while_the_ui_sleeps() {
        let (mut s, dir) = app_with(None);
        let ids = library_ids(&s);
        PlaybackStore::new(dir.clone()).save(&saved(ids.clone(), 0, 0.0)).unwrap();
        s.restore_playback();
        s.share_saver();
        // Changed without the UI's poll: only the playback thread's call.
        services().player.lock().unwrap().set_queue(vec![ids[2].clone()]);
        crate::resume::save_in_background();
        let want = ids[2].clone();
        wait_disk(&dir, |d| d.is_some_and(|d| d.tracks == vec![want.clone()]));
    }

    #[test]
    fn a_seek_while_paused_is_saved() {
        let (mut s, dir) = app_with(None);
        let ids = library_ids(&s);
        PlaybackStore::new(dir.clone()).save(&saved(ids.clone(), 1, 30.0)).unwrap();
        s.restore_playback();
        let _ = services().player.lock().unwrap().seek(Duration::from_secs(90));
        s.save_playback_if_changed();
        wait_disk(&dir, |d| d.is_some_and(|d| d.position_secs == 90.0));
    }

    #[test]
    fn empty_queue_clears_the_file() {
        let (mut s, dir) = app_with(None);
        let ids = library_ids(&s);
        PlaybackStore::new(dir.clone()).save(&saved(ids, 0, 0.0)).unwrap();
        s.restore_playback();
        reset_player();
        s.save_playback_if_changed();
        wait_disk(&dir, |d| d.is_none());
    }

    #[test]
    fn explored_saved_only_for_tracks_in_the_queue() {
        let (mut s, dir) = app_with(None);
        s.restore_playback();
        let a = explored_track("Premier");
        let b = explored_track("Second");
        s.online = true;
        s.play_remote(&[a.clone(), b.clone()], 0);
        s.save_playback_if_changed();
        wait_disk(&dir, |d| d.is_some_and(|d| d.explored.len() == 2));
        // Only `b` left in the queue: only `b` is kept.
        let bid = application::catalog::to_track(&b).id;
        let _ = services().player.lock().unwrap().remove_tracks(&|id| *id != bid);
        s.save_playback_if_changed();
        wait_disk(&dir, |d| d.is_some_and(|d| d.explored == vec![b.clone()]));
    }
}

mod playlists {
    use super::*;
    use crate::state::{NamePurpose, services};
    use domain::entities::playlist::PlaylistId;
    use domain::entities::track::TrackId;
    use std::time::{Duration, Instant};

    fn reset_player() {
        let mut p = services().player.lock().unwrap();
        let _ = p.stop();
        p.set_queue(Vec::new());
    }

    fn idx(s: &App, title: &str) -> usize {
        s.tracks.iter().position(|t| t.title == title).unwrap()
    }

    fn with_tracks(s: &mut App, titles: &[&str]) -> PlaylistId {
        let id = s.create_playlist("Route").unwrap();
        let list: Vec<usize> = titles.iter().map(|t| idx(s, t)).collect();
        s.add_to_playlist(&id, &list);
        id
    }

    fn queued() -> Vec<TrackId> {
        services().player.lock().unwrap().queue().tracks().to_vec()
    }

    fn id_of(s: &App, title: &str) -> TrackId {
        s.tracks[idx(s, title)].id.clone()
    }

    #[test]
    fn playlists_survive_a_restart() {
        let dir = config_dir();
        let mut s = app_in(dir.clone());
        let id = with_tracks(&mut s, &["Sel", "Oasis"]);
        let end = Instant::now() + Duration::from_secs(3);
        loop {
            let again = app_in(dir.clone());
            if let Some(p) = again.playlists.get(&id) {
                assert_eq!(p.name, "Route");
                let titles: Vec<_> = p.entries.iter().map(|e| e.title.as_str()).collect();
                assert_eq!(titles, ["Sel", "Oasis"]);
                break;
            }
            assert!(Instant::now() < end, "playlists.json never written");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn playlist_resolves_tracks_after_a_library_rebuild() {
        let mut s = app();
        let id = with_tracks(&mut s, &["Oasis", "Sel"]);
        let mut tracks: Vec<Track> = s.tracks.clone();
        tracks.reverse();
        s.set_library(tracks);
        let found = s.playlist_tracks(&id);
        assert_eq!(found, vec![Some(idx(&s, "Oasis")), Some(idx(&s, "Sel"))]);
    }

    #[test]
    fn missing_tracks_are_kept_and_skipped() {
        let mut s = app();
        reset_player();
        let id = with_tracks(&mut s, &["Sel", "Phare", "Oasis"]);
        let keep: Vec<Track> = s.tracks.iter().filter(|t| t.title != "Phare").cloned().collect();
        s.set_library(keep);
        assert_eq!(s.playlist_tracks(&id)[1], None);
        assert_eq!(s.playlists.get(&id).unwrap().entries.len(), 3);
        s.play_playlist(&id, 0);
        assert_eq!(queued(), vec![id_of(&s, "Sel"), id_of(&s, "Oasis")]);
        // « Lire » with the first title gone still plays the others.
        reset_player();
        let first_gone = s.create_playlist("Disparu d'abord").unwrap();
        s.playlists.add(
            &first_gone,
            vec![domain::entities::playlist::PlaylistEntry {
                track: TrackId::new(),
                title: "Disparu".into(),
                artist: "?".into(),
            }],
        );
        s.add_to_playlist(&first_gone, &[idx(&s, "Oasis")]);
        s.play_playlist(&first_gone, 0);
        assert_eq!(queued(), vec![id_of(&s, "Oasis")]);

        // Nothing left: a toast, the queue is left as it was.
        let gone = with_tracks(&mut s, &["Sel"]);
        s.set_library(Vec::new());
        let before = queued();
        s.toasts.clear();
        s.play_playlist(&gone, 0);
        assert_eq!(queued(), before);
        assert!(s.toasts.iter().any(|t| t.text == "Aucun titre disponible"));
    }

    #[test]
    fn play_from_an_entry_starts_there() {
        let mut s = app();
        reset_player();
        let id = with_tracks(&mut s, &["Sel", "Phare", "Oasis"]);
        s.play_playlist(&id, 2);
        let p = services().player.lock().unwrap();
        assert_eq!(p.queue().tracks().len(), 3);
        // (No sound file plays in tests: the player may have moved on; it
        // started from the third entry.)
        assert_eq!(p.queue().tracks()[2], id_of(&s, "Oasis"));
    }

    #[test]
    fn enqueue_playlist_adds_found_tracks() {
        let mut s = app();
        reset_player();
        let id = with_tracks(&mut s, &["Sel", "Oasis"]);
        s.enqueue_playlist(&id);
        assert_eq!(queued(), vec![id_of(&s, "Sel"), id_of(&s, "Oasis")]);
    }

    #[test]
    fn deleting_the_open_playlist_goes_back() {
        let mut s = app();
        let id = with_tracks(&mut s, &["Sel"]);
        s.go(View::Playlists);
        s.go(View::Playlist(id.clone()));
        s.ask_delete_playlist(&id);
        assert_eq!(s.playlist_delete_ask.as_ref(), Some(&id));
        s.confirm_delete_playlist(true);
        assert!(s.playlists.get(&id).is_none());
        assert_eq!(s.view, View::Playlists);
        assert!(s.history.iter().all(|v| *v != View::Playlist(id.clone())));
    }

    #[test]
    fn refusing_the_delete_keeps_it() {
        let mut s = app();
        let id = with_tracks(&mut s, &["Sel"]);
        s.ask_delete_playlist(&id);
        s.confirm_delete_playlist(false);
        assert!(s.playlists.get(&id).is_some());
        assert!(s.playlist_delete_ask.is_none());
    }

    #[test]
    fn name_sheet_creates_then_adds() {
        let mut s = app();
        let sel = id_of(&s, "Sel");
        s.open_name_sheet(NamePurpose::Create { then_add: vec![sel] });
        s.name_sheet.as_mut().unwrap().name = rune::TextEdit::new("Matin");
        s.submit_name_sheet();
        assert!(s.name_sheet.is_none());
        let p = &s.playlists.all()[0];
        assert_eq!(p.name, "Matin");
        assert_eq!(p.entries[0].title, "Sel");
    }

    #[test]
    fn name_sheet_renames() {
        let mut s = app();
        let id = with_tracks(&mut s, &["Sel"]);
        s.open_name_sheet(NamePurpose::Rename(id.clone()));
        assert_eq!(s.name_sheet.as_ref().unwrap().name.text, "Route");
        s.name_sheet.as_mut().unwrap().name = rune::TextEdit::new("Soir");
        s.submit_name_sheet();
        assert_eq!(s.playlists.get(&id).unwrap().name, "Soir");
    }

    #[test]
    fn blank_name_is_refused() {
        let mut s = app();
        s.open_name_sheet(NamePurpose::Create { then_add: Vec::new() });
        s.name_sheet.as_mut().unwrap().name = rune::TextEdit::new("   ");
        s.submit_name_sheet();
        assert!(s.name_sheet.is_some(), "stays open");
        assert!(s.playlists.all().is_empty());
    }

    #[test]
    fn save_queue_as_playlist_keeps_library_tracks() {
        let mut s = app();
        reset_player();
        let list = vec![idx(&s, "Sel"), idx(&s, "Oasis")];
        s.enqueue(&list);
        let id = s.save_queue_as_playlist("File").unwrap();
        let titles: Vec<_> = s.playlists.get(&id).unwrap().entries.iter().map(|e| e.title.clone()).collect();
        assert_eq!(titles, ["Sel", "Oasis"]);
    }

    #[test]
    fn move_and_remove_from_a_playlist() {
        let mut s = app();
        let id = with_tracks(&mut s, &["Sel", "Phare", "Oasis"]);
        s.move_in_playlist(&id, 2, true);
        s.remove_from_playlist(&id, 0);
        let titles: Vec<_> = s.playlists.get(&id).unwrap().entries.iter().map(|e| e.title.clone()).collect();
        assert_eq!(titles, ["Oasis", "Phare"]);
    }

    #[test]
    fn the_menu_acts_on_its_title_after_a_library_rebuild() {
        let mut s = app();
        reset_player();
        let id = s.create_playlist("Route").unwrap();
        s.open_track_menu(vec![idx(&s, "Sel")], None);
        // A download lands: the library is rebuilt, indices move.
        let mut tracks: Vec<Track> = s.tracks.clone();
        tracks.reverse();
        s.set_library(tracks);
        s.menu_add_to(&id);
        let titles: Vec<_> = s.playlists.get(&id).unwrap().entries.iter().map(|e| e.title.clone()).collect();
        assert_eq!(titles, ["Sel"]);
        s.open_track_menu(vec![idx(&s, "Oasis")], None);
        s.set_library(s.tracks.iter().filter(|t| t.title != "Sel").cloned().collect());
        s.menu_enqueue();
        assert_eq!(queued(), vec![id_of(&s, "Oasis")]);
    }

    #[test]
    fn the_menu_does_not_panic_when_the_library_shrank() {
        let mut s = app();
        reset_player();
        s.open_track_menu(vec![idx(&s, "Oasis")], None);
        s.set_library(Vec::new());
        s.menu_enqueue();
        assert!(queued().is_empty());
    }

    #[test]
    fn a_new_playlist_from_the_menu_gets_its_title_after_a_rebuild() {
        let mut s = app();
        s.open_name_sheet(NamePurpose::Create { then_add: vec![id_of(&s, "Sel")] });
        let mut tracks: Vec<Track> = s.tracks.clone();
        tracks.reverse();
        s.set_library(tracks);
        s.name_sheet.as_mut().unwrap().name = rune::TextEdit::new("Matin");
        s.submit_name_sheet();
        assert_eq!(s.playlists.all()[0].entries[0].title, "Sel");
    }

    #[test]
    fn offline_play_skips_streamed_titles() {
        let mut s = app();
        reset_player();
        let id = with_tracks(&mut s, &["Sel", "Oasis"]);
        // « Sel » becomes a server's title.
        let sel = idx(&s, "Sel");
        let mut tracks = s.tracks.clone();
        tracks[sel].remote = Some(domain::entities::source::RemoteRef {
            source: domain::entities::source::SourceId::new(),
            item: "x".into(),
        });
        s.set_library(tracks);
        s.online = false;
        s.play_playlist(&id, 0);
        assert_eq!(queued(), vec![id_of(&s, "Oasis")]);
    }

    #[test]
    fn tapping_a_missing_title_plays_nothing() {
        let mut s = app();
        reset_player();
        let id = with_tracks(&mut s, &["Sel", "Oasis"]);
        s.set_library(s.tracks.iter().filter(|t| t.title != "Oasis").cloned().collect());
        s.toasts.clear();
        s.play_playlist_entry(&id, 1);
        assert!(queued().is_empty());
        assert!(s.toasts.iter().any(|t| t.text == "Titre introuvable"));
    }

    #[test]
    fn saving_an_empty_queue_creates_nothing() {
        let mut s = app();
        reset_player();
        assert_eq!(s.save_queue_as_playlist("Vide"), None);
        assert!(s.playlists.all().is_empty());
    }

    #[test]
    fn a_corrupt_playlists_file_is_set_aside_not_overwritten() {
        let dir = config_dir();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("playlists.json"), "[{oups").unwrap();
        let mut s = app_in(dir.clone());
        assert!(s.playlists.all().is_empty());
        assert!(s.startup_notice.as_ref().is_some_and(|t| t.contains("illisible")));
        assert_eq!(std::fs::read_to_string(dir.join("playlists.json.bad")).unwrap(), "[{oups");
        s.create_playlist("Nouvelle");
        let end = Instant::now() + Duration::from_secs(3);
        while !dir.join("playlists.json").exists() {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(dir.join("playlists.json.bad").exists(), "the old one is kept");
    }

    #[test]
    fn track_menu_opens_and_closes() {
        let mut s = app();
        let sel = idx(&s, "Sel");
        s.open_track_menu(vec![sel], None);
        let m = s.track_menu.as_ref().unwrap();
        assert_eq!(m.tracks, vec![s.tracks[sel].id.clone()]);
        assert!(!m.picking);
        s.close_track_menu();
        assert!(s.track_menu.is_none());
    }
}

mod playlists_ui {
    use super::*;

    fn titles(rt: &Runtime<App>, at: usize) -> Vec<String> {
        rt.state.playlists.all()[at]
            .entries
            .iter()
            .map(|e| e.title.clone())
            .collect()
    }

    fn settle(rt: &mut Runtime<App>) {
        rt.invalidate();
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
    }

    fn right_click(rt: &mut Runtime<App>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is on screen"));
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
    }

    /// The row of a title on an album page.
    fn album_row(rt: &Runtime<App>, title: &str) -> String {
        let id = &rt.state.tracks.iter().find(|t| t.title == title).unwrap().id;
        format!("album-rows/{id}")
    }

    fn open_album(rt: &mut Runtime<App>, title: &str) {
        let a = rt.state.albums.iter().position(|a| a.title == title).unwrap();
        rt.state.go(View::Album(a));
        settle(rt);
    }

    fn type_name(rt: &mut Runtime<App>, name: &str) {
        rt.state.name_sheet.as_mut().expect("the name sheet is open").name =
            rune::TextEdit::new(name);
        rt.frame(1.0 / 60.0);
    }

    #[test]
    fn playlists_tab_creates_a_playlist() {
        let mut rt = runtime((390.0, 844.0));
        tap(&mut rt, "tab/3");
        assert_eq!(rt.state.view, View::Playlists);
        tap(&mut rt, "playlists/new");
        type_name(&mut rt, "Route");
        tap(&mut rt, "name-sheet/ok");
        assert!(rt.state.name_sheet.is_none());
        assert_eq!(rt.state.playlists.all()[0].name, "Route");
        tap(&mut rt, "playlists/item/0");
        assert!(matches!(rt.state.view, View::Playlist(_)));
        // The tab stays on Playlists while a playlist is open.
        assert!(rt.find("tab/3").is_some());
    }

    #[test]
    fn long_press_adds_a_track_to_a_playlist() {
        let mut rt = runtime((1200.0, 800.0));
        rt.state.create_playlist("Route");
        open_album(&mut rt, "Marées");
        let row = album_row(&rt, "Sel");
        right_click(&mut rt, &row);
        tap(&mut rt, "track-menu/add");
        tap(&mut rt, "track-menu/pick/0");
        assert!(rt.state.track_menu.is_none());
        assert_eq!(titles(&rt, 0), ["Sel"]);

        // « Nouvelle playlist… » from the menu creates it with the title.
        right_click(&mut rt, &row);
        tap(&mut rt, "track-menu/add");
        tap(&mut rt, "track-menu/new");
        type_name(&mut rt, "Matin");
        tap(&mut rt, "name-sheet/ok");
        assert_eq!(rt.state.playlists.all()[1].name, "Matin");
        assert_eq!(titles(&rt, 1), ["Sel"]);
    }

    #[test]
    fn playlist_page_moves_and_removes() {
        let mut rt = runtime((1200.0, 800.0));
        let id = rt.state.create_playlist("Route").unwrap();
        let list: Vec<usize> = ["Sel", "Phare", "Oasis"]
            .iter()
            .map(|t| rt.state.tracks.iter().position(|x| x.title == *t).unwrap())
            .collect();
        rt.state.add_to_playlist(&id, &list);
        rt.state.go(View::Playlists);
        rt.state.go(View::Playlist(id.clone()));
        settle(&mut rt);
        let open_menu =
            |rt: &mut Runtime<App>, row: usize| right_click(rt, &format!("playlist/row/{row}"));
        open_menu(&mut rt, 2);
        assert!(rt.find("track-menu/down").is_none(), "last: no « Descendre »");
        tap(&mut rt, "track-menu/up");
        assert_eq!(titles(&rt, 0), ["Sel", "Oasis", "Phare"]);
        open_menu(&mut rt, 0);
        assert!(rt.find("track-menu/up").is_none(), "first: no « Monter »");
        tap(&mut rt, "track-menu/remove");
        assert_eq!(titles(&rt, 0), ["Oasis", "Phare"]);

        tap(&mut rt, "playlist/delete");
        tap(&mut rt, "playlist/delete/yes");
        assert!(rt.state.playlists.all().is_empty());
        assert_eq!(rt.state.view, View::Playlists);
    }

    #[test]
    fn album_page_adds_the_whole_album() {
        let mut rt = runtime((1200.0, 800.0));
        rt.state.create_playlist("Route");
        open_album(&mut rt, "Marées");
        tap(&mut rt, "album/playlist");
        tap(&mut rt, "track-menu/pick/0");
        assert_eq!(titles(&rt, 0), ["Sel", "Phare", "Écume"]);
    }
}
