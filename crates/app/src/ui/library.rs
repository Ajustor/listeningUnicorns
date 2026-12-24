//! Library screens: tracks, albums, artists and their detail pages.

use std::borrow::Cow;
use std::rc::Rc;

use domain::entities::source::RemoteRef;
use rune::{
    Color, Cx, El, GrowthSpec, ScrollSpec, Transition, col, el, icon, row, text, text_input,
};

use super::theme::{Palette, SNAPPY, font};
use super::widgets::{artwork, empty, equalizer, pill};
use crate::icons;
use crate::state::{App, LibraryFilter, Sort, View, fmt_time};

/// The scrolling content column for the current view.
pub fn content(s: &App, cx: &mut Cx<App>, p: &Palette, wide: bool) -> El {
    let width = cx
        .layout_size("content")
        .map(|[w, _]| w)
        .unwrap_or(if wide { 700.0 } else { 360.0 });
    let pad = if wide { 32.0 } else { 16.0 };

    let page = match &s.view {
        View::Tracks => tracks_page(s, p, pad),
        View::Albums => albums_page(s, p, pad, width),
        View::Artists => artists_page(s, p, pad),
        View::Settings => super::settings::page(s, p, pad),
        View::Album(a) => album_page(s, *a, p, pad, wide),
        View::Artist(a) => artist_page(s, *a, p, pad, width),
        View::Folder(f) => folder_page(s, *f, p, pad, wide, width),
        View::Remote(_) | View::RemoteArtist(..) | View::RemoteAlbum(..) => {
            super::remote::page(s, p, pad, wide)
        }
        View::Playlists => super::playlists::page(s, p, pad),
        View::Playlist(id) => super::playlists::playlist_page(s, id, p, pad),
    };

    // Soft halo of the current artwork's colour behind the header.
    let halo = el()
        .key("halo")
        .absolute(0.0, 0.0)
        .w_full()
        .h(320.0)
        .linear_gradient(
            std::f32::consts::PI,
            [(0.0, p.accent.alpha(0.16)), (1.0, Color::TRANSPARENT)],
        )
        .a11y_hidden();

    col()
        .key("content")
        .grow(1.0)
        .min_h(0.0)
        .min_w(0.0)
        .child(halo)
        .child(
            col()
                .key("content-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(page),
        )
}

fn header(
    s: &App,
    title: &str,
    subtitle: Option<String>,
    p: &Palette,
    pad: f32,
    searchable: bool,
) -> El {
    header_with(s, title, subtitle, p, pad, searchable, None)
}

/// [`header`] with a button at the right of the title.
fn header_with(
    s: &App,
    title: &str,
    subtitle: Option<String>,
    p: &Palette,
    pad: f32,
    searchable: bool,
    action: Option<El>,
) -> El {
    let mut h = col()
        .key("page-header")
        .w_full()
        .px(pad)
        .pt(pad + 4.0)
        .pb(12.0)
        .gap(14.0);
    let mut title_col = col()
        .gap(2.0)
        .child(text(title.to_string()).font(font::HERO).color(p.text));
    if let Some(sub) = subtitle {
        title_col = title_col.child(text(sub).font(font::SMALL).color(p.dim));
    }
    h = h.child(match action {
        Some(action) => row()
            .w_full()
            .gap(10.0)
            .center_y()
            .child(title_col.grow(1.0).min_w(0.0))
            .child(action),
        None => row().w_full().child(title_col),
    });
    if searchable {
        h = h.child(search_field(s, p));
    }
    h
}

fn search_field(s: &App, p: &Palette) -> El {
    let field = text_input(&s.search, font::BODY)
        .key("search")
        .label("Rechercher")
        .placeholder("Titres, artistes, albums…", p.faint)
        .color(p.text)
        .single_line()
        .grow(1.0)
        .on_edit(|s: &mut App| &mut s.search);
    let mut r = row()
        .key("search-box")
        .w_full()
        .max_w(560.0)
        .h(42.0)
        .px(14.0)
        .gap(10.0)
        .center_y()
        .radius(12.0)
        .fill(Color::WHITE.alpha(0.06))
        .child(icon(&icons::SEARCH, 16.0).color(p.dim))
        .child(field);
    if !s.search.text.is_empty() {
        r = r.child(
            el().key("search-clear")
                .role("button")
                .label("Effacer")
                .size(24.0, 24.0)
                .radius(12.0)
                .center()
                .hover_fill(Color::WHITE.alpha(0.1))
                .transition(Transition::scale(0.6).combined(Transition::opacity()))
                .on_press(|s: &mut App| s.search.clear())
                .child(icon(&icons::CLOSE, 12.0).color(p.dim)),
        );
    }
    r
}

pub(super) fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n > 1 { many } else { one })
}

