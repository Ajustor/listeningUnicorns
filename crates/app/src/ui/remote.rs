//! A server's pages: its artists (and search), an artist's albums, an album's
//! titles, with the download buttons and the "Téléchargé" badges.

use std::borrow::Cow;
use std::rc::Rc;

use domain::entities::source::{RemoteAlbum, RemoteArtist, RemoteRef, RemoteTrack, SourceId};
use rune::{Color, El, GrowthSpec, Transition, col, el, icon, row, text, text_input};

use super::library::{back_bar, plural};
use super::theme::{Palette, SMOOTH, SNAPPY, font};
use super::widgets::{artwork_image, empty, icon_button, pill};
use crate::icons;
use crate::state::{App, RemoteSection, View, fmt_time};

/// The page of the current server view.
pub fn page(s: &App, p: &Palette, pad: f32, wide: bool) -> El {
    match &s.view {
        View::Remote(id) => server_page(s, id, p, pad),
        View::RemoteArtist(id, artist) => artist_page(s, id, artist, p, pad),
        View::RemoteAlbum(id, album) => album_page(s, id, album, p, pad, wide),
        _ => el().key("remote/none"),
    }
}

/// Loading, or the error with its retry button, in place of a list.
fn status(s: &App, p: &Palette) -> Option<El> {
    if let Some(msg) = &s.remote.error {
        return Some(
            col()
                .key("remote/error")
                .w_full()
                .py(48.0)
                .gap(14.0)
                .items_center()
                .child(
                    text(msg.clone())
                        .font(font::BODY)
                        .color(p.dim)
                        .wrap()
                        .max_w(360.0),
                )
                .child(pill(
                    "remote/retry",
                    Some(&icons::REFRESH),
                    "Réessayer",
                    true,
                    p,
                    |s: &mut App| s.load_remote(),
                )),
        );
    }
    s.remote.loading.then(|| {
        empty(
            "remote/loading",
            &icons::REFRESH,
            "Chargement…",
            "Le serveur répond.",
            p,
        )
    })
}

fn source_name(s: &App, id: &SourceId) -> String {
    s.sources
        .sources()
        .iter()
        .find(|src| &src.id == id)
        .map(|src| src.name.clone())
        .unwrap_or_default()
}

fn section_title(key: &str, label: &str, p: &Palette, pad: f32) -> El {
    el().key(key.to_string())
        .px(pad)
        .pt(22.0)
        .pb(8.0)
        .child(text(label.to_string()).font(font::H2).color(p.text))
}

/// A section's title in the search results: a tap folds it.
fn fold_title(s: &App, section: RemoteSection, p: &Palette, pad: f32) -> El {
    let folded = s.remote.folded.contains(&section);
    el().w_full().px(pad - 8.0).pt(14.0).child(
        row()
            .key(format!("remote/fold/{}", section.id()))
            .role("button")
            .label(format!(
                "{} {}",
                if folded { "Déplier" } else { "Replier" },
                section.label()
            ))
            .w_full()
            .h(44.0)
            .px(8.0)
            .gap(10.0)
            .center_y()
            .radius(12.0)
            .hover_fill(Color::WHITE.alpha(0.05))
            .on_press(move |s: &mut App| s.toggle_remote_section(section))
            .child(text(section.label()).font(font::H2).color(p.text))
            .child(
                text(s.remote.count(section).to_string())
                    .font(font::SMALL)
                    .color(p.dim),
            )
            .child(el().grow(1.0))
            .child(
                icon(
                    if folded {
                        &icons::CHEVRON_RIGHT
                    } else {
                        &icons::CHEVRON_DOWN
                    },
                    18.0,
                )
                .color(p.dim),
            ),
    )
}

