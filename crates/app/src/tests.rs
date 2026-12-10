//! Headless UI tests: real layout and input, no window or sound card needed.

use std::path::PathBuf;
use std::sync::Once;

use domain::entities::track::Track;
use rune::{Env, Runtime};

use crate::state::{App, View, fmt_time, normalize};

static INIT: Once = Once::new();

/// A fresh configuration folder per app, so tests never touch the real one.
fn config_dir() -> PathBuf {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("lu-cfg-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn app() -> App {
    INIT.call_once(crate::install_services);
    let mut s = App::new_with_config_dir(config_dir());
    s.demo = true;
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

    fn queued(s: &mut App, id: u64, title: &str) {
        s.on_download(DownloadEvent::Queued {
            id,
            title: title.into(),
        });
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
        s.on_download(DownloadEvent::Finished {
            id: 7,
            path: file.clone(),
            r#ref: remote("t1"),
        });
        assert!(s.downloads.is_empty());
        wait_for(&mut s, |s| s.tracks.iter().any(|t| t.path == file));
        assert!(s.index_contains(&file));
        s.on_download(DownloadEvent::Idle);
        assert!(s.toasts.iter().any(|t| t.text == "Téléchargé : Titre"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn batch_gets_a_single_toast() {
        let mut s = app();
        s.toasts.clear();
        for (i, t) in ["A", "B"].into_iter().enumerate() {
            queued(&mut s, i as u64, t);
            s.on_download(DownloadEvent::Finished {
                id: i as u64,
                path: PathBuf::from("/absent/x.wav"),
                r#ref: remote(t),
            });
        }
        s.on_download(DownloadEvent::Idle);
        s.on_download(DownloadEvent::Idle);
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
    fn delete_download_removes_file_track_and_index_entry_even_if_gone() {
        let dir = temp("delete");
        let file = dir.join("a.wav");
        wav(&file);
        let mut s = app();
        queued(&mut s, 1, "A");
        s.on_download(DownloadEvent::Finished {
            id: 1,
            path: file.clone(),
            r#ref: remote("a"),
        });
        wait_for(&mut s, |s| s.tracks.iter().any(|t| t.path == file));
        // The file vanishes behind our back.
        std::fs::remove_file(&file).unwrap();
        s.delete_download(&file);
        assert!(!s.tracks.iter().any(|t| t.path == file));
        assert!(!s.index_contains(&file));
        std::fs::remove_dir_all(&dir).unwrap();
    }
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
                },
                "pw",
            )
            .unwrap();
        id
    }

    fn indexed(s: &mut App, id: &SourceId, file: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("lu-src-{}-{file}", std::process::id()));
        std::fs::write(&path, b"x").unwrap();
        s.index.insert(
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
}