/// The cloud mark that says a title (or an album) is only on a server.
fn cloud(key: String, p: &Palette) -> El {
    icon(&icons::CLOUD, 12.0)
        .key(key)
        .color(p.dim)
        .a11y_hidden()
}

/// A title with the cloud after it when `remote`.
fn title_line(title: String, color: Color, remote: Option<String>, p: &Palette) -> El {
    let title = text(title).font(font::BODY).color(color).truncate();
    match remote {
        None => title,
        Some(key) => row()
            .gap(6.0)
            .center_y()
            .min_w(0.0)
            .child(title.shrink().min_w(0.0))
            .child(cloud(key, p)),
    }
}

/// « Tout » / « Sur l'appareil », at the head of the Albums and Artists pages.
/// Absent while no server's title is in the library (unless it is on, to be
/// switched off).
fn filter_bar(s: &App, scope: &str, p: &Palette, pad: f32) -> Option<El> {
    let any_remote = s.catalogs.values().any(|c| !c.tracks.is_empty());
    if !any_remote && s.library_filter == LibraryFilter::All {
        return None;
    }
    let mut bar = row()
        .key(format!("{scope}/filter"))
        .px(pad)
        .pb(10.0)
        .gap(6.0)
        .center_y()
        .flex_wrap();
    for (id, label, filter) in [
        ("all", "Tout", LibraryFilter::All),
        ("local", "Sur l'appareil", LibraryFilter::Local),
    ] {
        let on = s.library_filter == filter;
        bar = bar.child(
            el().key(format!("{scope}/filter/{id}"))
                .role("radio")
                .label(label)
                .checked(on)
                .px(12.0)
                .h(30.0)
                .center()
                .radius(15.0)
                .fill(if on {
                    p.accent.alpha(0.2)
                } else {
                    Color::WHITE.alpha(0.05)
                })
                .border(
                    1.0,
                    if on {
                        p.accent.alpha(0.5)
                    } else {
                        Color::TRANSPARENT
                    },
                )
                .hover_brightness(1.15)
                .press_scale(0.95)
                .motion(SNAPPY)
                .on_press(move |s: &mut App| s.set_library_filter(filter))
                .child(
                    text(label)
                        .font(font::SMALL)
                        .color(if on { p.accent } else { p.dim }),
                ),
        );
    }
    Some(bar)
}

/// The titles of an album that the library filter lets show.
fn shown_tracks(s: &App, tracks: &[usize]) -> Vec<usize> {
    tracks
        .iter()
        .copied()
        .filter(|&t| s.library_filter == LibraryFilter::All || !s.is_remote(t))
        .collect()
}

// ── Tracks ───────────────────────────────────────────────────────────────────

fn tracks_page(s: &App, p: &Palette, pad: f32) -> El {
    let list = s.filtered();
    let sub = if s.tracks.is_empty() {
        None
    } else {
        Some(plural(s.tracks.len(), "titre", "titres"))
    };
    let mut page = col()
        .key("tracks-page")
        .w_full()
        .pb(24.0)
        .child(header(s, "Titres", sub, p, pad, true));
    if s.tracks.is_empty() {
        return page.child(library_empty(s, p));
    }
    if list.is_empty() {
        return page.child(empty(
            "no-match",
            &icons::SEARCH,
            "Aucun résultat",
            "Essaie un autre titre, artiste ou album.",
            p,
        ));
    }
    let actions = row()
        .key("tracks-actions")
        .px(pad)
        .pb(8.0)
        .gap(10.0)
        .child(pill(
            "play-all",
            Some(&icons::PLAY),
            "Tout lire",
            true,
            p,
            {
                let list = list.clone();
                move |s: &mut App| s.play_list(&list, 0)
            },
        ))
        .child(pill(
            "shuffle-all",
            Some(&icons::SHUFFLE),
            "Aléatoire",
            false,
            p,
            {
                let list = list.clone();
                move |s: &mut App| s.shuffle_list(&list)
            },
        ));
    page = page.child(actions).child(sort_bar(s, p, pad));
    if s.sort == Sort::Folders {
        page.child(folder_rows(s, list, pad, p))
    } else {
        page.child(track_rows("rows", list, pad, true, p))
    }
}