/// Tout, Titres, Albums, Artistes: what the results show.
fn filter_row(s: &App, p: &Palette) -> El {
    let mut r = row().key("remote/filters").gap(8.0).flex_wrap().child(pill(
        "remote/filter/all",
        None,
        "Tout",
        s.remote.filter.is_none(),
        p,
        |s: &mut App| s.remote.filter = None,
    ));
    for section in RemoteSection::ALL {
        r = r.child(pill(
            &format!("remote/filter/{}", section.id()),
            None,
            section.label(),
            s.remote.filter == Some(section),
            p,
            move |s: &mut App| s.remote.filter = Some(section),
        ));
    }
    r
}

// ── Server: artists and search ───────────────────────────────────────────────

fn search_box(s: &App, p: &Palette) -> El {
    let field = text_input(&s.remote.query, font::BODY)
        .key("remote/search-field")
        .label("Rechercher sur le serveur")
        .placeholder("Titres, artistes, albums…", p.faint)
        .color(p.text)
        .single_line()
        .grow(1.0)
        .on_edit(|s: &mut App| &mut s.remote.query)
        .on_submit(|s: &mut App, _| s.search_remote());
    let mut r = row()
        .key("remote/search-box")
        .w_full()
        .max_w(560.0)
        .h(42.0)
        .px(14.0)
        .gap(10.0)
        .center_y()
        .radius(12.0)
        .fill(Color::WHITE.alpha(0.06))
        .child(
            el().key("remote/search")
                .role("button")
                .label("Rechercher")
                .size(24.0, 24.0)
                .center()
                .on_press(|s: &mut App| s.search_remote())
                .child(icon(&icons::SEARCH, 16.0).color(p.dim)),
        )
        .child(field);
    if !s.remote.query.text.is_empty() {
        r = r.child(
            el().key("remote/search-clear")
                .role("button")
                .label("Effacer")
                .size(24.0, 24.0)
                .radius(12.0)
                .center()
                .hover_fill(Color::WHITE.alpha(0.1))
                .transition(Transition::scale(0.6).combined(Transition::opacity()))
                .on_press(|s: &mut App| s.clear_remote_search())
                .child(icon(&icons::CLOSE, 12.0).color(p.dim)),
        );
    }
    r
}

fn server_page(s: &App, id: &SourceId, p: &Palette, pad: f32) -> El {
    let discovery = s
        .sources
        .sources()
        .iter()
        .any(|src| &src.id == id && crate::state::discovery(&src.kind));
    let searching = !s.remote.query.text.trim().is_empty();
    let header = col()
        .key("page-header")
        .w_full()
        .px(pad)
        .pt(12.0)
        .pb(12.0)
        .gap(14.0)
        .child(
            col()
                .gap(2.0)
                .child(
                    text(source_name(s, id))
                        .font(font::HERO)
                        .color(p.text)
                        .truncate(),
                )
                .child(
                    text(if discovery { "Catalogue" } else { "Serveur" })
                        .font(font::SMALL)
                        .color(p.dim),
                ),
        )
        .child(search_box(s, p))
        .children(searching.then(|| filter_row(s, p)));
    let mut page = col()
        .key("remote-page")
        .w_full()
        .pb(24.0)
        .transition(Transition::opacity().combined(Transition::offset(24.0, 0.0)))
        .child(back_bar(p, pad))
        .child(header);
    if let Some(st) = status(s, p) {
        return page.child(st);
    }
    let r = &s.remote;
    let shown = |section| r.count(section) > 0 && r.filter.is_none_or(|f| !searching || f == section);
    if !RemoteSection::ALL.into_iter().any(shown) {
        return page.child(if searching {
            empty(
                "remote/no-match",
                &icons::SEARCH,
                "Aucun résultat",
                "Rien ne correspond sur ce serveur.",
                p,
            )
        } else {
            empty(
                "remote/no-artist",
                &icons::ARTIST,
                "Aucun artiste",
                "Ce serveur n'a pas encore de musique.",
                p,
            )
        });
    }
    // A single section asked for needs no title, and is never folded.
    let titled = searching && r.filter.is_none();
    let open = |section| !titled || !r.folded.contains(&section);
    if shown(RemoteSection::Artists) {
        if titled {
            page = page.child(fold_title(s, RemoteSection::Artists, p, pad));
        }
        if open(RemoteSection::Artists) {
            page = page.child(artist_rows(id, r.artists.len(), pad, p));
        }
    }
    if shown(RemoteSection::Albums) {
        if titled {
            page = page.child(fold_title(s, RemoteSection::Albums, p, pad));
        } else if !searching {
            page = page.child(section_title(
                "remote/albums-title",
                if !discovery {
                    "Albums"
                } else if s.can_download(id) {
                    "Populaires"
                } else {
                    // YouTube Music opens on its new releases.
                    "Nouveautés"
                },
                p,
                pad,
            ));
        }
        if open(RemoteSection::Albums) {
            page = page.child(album_rows(s, id, &r.albums, pad, p));
        }
    }
    if shown(RemoteSection::Tracks) {
        if titled {
            page = page.child(fold_title(s, RemoteSection::Tracks, p, pad));
        }
        if open(RemoteSection::Tracks) {
            // A tap plays the results from there.
            let queue = s.streams_from(id).then(|| Rc::new(r.tracks.clone()));
            page = page.child(track_rows(s, id, &r.tracks, queue, pad, true, p));
        }
    }
    page
}

