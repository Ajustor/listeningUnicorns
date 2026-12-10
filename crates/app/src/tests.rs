//! Headless UI tests: real layout and input, no window or sound card needed.

use std::path::PathBuf;
use std::sync::Once;

use domain::entities::track::Track;
use rune::{Env, Runtime};

use crate::state::{App, View, fmt_time, normalize};

static INIT: Once = Once::new();

fn app() -> App {
    INIT.call_once(crate::install_services);
    let mut s = App::new();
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