/// Segmented control choosing the library order (kept between launches).
pub fn sort_bar(s: &App, p: &Palette, pad: f32) -> El {
    let mut bar = row()
        .key("sort-bar")
        .px(pad)
        .pb(10.0)
        .gap(6.0)
        .center_y()
        .flex_wrap()
        .child(text("Trier par").font(font::SMALL).color(p.faint).pr(4.0));
    for sort in Sort::ALL {
        let on = s.sort == sort;
        bar = bar.child(
            el().key(format!("sort-{}", sort.label()))
                .role("radio")
                .label(format!("Trier par {}", sort.label().to_lowercase()))
                .checked(on)
                .px(12.0)
                .h(30.0)
                .center()
                .radius(15.0)
                .fill(if on {
                    p.accent.alpha(0.2)
                } else {
                    Color::WHITE.alpha(0.05)
                })
                .border(
                    1.0,
                    if on {
                        p.accent.alpha(0.5)
                    } else {
                        Color::TRANSPARENT
                    },
                )
                .hover_brightness(1.15)
                .press_scale(0.95)
                .motion(SNAPPY)
                .on_press(move |s: &mut App| s.set_sort(sort))
                .child(text(sort.label()).font(font::SMALL).color(if on {
                    p.accent
                } else {
                    p.dim
                })),
        );
    }
    bar
}

enum FolderRow {
    /// Folder name and the position of its first track in the list.
    Header(String, usize),
    /// Position in the track list.
    Track(usize),
}

/// Tracks grouped under their folder, in the order of the tree on disk.
/// Tapping a folder plays from its first track.
fn folder_rows(s: &App, list: Rc<Vec<usize>>, pad: f32, p: &Palette) -> El {
    let mut rows = Vec::with_capacity(list.len() + 16);
    let mut last: Option<String> = None;
    for (pos, &t) in list.iter().enumerate() {
        let folder = s.folder_of(t);
        if last.as_ref() != Some(&folder) {
            rows.push(FolderRow::Header(folder.clone(), pos));
            last = Some(folder);
        }
        rows.push(FolderRow::Track(pos));
    }
    let rows = Rc::new(rows);
    let keys = rows.clone();
    let keys_list = list.clone();
    let p = *p;
    col()
        .key(format!("folder-rows-{}", list.len()))
        .w_full()
        .px(pad - 8.0)
        .growth(GrowthSpec::default())
        .virtual_rows(
            rows.len(),
            60.0,
            move |s: &App, i| {
                Cow::Owned(match &keys[i] {
                    FolderRow::Header(name, _) => format!("dir/{name}"),
                    FolderRow::Track(pos) => format!("rows/{}", s.tracks[keys_list[*pos]].id),
                })
            },
            move |s: &App, i| match &rows[i] {
                FolderRow::Header(name, start) => folder_header(name, *start, &list, &p),
                FolderRow::Track(pos) => track_row(s, &list, *pos, true, &p),
            },
        )
}

fn folder_header(name: &str, start: usize, list: &Rc<Vec<usize>>, p: &Palette) -> El {
    let label = if name.is_empty() {
        "Dossier principal".to_string()
    } else {
        name.to_string()
    };
    let list = list.clone();
    row()
        .key(format!("dir-{name}"))
        .role("button")
        .label(format!("Lire le dossier {label}"))
        .w_full()
        .h(60.0)
        .px(8.0)
        .pt(14.0)
        .gap(10.0)
        .center_y()
        .hover_group()
        .on_press(move |s: &mut App| s.play_list(&list, start))
        .child(icon(&icons::FOLDER, 16.0).color(p.accent))
        .child(
            text(label)
                .font(font::SMALL)
                .color(p.text)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .child(
            el().group_opacity(0.45, 1.0)
                .child(icon(&icons::PLAY, 14.0).color(p.dim)),
        )
        .border_sides([0.0, 0.0, 1.0, 0.0], p.line)
}

/// Virtualized list of tracks; tapping one plays the whole list from there.
fn track_rows(key: &str, list: Rc<Vec<usize>>, pad: f32, with_art: bool, p: &Palette) -> El {
    let keys = list.clone();
    let prefix = key.to_string();
    let p = *p;
    col()
        .key(key.to_string())
        .w_full()
        .px(pad - 8.0)
        .growth(GrowthSpec::default())
        .virtual_rows(
            list.len(),
            60.0,
            move |s: &App, i| Cow::Owned(format!("{prefix}/{}", s.tracks[keys[i]].id)),
            move |s: &App, i| track_row(s, &list, i, with_art, &p),
        )
}

pub fn track_row(s: &App, list: &Rc<Vec<usize>>, pos: usize, with_art: bool, p: &Palette) -> El {
    let ti = list[pos];
    let t = &s.tracks[ti];
    let current = s.current() == Some(ti);
    let title_color = if current { p.accent } else { p.text };
    let list = list.clone();

    let lead: El = if with_art {
        let mut a = el().size(44.0, 44.0).child(artwork(
            s,
            format!("art-{ti}"),
            s.album_of.get(ti).copied(),
            Some(44.0),
            8.0,
            p,
        ));
        if current {
            a = a.child(
                el().absolute(0.0, 0.0)
                    .size(44.0, 44.0)
                    .radius(8.0)
                    .center()
                    .fill(Color::BLACK.alpha(0.45))
                    .transition(Transition::opacity())
                    .child(equalizer(
                        &format!("eq-{ti}"),
                        s.eq_phase,
                        s.player.playing(),
                        p.accent,
                    )),
            );
        }
        a
    } else {
        let n = t
            .track_number
            .map(|n| n.to_string())
            .unwrap_or_else(|| (pos + 1).to_string());
        let inner = if current {
            equalizer(
                &format!("eq-{ti}"),
                s.eq_phase,
                s.player.playing(),
                p.accent,
            )
        } else {
            text(n).font(font::SMALL).color(p.faint)
        };
        el().size(28.0, 44.0).center().child(inner)
    };

    let remote = s.is_remote(ti);
    let meta = if with_art {
        format!("{} · {}", t.artist, t.album)
    } else {
        t.artist.clone()
    };
    row()
        .key(format!("row-{ti}"))
        .role("button")
        .label(format!("{} — {}", t.title, t.artist))
        .w_full()
        .h(60.0)
        .px(8.0)
        .gap(12.0)
        .center_y()
        .radius(12.0)
        .fill(if current {
            p.accent.alpha(0.08)
        } else {
            Color::TRANSPARENT
        })
        .hover_fill(Color::WHITE.alpha(0.05))
        .press_scale(0.985)
        .motion(SNAPPY)
        .opacity(if remote && !s.online { 0.5 } else { 1.0 })
        .on_press(move |s: &mut App| s.play_list(&list, pos))
        // The title's menu: long press (phone) or right click (desktop).
        .on_long_press(move |s: &mut App, _, _| s.open_track_menu(vec![ti], None))
        .on_secondary_press(move |s: &mut App, _, _| s.open_track_menu(vec![ti], None))
        .child(lead)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(3.0)
                .child(title_line(
                    t.title.clone(),
                    title_color,
                    remote.then(|| format!("track/{ti}/cloud")),
                    p,
                ))
                .child(text(meta).font(font::SMALL).color(p.dim).truncate()),
        )
        .child(
            text(
                t.duration
                    .map(|d| fmt_time(d.as_secs_f64()))
                    .unwrap_or_default(),
            )
            .font(font::SMALL)
            .color(p.faint),
        )
}