/// The artists, virtualized: a library can hold thousands.
fn artist_rows(id: &SourceId, n: usize, pad: f32, p: &Palette) -> El {
    let row_src = id.clone();
    let p = *p;
    col()
        .key("remote/artist-list")
        .w_full()
        .px(pad - 8.0)
        .growth(GrowthSpec::default())
        .virtual_rows(
            n,
            68.0,
            move |s: &App, i| {
                Cow::Owned(format!(
                    "remote/row/artist/{}",
                    s.remote.artists[i].r#ref.item
                ))
            },
            move |s: &App, i| artist_row(s, &row_src, &s.remote.artists[i], &p),
        )
}

fn artist_row(s: &App, id: &SourceId, a: &RemoteArtist, p: &Palette) -> El {
    let item = a.r#ref.item.clone();
    let (open_id, open_ref) = (id.clone(), a.r#ref.clone());
    let (all_id, all_ref) = (id.clone(), a.r#ref.clone());
    // Jamendo gives no count: nothing is shown rather than « 0 albums ».
    let info = if a.album_count > 0 {
        plural(a.album_count as usize, "album", "albums")
    } else {
        String::new()
    };
    // The press areas are siblings: a pressable parent would swallow its buttons' taps.
    row()
        .key(format!("remote/row/artist/{item}"))
        .w_full()
        .h(68.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(14.0)
        .child(
            row()
                .key(format!("remote/artist/{item}"))
                .role("button")
                .label(a.name.clone())
                .grow(1.0)
                .min_w(0.0)
                .h(68.0)
                .gap(14.0)
                .center_y()
                .radius(14.0)
                .hover_fill(Color::WHITE.alpha(0.05))
                .press_scale(0.985)
                .motion(SNAPPY)
                .on_press(move |s: &mut App| {
                    s.go(View::RemoteArtist(open_id.clone(), open_ref.clone()))
                })
                .child(
                    el().size(52.0, 52.0)
                        .radius(26.0)
                        .center()
                        .fill(Color::WHITE.alpha(0.06))
                        .child(icon(&icons::ARTIST, 22.0).color(p.dim)),
                )
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(3.0)
                        .child(
                            text(a.name.clone())
                                .font(font::BODY)
                                .color(p.text)
                                .truncate(),
                        )
                        .child(text(info).font(font::SMALL).color(p.dim)),
                ),
        )
        .children(s.can_download(id).then(|| icon_button(
            format!("remote/download/artist/{item}"),
            &icons::DOWNLOAD,
            18.0,
            p.dim,
            "Tout télécharger",
            move |s: &mut App| s.download_artist(all_id.clone(), all_ref.clone()),
        )))
}

// ── Artist: albums ───────────────────────────────────────────────────────────

fn artist_page(s: &App, id: &SourceId, artist: &RemoteRef, p: &Palette, pad: f32) -> El {
    let name = s
        .remote
        .albums
        .first()
        .map(|a| a.artist.clone())
        .unwrap_or_else(|| "Artiste".to_string());
    let (all_id, all_ref) = (id.clone(), artist.clone());
    let hero = row()
        .w_full()
        .px(pad)
        .pb(18.0)
        .gap(18.0)
        .center_y()
        .child(
            el().size(96.0, 96.0)
                .radius(48.0)
                .center()
                .fill(Color::WHITE.alpha(0.06))
                .child(icon(&icons::ARTIST, 40.0).color(p.dim)),
        )
        .child(
            col()
                .gap(4.0)
                .shrink()
                .min_w(0.0)
                .child(text("ARTISTE").font(font::NAV).color(p.accent))
                .child(text(name).font(font::H1).color(p.text).wrap())
                .child(
                    text(plural(s.remote.albums.len(), "album", "albums"))
                        .font(font::SMALL)
                        .color(p.dim),
                ),
        );
    let actions = s.can_download(id).then(|| {
        row().px(pad).pb(18.0).gap(10.0).child(pill(
            &format!("remote/download/artist/{}", artist.item),
            Some(&icons::DOWNLOAD),
            "Tout télécharger",
            true,
            p,
            move |s: &mut App| s.download_artist(all_id.clone(), all_ref.clone()),
        ))
    });
    let mut page = col()
        .key(format!("remote-artist-page-{}", artist.item))
        .w_full()
        .pb(24.0)
        .transition(Transition::opacity().combined(Transition::offset(24.0, 0.0)))
        .child(back_bar(p, pad))
        .child(hero)
        .children(actions);
    if let Some(st) = status(s, p) {
        return page.child(st);
    }
    if s.remote.albums.is_empty() {
        return page.child(empty(
            "remote/no-album",
            &icons::DISC,
            "Aucun album",
            "Cet artiste n'a pas d'album sur le serveur.",
            p,
        ));
    }
    page = page.child(album_rows(s, id, &s.remote.albums, pad, p));
    page
}

fn remote_cover(
    s: &App,
    key: String,
    source: &SourceId,
    cover: Option<&String>,
    size: Option<f32>,
    radius: f32,
    p: &Palette,
) -> El {
    let seed = cover.map(String::len);
    let image = cover.and_then(|c| s.remote_cover(source, c));
    artwork_image(key, seed, image, size, radius, p)
}

fn album_rows(s: &App, id: &SourceId, albums: &[RemoteAlbum], pad: f32, p: &Palette) -> El {
    let mut list = col()
        .key("remote/album-list")
        .w_full()
        .px(pad - 8.0)
        .gap(2.0);
    for a in albums {
        list = list.child(album_row(s, id, a, p));
    }
    list
}

fn album_row(s: &App, id: &SourceId, a: &RemoteAlbum, p: &Palette) -> El {
    let item = a.r#ref.item.clone();
    let (open_id, open_ref) = (id.clone(), a.r#ref.clone());
    let (all_id, all_ref) = (id.clone(), a.r#ref.clone());
    let mut info = a.artist.clone();
    if let Some(y) = a.year {
        info = format!("{info} · {y}");
    }
    if a.track_count > 0 {
        info = format!(
            "{info} · {}",
            plural(a.track_count as usize, "titre", "titres")
        );
    }
    row()
        .key(format!("remote/row/album/{item}"))
        .w_full()
        .h(68.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(14.0)
        .child(
            row()
                .key(format!("remote/album/{item}"))
                .role("button")
                .label(format!("{} — {}", a.title, a.artist))
                .grow(1.0)
                .min_w(0.0)
                .h(68.0)
                .gap(14.0)
                .center_y()
                .radius(14.0)
                .hover_fill(Color::WHITE.alpha(0.05))
                .press_scale(0.985)
                .motion(SNAPPY)
                .on_press(move |s: &mut App| {
                    s.go(View::RemoteAlbum(open_id.clone(), open_ref.clone()))
                })
                .child(remote_cover(
                    s,
                    format!("remote/cover/{item}"),
                    id,
                    a.cover.as_ref(),
                    Some(52.0),
                    10.0,
                    p,
                ))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(3.0)
                        .child(
                            text(a.title.clone())
                                .font(font::BODY)
                                .color(p.text)
                                .truncate(),
                        )
                        .child(text(info).font(font::SMALL).color(p.dim).truncate()),
                ),
        )
        .children(s.can_download(id).then(|| icon_button(
            format!("remote/download/album/{item}"),
            &icons::DOWNLOAD,
            18.0,
            p.dim,
            "Télécharger l'album",
            move |s: &mut App| s.download_album(all_id.clone(), all_ref.clone()),
        )))
}

// ── Album: titles ────────────────────────────────────────────────────────────

fn album_page(s: &App, id: &SourceId, album: &RemoteRef, p: &Palette, pad: f32, wide: bool) -> El {
    let tracks = &s.remote.tracks;
    let first = tracks.first();
    let title = first.map(|t| t.album.clone()).unwrap_or_default();
    let artist = first.map(|t| t.artist.clone()).unwrap_or_default();
    let total: f64 = tracks
        .iter()
        .filter_map(|t| t.duration)
        .map(|d| d.as_secs_f64())
        .sum();
    let done = tracks.iter().filter(|t| s.downloaded(&t.r#ref)).count();
    let refs: Vec<RemoteRef> = tracks.iter().map(|t| t.r#ref.clone()).collect();

    let mut titles = col()
        .gap(6.0)
        .min_w(0.0)
        .shrink()
        .child(text("ALBUM").font(font::NAV).color(p.accent))
        .child(text(title).font(font::H1).color(p.text).wrap())
        .child(text(artist).font(font::BODY).color(p.dim));
    if !tracks.is_empty() {
        titles = titles.child(
            text(if s.can_download(id) {
                format!(
                    "{} · {} · {done} téléchargé{}",
                    plural(tracks.len(), "titre", "titres"),
                    fmt_time(total),
                    if done > 1 { "s" } else { "" }
                )
            } else {
                format!(
                    "{} · {}",
                    plural(tracks.len(), "titre", "titres"),
                    fmt_time(total)
                )
            })
            .font(font::SMALL)
            .color(p.faint),
        );
    }
    let mut actions = row().pt(10.0).gap(10.0).flex_wrap();
    if s.streams_from(id) && !tracks.is_empty() {
        let (play, queue) = (tracks.clone(), tracks.clone());
        actions = actions
            .child(pill(
                &format!("remote/play/album/{}", album.item),
                Some(&icons::PLAY),
                "Lire",
                true,
                p,
                move |s: &mut App| s.play_remote(&play, 0),
            ))
            .child(pill(
                &format!("remote/enqueue/album/{}", album.item),
                Some(&icons::QUEUE),
                "Ajouter à la file",
                false,
                p,
                move |s: &mut App| s.enqueue_remote(&queue),
            ));
    }
    // (Absent while the saved albums are still being read at launch.)
    if let Some(first) = first
        && s.is_discovery(id)
        && !s.catalogs_loading
    {
        let saved = s.is_saved_album(id, album);
        let (src, tracks) = (id.clone(), tracks.clone());
        let model = s
            .remote
            .albums
            .iter()
            .find(|a| &a.r#ref == album)
            .cloned()
            .unwrap_or_else(|| RemoteAlbum {
                r#ref: album.clone(),
                title: first.album.clone(),
                artist: first.artist.clone(),
                year: None,
                cover: first.cover.clone(),
                track_count: tracks.len() as u32,
            });
        actions = actions.child(pill(
            &format!("remote/library/album/{}", album.item),
            Some(if saved { &icons::CLOSE } else { &icons::CHECK }),
            if saved {
                "Retirer de la bibliothèque"
            } else {
                "Ajouter à la bibliothèque"
            },
            false,
            p,
            move |s: &mut App| s.toggle_saved_album(src.clone(), model.clone(), &tracks),
        ));
    }
    if done < tracks.len() && s.can_download(id) {
        let (src, r) = (id.clone(), album.clone());
        actions = actions.child(pill(
            &format!("remote/download/album/{}", album.item),
            Some(&icons::DOWNLOAD),
            "Tout télécharger",
            true,
            p,
            move |s: &mut App| s.download_album(src.clone(), r.clone()),
        ));
    }
    if done > 0 {
        actions = actions.child(pill(
            &format!("remote/delete/album/{}", album.item),
            Some(&icons::CLOSE),
            "Supprimer les téléchargements",
            false,
            p,
            move |s: &mut App| s.ask_delete_remote(&refs),
        ));
    }
    titles = titles.child(actions);

    let cover_size = if wide { 220.0 } else { 200.0 };
    let cover = remote_cover(
        s,
        format!("remote/hero/{}", album.item),
        id,
        first.and_then(|t| t.cover.as_ref()),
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
    let page = col()
        .key(format!("remote-album-page-{}", album.item))
        .w_full()
        .pb(24.0)
        .transition(Transition::opacity().combined(Transition::offset(24.0, 0.0)))
        .child(back_bar(p, pad))
        .child(col().w_full().px(pad).pb(20.0).child(hero));
    if let Some(st) = status(s, p) {
        return page.child(st);
    }
    if tracks.is_empty() {
        return page.child(empty(
            "remote/no-track",
            &icons::MUSIC,
            "Album vide",
            "Aucun titre sur le serveur.",
            p,
        ));
    }
    let queue = s.streams_from(id).then(|| Rc::new(tracks.clone()));
    page.child(track_rows(s, id, tracks, queue, pad, false, p))
}

fn track_rows(
    s: &App,
    id: &SourceId,
    tracks: &[RemoteTrack],
    queue: Option<Rc<Vec<RemoteTrack>>>,
    pad: f32,
    with_art: bool,
    p: &Palette,
) -> El {
    let mut list = col()
        .key("remote/track-list")
        .w_full()
        .px(pad - 8.0)
        .gap(2.0);
    for (i, t) in tracks.iter().enumerate() {
        list = list.child(track_row(s, id, t, (i, queue.clone()), with_art, p));
    }
    list
}

fn badge(item: &str, p: &Palette) -> El {
    row()
        .key(format!("remote/badge/{item}"))
        .h(22.0)
        .px(8.0)
        .gap(4.0)
        .center_y()
        .radius(11.0)
        .fill(p.accent.alpha(0.16))
        .child(icon(&icons::CHECK, 11.0).color(p.accent))
        .child(text("Téléchargé").font(font::TINY).color(p.accent))
}

fn track_row(
    s: &App,
    id: &SourceId,
    t: &RemoteTrack,
    (pos, queue): (usize, Option<Rc<Vec<RemoteTrack>>>),
    with_art: bool,
    p: &Palette,
) -> El {
    let item = t.r#ref.item.clone();
    let downloaded = s.downloaded(&t.r#ref);
    let lead: El = if with_art {
        remote_cover(
            s,
            format!("remote/art/{item}"),
            id,
            t.cover.as_ref(),
            Some(44.0),
            8.0,
            p,
        )
    } else {
        let n = t
            .track_number
            .map(|n| n.to_string())
            .unwrap_or_else(|| (pos + 1).to_string());
        el().size(28.0, 44.0)
            .center()
            .child(text(n).font(font::SMALL).color(p.faint))
    };
    let meta = if with_art {
        format!("{} · {}", t.artist, t.album)
    } else {
        t.artist.clone()
    };
    let mut r = row()
        .key(format!("remote/track/{item}"))
        .label(format!("{} — {}", t.title, t.artist))
        .w_full()
        .h(60.0)
        .px(8.0)
        .gap(12.0)
        .center_y()
        .radius(12.0)
        .child(lead)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(3.0)
                .child(
                    text(t.title.clone())
                        .font(font::BODY)
                        .color(p.text)
                        .truncate(),
                )
                .child(text(meta).font(font::SMALL).color(p.dim).truncate()),
        );
    if let Some(queue) = queue {
        r = r
            .role("button")
            .hover_fill(Color::WHITE.alpha(0.05))
            .press_scale(0.985)
            .motion(SNAPPY)
            .on_press(move |s: &mut App| s.play_remote(&queue, pos));
    }
    if downloaded {
        r = r.child(badge(&item, p));
    }
    r = r.child(
        text(
            t.duration
                .map(|d| fmt_time(d.as_secs_f64()))
                .unwrap_or_default(),
        )
        .font(font::SMALL)
        .color(p.faint),
    );
    if !downloaded && !s.can_download(id) {
        return r;
    }
    let (src, track) = (id.clone(), t.clone());
    let one = vec![t.r#ref.clone()];
    r.child(if downloaded {
        icon_button(
            format!("remote/delete/track/{item}"),
            &icons::CLOSE,
            16.0,
            p.dim,
            "Supprimer le téléchargement",
            move |s: &mut App| s.ask_delete_remote(&one),
        )
    } else if s.whole_albums(id) {
        // Only whole albums are sold: the button downloads the title's album.
        icon_button(
            format!("remote/download/track/{item}"),
            &icons::DOWNLOAD,
            16.0,
            p.dim,
            "Télécharger l'album",
            move |s: &mut App| {
                s.download_tracks(src.clone(), vec![track.clone()]);
                s.toast("Bandcamp : l'album entier est téléchargé");
            },
        )
    } else {
        icon_button(
            format!("remote/download/track/{item}"),
            &icons::DOWNLOAD,
            16.0,
            p.dim,
            "Télécharger",
            move |s: &mut App| s.download_tracks(src.clone(), vec![track.clone()]),
        )
    })
}

// ── Deletion question ────────────────────────────────────────────────────────

/// "Supprimer n titres téléchargés ?" over the page.
pub fn delete_dialog(s: &App, p: &Palette, w: f32, h: f32) -> Option<El> {
    let n = s.pending_delete_count()?;
    let question = if n > 1 {
        format!("Supprimer {n} titres téléchargés ?")
    } else {
        "Supprimer 1 titre téléchargé ?".to_string()
    };
    let card_w = (w - 32.0).min(420.0);
    let card = col()
        .key("remote/delete-dialog")
        .role("dialog")
        .label("Supprimer des téléchargements")
        .w(card_w)
        .max_h(h - 48.0)
        .padding(18.0)
        .gap(14.0)
        .radius(22.0)
        .fill(p.surface)
        .border(1.0, p.line)
        .shadow(20.0, 60.0, Color::BLACK.alpha(0.5))
        .transition(Transition::offset(0.0, 40.0).combined(Transition::opacity()))
        .transition_motion(SMOOTH, SNAPPY)
        .on_press(|_s: &mut App| {})
        .child(text(question).font(font::H2).color(p.text).wrap())
        .child(
            text("Les fichiers quittent l'appareil, pas le serveur.")
                .font(font::SMALL)
                .color(p.dim)
                .wrap(),
        )
        .child(
            row()
                .gap(10.0)
                .flex_wrap()
                .child(pill(
                    "remote/delete/confirm",
                    None,
                    "Supprimer",
                    true,
                    p,
                    |s: &mut App| s.confirm_delete_remote(),
                ))
                .child(pill(
                    "remote/delete/cancel",
                    None,
                    "Annuler",
                    false,
                    p,
                    |s: &mut App| s.cancel_delete_remote(),
                )),
        );
    Some(
        el().key("remote/delete-scrim")
            .absolute(0.0, 0.0)
            .size(w, h)
            .center()
            .fill(Color::BLACK.alpha(0.55))
            .transition(Transition::opacity())
            .on_press(|s: &mut App| s.cancel_delete_remote())
            .child(card),
    )
}