fn library_empty(s: &App, p: &Palette) -> El {
    if s.access != crate::platform::Access::Granted {
        return super::folders::access_card(s, p);
    }
    if s.scanning || !s.loaded {
        return empty(
            "scanning",
            &icons::REFRESH,
            "Analyse de ta musique…",
            "Les titres apparaissent dès que le dossier est lu.",
            p,
        );
    }
    col()
        .key("lib-empty")
        .w_full()
        .items_center()
        .gap(14.0)
        .child(empty(
            "no-tracks",
            &icons::MUSIC,
            "Aucune musique trouvée",
            "Choisis le dossier où se trouvent tes fichiers audio (mp3, flac, ogg, m4a…).",
            p,
        ))
        .child(pill(
            "open-settings",
            Some(&icons::FOLDER),
            "Choisir un dossier",
            true,
            p,
            |s: &mut App| s.open_browser(),
        ))
}

// ── Albums ───────────────────────────────────────────────────────────────────

/// "Serveurs": opens the personal servers; absent while none is configured.
fn servers_button(s: &App, p: &Palette) -> Option<El> {
    if s.sources.sources().is_empty() {
        return None;
    }
    Some(pill(
        "albums/servers",
        Some(&icons::DOWNLOAD),
        "Serveurs",
        false,
        p,
        |s: &mut App| s.open_servers(),
    ))
}

fn albums_page(s: &App, p: &Palette, pad: f32, width: f32) -> El {
    if s.sort == Sort::Folders && !s.folders.is_empty() {
        return folder_albums_page(s, p, pad, width);
    }
    let albums = s.filtered_albums();
    let sub = (!s.albums.is_empty()).then(|| plural(s.albums.len(), "album", "albums"));
    let mut page = col()
        .key("albums-page")
        .w_full()
        .pb(24.0)
        .child(header_with(
            s,
            "Albums",
            sub,
            p,
            pad,
            true,
            servers_button(s, p),
        ));
    if s.tracks.is_empty() {
        return page.child(library_empty(s, p));
    }
    page = page.children(filter_bar(s, "albums", p, pad));
    if albums.is_empty() {
        return page.child(empty(
            "no-match",
            &icons::SEARCH,
            "Aucun album",
            "Rien ne correspond à ta recherche.",
            p,
        ));
    }
    page.child(sort_bar(s, p, pad))
        .child(album_grid(s, "album-grid", &albums, p, pad, width))
}

fn album_grid(s: &App, key: &str, albums: &[usize], p: &Palette, pad: f32, width: f32) -> El {
    let min = if width < 500.0 { 140.0 } else { 170.0 };
    let mut grid = el()
        .key(key.to_string())
        .w_full()
        .px(pad)
        .gap(18.0)
        .auto_fill_columns(min);
    for (n, &a) in albums.iter().enumerate() {
        grid = grid.child(album_card(s, a, n, p));
    }
    grid
}

fn album_card(s: &App, a: usize, n: usize, p: &Palette) -> El {
    let al = &s.albums[a];
    let sub = match al.year {
        Some(y) => format!("{} · {y}", al.artist),
        None => al.artist.clone(),
    };
    col()
        .key(format!("album-{}", al.key))
        .role("button")
        .label(format!("{} — {}", al.title, al.artist))
        .gap(8.0)
        .min_w(0.0)
        .opacity(if !al.has_local && !s.online { 0.5 } else { 1.0 })
        .hover_scale(1.03)
        .press_scale(0.96)
        .motion(SNAPPY)
        .transition(Transition::opacity().combined(Transition::offset(0.0, 16.0)))
        .transition_motion(
            rune::Spring::new(0.4 + (n.min(12) as f32) * 0.03, 0.1),
            SNAPPY,
        )
        .on_press(move |s: &mut App| s.go(View::Album(a)))
        .child(
            artwork(s, format!("acover-{a}"), Some(a), None, 14.0, p).shadow(
                8.0,
                24.0,
                Color::BLACK.alpha(0.35),
            ),
        )
        .child(
            col()
                .gap(2.0)
                .min_w(0.0)
                .child(title_line(
                    al.title.clone(),
                    p.text,
                    (!al.has_local).then(|| format!("album/{a}/cloud")),
                    p,
                ))
                .child(text(sub).font(font::SMALL).color(p.dim).truncate()),
        )
}

// ── Folders as albums ────────────────────────────────────────────────────────

/// "Dossiers" order: each folder of the music folder is an album.
fn folder_albums_page(s: &App, p: &Palette, pad: f32, width: f32) -> El {
    let root = &s.folders[0];
    let folders = s.filtered_folders(0);
    let sub = (!root.children.is_empty()).then(|| plural(root.children.len(), "album", "albums"));
    let mut page = col()
        .key("albums-page")
        .w_full()
        .pb(24.0)
        .child(header_with(
            s,
            "Albums",
            sub,
            p,
            pad,
            true,
            servers_button(s, p),
        ));
    if s.tracks.is_empty() {
        return page.child(library_empty(s, p));
    }
    let loose = loose_tracks(s, 0);
    // The servers' albums with nothing on the device, after the folders.
    let remote_albums: Vec<usize> = s
        .filtered_albums()
        .into_iter()
        .filter(|&a| !s.albums[a].has_local)
        .collect();
    page = page.children(filter_bar(s, "albums", p, pad));
    if folders.is_empty() && loose.is_empty() && remote_albums.is_empty() {
        return page.child(empty(
            "no-match",
            &icons::SEARCH,
            "Aucun album",
            "Rien ne correspond à ta recherche.",
            p,
        ));
    }
    page = page.child(sort_bar(s, p, pad)).child(folder_grid(
        s,
        "folder-grid",
        &folders,
        p,
        pad,
        width,
    ));
    if !remote_albums.is_empty() {
        page = page.child(album_grid(
            s,
            "remote-album-grid",
            &remote_albums,
            p,
            pad,
            width,
        ));
    }
    if !loose.is_empty() {
        page = page
            .child(section_title("loose-title", "Hors album", p, pad))
            .child(track_rows("loose-rows", Rc::new(loose), pad, true, p));
    }
    page
}

/// Tracks directly inside folder `f` matching the search.
fn loose_tracks(s: &App, f: usize) -> Vec<usize> {
    let q = s.query();
    s.folders[f]
        .tracks
        .iter()
        .copied()
        .filter(|&t| q.is_empty() || s.haystack[t].contains(&q))
        .collect()
}

fn section_title(key: &str, label: &str, p: &Palette, pad: f32) -> El {
    el().key(key.to_string())
        .px(pad)
        .pt(22.0)
        .pb(8.0)
        .child(text(label.to_string()).font(font::H2).color(p.text))
}

fn folder_grid(s: &App, key: &str, folders: &[usize], p: &Palette, pad: f32, width: f32) -> El {
    let min = if width < 500.0 { 140.0 } else { 170.0 };
    let mut grid = el()
        .key(key.to_string())
        .w_full()
        .px(pad)
        .gap(18.0)
        .auto_fill_columns(min);
    for (n, &f) in folders.iter().enumerate() {
        grid = grid.child(folder_card(s, f, n, p));
    }
    grid
}

/// "3 sous-albums · 24 titres".
fn folder_info(s: &App, f: usize) -> String {
    let node = &s.folders[f];
    let titles = plural(node.all.len(), "titre", "titres");
    if node.children.is_empty() {
        titles
    } else {
        format!(
            "{} · {titles}",
            plural(node.children.len(), "sous-album", "sous-albums")
        )
    }
}

fn folder_card(s: &App, f: usize, n: usize, p: &Palette) -> El {
    let node = &s.folders[f];
    let cover = node.all.first().and_then(|&t| s.album_of.get(t).copied());
    col()
        .key(format!("folder-{f}"))
        .role("button")
        .label(node.name.clone())
        .gap(8.0)
        .min_w(0.0)
        .hover_scale(1.03)
        .press_scale(0.96)
        .motion(SNAPPY)
        .transition(Transition::opacity().combined(Transition::offset(0.0, 16.0)))
        .transition_motion(
            rune::Spring::new(0.4 + (n.min(12) as f32) * 0.03, 0.1),
            SNAPPY,
        )
        .on_press(move |s: &mut App| s.go(View::Folder(f)))
        .child(
            artwork(s, format!("fcover-{f}"), cover, None, 14.0, p).shadow(
                8.0,
                24.0,
                Color::BLACK.alpha(0.35),
            ),
        )
        .child(
            col()
                .gap(2.0)
                .min_w(0.0)
                .child(
                    text(node.name.clone())
                        .font(font::BODY)
                        .color(p.text)
                        .truncate(),
                )
                .child(
                    text(folder_info(s, f))
                        .font(font::SMALL)
                        .color(p.dim)
                        .truncate(),
                ),
        )
}

/// A folder: its sub-albums, then the tracks directly inside it.
fn folder_page(s: &App, f: usize, p: &Palette, pad: f32, wide: bool, width: f32) -> El {
    let Some(node) = s.folders.get(f) else {
        return col().key("folder-gone").child(back_bar(p, pad));
    };
    let all: Rc<Vec<usize>> = Rc::new(node.all.clone());
    let total: f64 = node
        .all
        .iter()
        .filter_map(|&t| s.tracks[t].duration)
        .map(|d| d.as_secs_f64())
        .sum();
    let label = if node.parent == Some(0) {
        "ALBUM"
    } else {
        "SOUS-ALBUM"
    };
    let mut titles = col()
        .gap(6.0)
        .min_w(0.0)
        .shrink()
        .child(text(label).font(font::NAV).color(p.accent))
        .child(text(node.name.clone()).font(font::H1).color(p.text).wrap());
    if let Some(parent) = node.parent.filter(|&pa| pa != 0) {
        titles = titles.child(
            text(s.folders[parent].name.clone())
                .font(font::BODY)
                .color(p.dim)
                .role("link")
                .on_press(move |s: &mut App| s.go(View::Folder(parent))),
        );
    }
    titles = titles
        .child(
            text(format!("{} · {}", folder_info(s, f), fmt_time(total)))
                .font(font::SMALL)
                .color(p.faint),
        )
        .child(
            row()
                .pt(10.0)
                .gap(10.0)
                .child(pill(
                    "folder-play",
                    Some(&icons::PLAY),
                    "Lecture",
                    true,
                    p,
                    {
                        let all = all.clone();
                        move |s: &mut App| s.play_list(&all, 0)
                    },
                ))
                .child(pill(
                    "folder-shuffle",
                    Some(&icons::SHUFFLE),
                    "Aléatoire",
                    false,
                    p,
                    {
                        let all = all.clone();
                        move |s: &mut App| s.shuffle_list(&all)
                    },
                )),
        );
    let cover_size = if wide { 220.0 } else { 200.0 };
    let cover_album = node.all.first().and_then(|&t| s.album_of.get(t).copied());
    let cover = artwork(
        s,
        format!("folder-hero-{f}"),
        cover_album,
        Some(cover_size),
        18.0,
        p,
    )
    .shadow(14.0, 40.0, Color::BLACK.alpha(0.5));
    let hero = if wide {
        row()
            .w_full()
            .gap(28.0)
            .items_end()
            .child(cover)
            .child(titles)
    } else {
        col()
            .w_full()
            .gap(18.0)
            .items_center()
            .child(cover)
            .child(titles.items_center())
    };
    let mut page = col()
        .key(format!("folder-page-{f}"))
        .w_full()
        .pb(24.0)
        .transition(Transition::opacity().combined(Transition::offset(24.0, 0.0)))
        .child(back_bar(p, pad))
        .child(col().w_full().px(pad).pb(20.0).child(hero));
    if !node.children.is_empty() {
        page = page
            .child(section_title("sub-title", "Sous-albums", p, pad))
            .child(folder_grid(s, "sub-grid", &node.children, p, pad, width));
    }
    if !node.tracks.is_empty() {
        if !node.children.is_empty() {
            page = page.child(section_title("own-title", "Titres", p, pad));
        }
        page = page.child(track_rows(
            "folder-rows",
            Rc::new(node.tracks.clone()),
            pad,
            false,
            p,
        ));
    }
    page
}

fn album_page(s: &App, a: usize, p: &Palette, pad: f32, wide: bool) -> El {
    let al = &s.albums[a];
    let list: Rc<Vec<usize>> = Rc::new(shown_tracks(s, &al.tracks));
    let total: f64 = list
        .iter()
        .filter_map(|&t| s.tracks[t].duration)
        .map(|d| d.as_secs_f64())
        .sum();
    // The first server's title: its album is what « Télécharger » fetches.
    let download = al
        .tracks
        .iter()
        .filter_map(|&t| s.remote_track(t))
        .filter(|r| s.can_download(&r.r#ref.source))
        .find_map(|r| Some((r.r#ref.source.clone(), r.album_id.clone()?)));
    let mut info = format!(
        "{} · {}",
        plural(list.len(), "titre", "titres"),
        fmt_time(total)
    );
    if let Some(y) = al.year {
        info = format!("{y} · {info}");
    }
    let cover_size = if wide { 220.0 } else { 200.0 };
    let titles = col()
        .gap(6.0)
        .min_w(0.0)
        .shrink()
        .child(text("ALBUM").font(font::NAV).color(p.accent))
        .child(text(al.title.clone()).font(font::H1).color(p.text).wrap())
        .child(
            text(al.artist.clone())
                .font(font::BODY)
                .color(p.dim)
                .role("link")
                .on_press({
                    let name = al.artist.clone();
                    move |s: &mut App| {
                        if let Some(i) = s.artists.iter().position(|x| x.name == name) {
                            s.go(View::Artist(i));
                        }
                    }
                }),
        )
        .child(text(info).font(font::SMALL).color(p.faint))
        .child(
            row()
                .pt(10.0)
                .gap(10.0)
                .flex_wrap()
                .child(pill(
                    "album-play",
                    Some(&icons::PLAY),
                    "Lecture",
                    true,
                    p,
                    {
                        let list = list.clone();
                        move |s: &mut App| s.play_list(&list, 0)
                    },
                ))
                .child(pill(
                    "album-shuffle",
                    Some(&icons::SHUFFLE),
                    "Aléatoire",
                    false,
                    p,
                    {
                        let list = list.clone();
                        move |s: &mut App| s.shuffle_list(&list)
                    },
                ))
                .child(pill(
                    "album/enqueue",
                    Some(&icons::QUEUE),
                    "Ajouter à la file",
                    false,
                    p,
                    {
                        let list = list.clone();
                        move |s: &mut App| s.enqueue(&list)
                    },
                ))
                .child(pill(
                    "album/playlist",
                    None,
                    "Ajouter à une playlist",
                    false,
                    p,
                    {
                        let list = list.clone();
                        move |s: &mut App| s.open_playlist_picker(list.to_vec())
                    },
                ))
                .children(download.map(|(source, item)| {
                    pill(
                        "album/download",
                        Some(&icons::DOWNLOAD),
                        "Télécharger",
                        false,
                        p,
                        move |s: &mut App| {
                            let album = RemoteRef {
                                source: source.clone(),
                                item: item.clone(),
                            };
                            s.download_album(source.clone(), album)
                        },
                    )
                }))
                .child(pill(
                    "album/artist",
                    None,
                    "Artiste de l'album",
                    false,
                    p,
                    move |s: &mut App| s.open_album_artist_sheet(a),
                )),
        );
    let cover = artwork(
        s,
        format!("album-hero-{a}"),
        Some(a),
        Some(cover_size),
        18.0,
        p,
    )
    .shadow(14.0, 40.0, Color::BLACK.alpha(0.5));
    let hero = if wide {
        row()
            .w_full()
            .gap(28.0)
            .items_end()
            .child(cover)
            .child(titles)
    } else {
        col()
            .w_full()
            .gap(18.0)
            .items_center()
            .child(cover)
            .child(titles.items_center())
    };
    col()
        .key(format!("album-page-{a}"))
        .w_full()
        .pb(24.0)
        .transition(Transition::opacity().combined(Transition::offset(24.0, 0.0)))
        .child(back_bar(p, pad))
        .child(col().w_full().px(pad).pb(20.0).child(hero))
        .child(track_rows("album-rows", list, pad, false, p))
}

pub(super) fn back_bar(p: &Palette, pad: f32) -> El {
    row().key("back-bar").w_full().px(pad - 8.0).pt(12.0).child(
        row()
            .key("back")
            .role("button")
            .label("Retour")
            .h(36.0)
            .px(10.0)
            .gap(4.0)
            .center_y()
            .radius(18.0)
            .hover_fill(Color::WHITE.alpha(0.08))
            .press_scale(0.94)
            .motion(SNAPPY)
            .on_press(|s: &mut App| s.back())
            .child(icon(&icons::CHEVRON_LEFT, 18.0).color(p.dim))
            .child(text("Retour").font(font::SMALL).color(p.dim)),
    )
}

// ── Artists ──────────────────────────────────────────────────────────────────

fn artists_page(s: &App, p: &Palette, pad: f32) -> El {
    let artists = s.filtered_artists();
    let sub = (!s.artists.is_empty()).then(|| plural(s.artists.len(), "artiste", "artistes"));
    let mut page = col()
        .key("artists-page")
        .w_full()
        .pb(24.0)
        .child(header(s, "Artistes", sub, p, pad, true));
    if s.tracks.is_empty() {
        return page.child(library_empty(s, p));
    }
    page = page.children(filter_bar(s, "artists", p, pad));
    if artists.is_empty() {
        return page.child(empty(
            "no-match",
            &icons::SEARCH,
            "Aucun artiste",
            "Rien ne correspond à ta recherche.",
            p,
        ));
    }
    let mut list = col().key("artist-list").w_full().px(pad - 8.0).gap(2.0);
    for i in artists {
        let ar = &s.artists[i];
        let info = format!(
            "{} · {}",
            plural(ar.albums.len(), "album", "albums"),
            plural(ar.track_count, "titre", "titres")
        );
        list = list.child(
            row()
                .key(format!("artist-{}", ar.name))
                .role("button")
                .label(ar.name.clone())
                .w_full()
                .h(68.0)
                .px(8.0)
                .gap(14.0)
                .center_y()
                .radius(14.0)
                .hover_fill(Color::WHITE.alpha(0.05))
                .press_scale(0.985)
                .motion(SNAPPY)
                .on_press(move |s: &mut App| s.go(View::Artist(i)))
                .child(artwork(
                    s,
                    format!("artist-art-{i}"),
                    ar.albums.first().copied(),
                    Some(52.0),
                    26.0,
                    p,
                ))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(3.0)
                        .child(
                            text(ar.name.clone())
                                .font(font::BODY)
                                .color(p.text)
                                .truncate(),
                        )
                        .child(text(info).font(font::SMALL).color(p.dim)),
                ),
        );
    }
    page = page.child(list);
    page
}

fn artist_page(s: &App, i: usize, p: &Palette, pad: f32, width: f32) -> El {
    let ar = &s.artists[i];
    let albums: Vec<usize> = ar
        .albums
        .iter()
        .copied()
        .filter(|&a| s.album_shown(a))
        .collect();
    let all: Rc<Vec<usize>> = Rc::new(
        albums
            .iter()
            .flat_map(|&a| shown_tracks(s, &s.albums[a].tracks))
            .collect(),
    );
    let hero = row()
        .w_full()
        .px(pad)
        .pb(18.0)
        .gap(18.0)
        .center_y()
        .child(
            artwork(
                s,
                format!("artist-hero-{i}"),
                ar.albums.first().copied(),
                Some(96.0),
                48.0,
                p,
            )
            .shadow(10.0, 30.0, Color::BLACK.alpha(0.45)),
        )
        .child(
            col()
                .gap(4.0)
                .shrink()
                .min_w(0.0)
                .child(text("ARTISTE").font(font::NAV).color(p.accent))
                .child(text(ar.name.clone()).font(font::H1).color(p.text).wrap())
                .child(
                    text(format!(
                        "{} · {}",
                        plural(albums.len(), "album", "albums"),
                        plural(all.len(), "titre", "titres")
                    ))
                    .font(font::SMALL)
                    .color(p.dim),
                ),
        );
    let actions = row()
        .px(pad)
        .pb(18.0)
        .gap(10.0)
        .child(pill(
            "artist-play",
            Some(&icons::PLAY),
            "Lecture",
            true,
            p,
            {
                let all = all.clone();
                move |s: &mut App| s.play_list(&all, 0)
            },
        ))
        .child(pill(
            "artist-shuffle",
            Some(&icons::SHUFFLE),
            "Aléatoire",
            false,
            p,
            {
                let all = all.clone();
                move |s: &mut App| s.shuffle_list(&all)
            },
        ));
    col()
        .key(format!("artist-page-{i}"))
        .w_full()
        .pb(24.0)
        .transition(Transition::opacity().combined(Transition::offset(24.0, 0.0)))
        .child(back_bar(p, pad))
        .child(hero)
        .child(actions)
        .child(text("Albums").font(font::H2).color(p.text).px(pad).pb(12.0))
        .child(album_grid(s, "artist-albums", &albums, p, pad, width))
}
