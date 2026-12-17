//! Playlists: the tab, a playlist's page, the menu of a title, the naming
//! sheet and the delete dialog.

use domain::entities::playlist::PlaylistId;
use rune::{Color, Drag, El, Phase, ScrollSpec, Transition, Tx, col, el, row, text, text_input};

use super::library::plural;
use super::theme::{Palette, SMOOTH, SNAPPY, WIDE, font};
use super::widgets::{icon_button, pill};
use crate::icons;
use crate::state::{App, NamePurpose, View, fmt_time};

/// Total duration of the titles found.
fn duration_of(s: &App, id: &PlaylistId) -> f64 {
    s.playlist_tracks(id)
        .into_iter()
        .flatten()
        .filter_map(|i| s.tracks[i].duration)
        .map(|d| d.as_secs_f64())
        .sum()
}

fn summary(s: &App, id: &PlaylistId, n: usize) -> String {
    let total = duration_of(s, id);
    if total > 0.0 {
        format!("{} · {}", plural(n, "titre", "titres"), fmt_time(total))
    } else {
        plural(n, "titre", "titres")
    }
}

fn page_header(title: String, sub: String, action: Option<El>, p: &Palette, pad: f32) -> El {
    let titles = col()
        .gap(2.0)
        .grow(1.0)
        .min_w(0.0)
        .child(text(title).font(font::HERO).color(p.text).wrap())
        .child(text(sub).font(font::SMALL).color(p.dim));
    let mut r = row().w_full().gap(10.0).center_y().child(titles);
    if let Some(a) = action {
        r = r.child(a);
    }
    col()
        .key("page-header")
        .w_full()
        .px(pad)
        .pt(pad + 4.0)
        .pb(12.0)
        .child(r)
}

/// The tab: every playlist, and « Nouvelle playlist ».
pub fn page(s: &App, p: &Palette, pad: f32) -> El {
    let all = s.playlists.all();
    let new = pill(
        "playlists/new",
        None,
        "Nouvelle playlist",
        true,
        p,
        |s: &mut App| {
            s.open_name_sheet(NamePurpose::Create {
                then_add: Vec::new(),
            })
        },
    );
    let mut list = col().key("playlists/list").w_full().px(pad - 8.0).gap(2.0);
    if all.is_empty() {
        list = list.child(
            text(
                "Aucune playlist. Crée-en une ici, ou fais un appui long sur un titre \
                 pour l'ajouter à une playlist.",
            )
            .font(font::SMALL)
            .color(p.dim)
            .wrap()
            .px(8.0)
            .py(12.0),
        );
    }
    for (i, pl) in all.iter().enumerate() {
        let id = pl.id.clone();
        list = list.child(
            row()
                .key(format!("playlists/item/{i}"))
                .role("button")
                .label(pl.name.clone())
                .w_full()
                .h(64.0)
                .px(8.0)
                .gap(12.0)
                .center_y()
                .radius(12.0)
                .hover_fill(Color::WHITE.alpha(0.05))
                .press_scale(0.985)
                .motion(SNAPPY)
                .on_press(move |s: &mut App| s.go(View::Playlist(id.clone())))
                .child(
                    el().size(44.0, 44.0)
                        .radius(10.0)
                        .center()
                        .fill(p.accent.alpha(0.14))
                        .child(rune::icon(&icons::QUEUE, 20.0).color(p.accent)),
                )
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            text(pl.name.clone())
                                .font(font::BODY)
                                .color(p.text)
                                .truncate(),
                        )
                        .child(
                            text(summary(s, &pl.id, pl.entries.len()))
                                .font(font::SMALL)
                                .color(p.dim)
                                .truncate(),
                        ),
                ),
        );
    }
    col()
        .key("playlists-page")
        .w_full()
        .pb(24.0)
        .child(page_header(
            "Playlists".into(),
            plural(all.len(), "playlist", "playlists"),
            Some(new),
            p,
            pad,
        ))
        .child(list)
}

/// One playlist: actions, then its titles (missing ones greyed).
pub fn playlist_page(s: &App, id: &PlaylistId, p: &Palette, pad: f32) -> El {
    let Some(pl) = s.playlists.get(id) else {
        return col().key("playlist-gone").w_full().child(page_header(
            "Playlist".into(),
            "Cette playlist n'existe plus.".into(),
            None,
            p,
            pad,
        ));
    };
    let found = s.playlist_tracks(id);
    let actions = {
        let (a, b, c, d, e) = (id.clone(), id.clone(), id.clone(), id.clone(), id.clone());
        row()
            .key("playlist/actions")
            .px(pad)
            .pb(12.0)
            .gap(10.0)
            .flex_wrap()
            .child(pill(
                "playlist/play",
                Some(&icons::PLAY),
                "Lire",
                true,
                p,
                move |s: &mut App| s.play_playlist(&a, 0),
            ))
            .child(pill(
                "playlist/shuffle",
                Some(&icons::SHUFFLE),
                "Aléatoire",
                false,
                p,
                move |s: &mut App| s.shuffle_playlist(&b),
            ))
            .child(pill(
                "playlist/enqueue",
                Some(&icons::QUEUE),
                "Ajouter à la file",
                false,
                p,
                move |s: &mut App| s.enqueue_playlist(&c),
            ))
            .child(pill(
                "playlist/rename",
                None,
                "Renommer",
                false,
                p,
                move |s: &mut App| s.open_name_sheet(NamePurpose::Rename(d.clone())),
            ))
            .child(pill(
                "playlist/delete",
                None,
                "Supprimer",
                false,
                p,
                move |s: &mut App| s.ask_delete_playlist(&e),
            ))
    };
    let mut list = col().key("playlist/list").w_full().px(pad - 8.0).gap(2.0);
    if pl.entries.is_empty() {
        list = list.child(
            text("Vide pour l'instant : fais un appui long sur un titre pour l'ajouter ici.")
                .font(font::SMALL)
                .color(p.dim)
                .wrap()
                .px(8.0)
                .py(12.0),
        );
    }
    for (i, entry) in pl.entries.iter().enumerate() {
        let track = found.get(i).copied().flatten();
        let missing = track.is_none();
        let remote = track.is_some_and(|t| s.is_remote(t));
        let current = track.is_some_and(|t| s.player.current.as_ref() == Some(&s.tracks[t].id));
        let dur = track
            .and_then(|t| s.tracks[t].duration)
            .map(|d| fmt_time(d.as_secs_f64()))
            .unwrap_or_default();
        let (play_id, menu_id, menu_id2) = (id.clone(), id.clone(), id.clone());
        let menu = move |s: &mut App| {
            let tracks = s.playlist_tracks(&menu_id).get(i).copied().flatten();
            s.open_track_menu(tracks.into_iter().collect(), Some((menu_id.clone(), i)));
        };
        let menu2 = move |s: &mut App| {
            let tracks = s.playlist_tracks(&menu_id2).get(i).copied().flatten();
            s.open_track_menu(tracks.into_iter().collect(), Some((menu_id2.clone(), i)));
        };
        let sub = if missing {
            format!("{} · Introuvable", entry.artist)
        } else {
            entry.artist.clone()
        };
        list = list.child(
            row()
                .key(format!("playlist/row/{i}"))
                .role("button")
                .label(format!("{} — {}", entry.title, entry.artist))
                .w_full()
                .h(56.0)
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
                .opacity(if missing || (remote && !s.online) {
                    0.45
                } else {
                    1.0
                })
                .on_press(move |s: &mut App| s.play_playlist(&play_id, i))
                .on_long_press(move |s: &mut App, _, _| menu(s))
                .on_secondary_press(move |s: &mut App, _, _| menu2(s))
                .child(
                    text(format!("{}", i + 1))
                        .font(font::SMALL)
                        .color(p.faint)
                        .w(28.0),
                )
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            text(entry.title.clone())
                                .font(font::BODY)
                                .color(if current { p.accent } else { p.text })
                                .truncate(),
                        )
                        .child(text(sub).font(font::SMALL).color(p.dim).truncate()),
                )
                .child(text(dur).font(font::SMALL).color(p.faint)),
        );
    }
    col()
        .key("playlist-page")
        .w_full()
        .pb(24.0)
        .child(page_header(
            pl.name.clone(),
            summary(s, id, pl.entries.len()),
            None,
            p,
            pad,
        ))
        .child(actions)
        .child(list)
}

/// A sheet: full window on a phone, a centred card on a wide window.
#[allow(clippy::too_many_arguments)]
fn sheet_frame(
    key: &str,
    title: &str,
    body: El,
    close: fn(&mut App),
    w: f32,
    h: f32,
    safe: [f32; 4],
) -> El {
    let p = Palette::unicorn();
    let [top, right, bottom, left] = safe;
    let wide = w >= WIDE;
    let header = row()
        .key(format!("{key}/top"))
        .w_full()
        .gap(4.0)
        .center_y()
        .child(
            text(title.to_string())
                .font(font::H2)
                .color(p.text)
                .grow(1.0)
                .min_w(0.0)
                .pl(10.0)
                .truncate(),
        )
        .child(icon_button(
            format!("{key}/close"),
            &icons::CLOSE,
            18.0,
            p.dim,
            "Fermer",
            close,
        ));
    let panel = col()
        .key(format!("{key}/sheet"))
        .role("dialog")
        .label(title.to_string())
        .gap(12.0)
        .fill(p.surface)
        .on_escape(move |s: &mut App, _: &mut Tx| close(s))
        .child(header)
        .child(body);
    let panel = if wide {
        panel
            .w(420.0_f32.min(w - 48.0))
            .padding(20.0)
            .radius(22.0)
            .border(1.0, p.line)
            .shadow(20.0, 60.0, Color::BLACK.alpha(0.5))
            .transition(Transition::opacity().combined(Transition::scale(0.94)))
            .transition_motion(SMOOTH, SNAPPY)
    } else {
        panel
            .w(w)
            .max_h(h)
            .pt(16.0)
            .pb(bottom + 16.0)
            .pl(left + 16.0)
            .pr(right + 16.0)
            .radius(22.0)
            .transition(Transition::offset(0.0, h))
            .transition_motion(SMOOTH, SMOOTH)
            .on_drag(move |s: &mut App, d: &mut Drag, _: &mut Tx| {
                if d.phase == Phase::Up && d.dy > 120.0 && d.dx.abs() < 60.0 {
                    close(s);
                }
            })
    };
    let scrim = el()
        .key(key.to_string())
        .absolute(0.0, 0.0)
        .size(w, h)
        .pt(top)
        .fill(Color::BLACK.alpha(0.55))
        .transition(Transition::opacity())
        .on_press(move |s: &mut App| close(s));
    if wide {
        scrim.center().child(panel.on_press(|_s: &mut App| {}))
    } else {
        // A bottom sheet on a phone.
        scrim.child(
            col()
                .w_full()
                .h_full()
                .justify_end()
                .child(panel.on_press(|_s: &mut App| {})),
        )
    }
}

fn menu_item(key: String, label: &str, p: &Palette, on: impl Fn(&mut App) + 'static) -> El {
    row()
        .key(key)
        .role("button")
        .label(label.to_string())
        .w_full()
        .h(48.0)
        .px(12.0)
        .center_y()
        .radius(12.0)
        .hover_fill(Color::WHITE.alpha(0.06))
        .press_scale(0.98)
        .motion(SNAPPY)
        .on_press(on)
        .child(
            text(label.to_string())
                .font(font::BODY)
                .color(p.text)
                .truncate(),
        )
}

/// The menu of a title, or the choice of a playlist to add to.
pub fn track_menu(s: &App, p: &Palette, w: f32, h: f32, safe: [f32; 4]) -> Option<El> {
    let menu = s.track_menu.as_ref()?;
    let tracks = menu.tracks.clone();
    let title = match tracks.as_slice() {
        [one] => s
            .tracks
            .get(*one)
            .map(|t| t.title.clone())
            .unwrap_or_default(),
        [] => menu
            .from
            .as_ref()
            .and_then(|(id, at)| s.playlists.get(id)?.entries.get(*at))
            .map(|e| e.title.clone())
            .unwrap_or_default(),
        many => plural(many.len(), "titre", "titres"),
    };
    let mut list = col().key("track-menu/list").w_full().gap(2.0);
    if menu.picking {
        let title = "Ajouter à une playlist".to_string();
        let then_add = tracks.clone();
        list = list.child(menu_item(
            "track-menu/new".into(),
            "Nouvelle playlist…",
            p,
            move |s| {
                s.open_name_sheet(NamePurpose::Create {
                    then_add: then_add.clone(),
                })
            },
        ));
        for (i, pl) in s.playlists.all().iter().enumerate() {
            let (id, tracks) = (pl.id.clone(), tracks.clone());
            list = list.child(menu_item(
                format!("track-menu/pick/{i}"),
                &pl.name,
                p,
                move |s: &mut App| {
                    s.close_track_menu();
                    s.add_to_playlist(&id, &tracks);
                },
            ));
        }
        // Sized by its content, up to 60 % of the window, then scrolls.
        let body = el()
            .key("track-menu/scroll")
            .w_full()
            .max_h(h * 0.6)
            .scroll(ScrollSpec::default())
            .child(list);
        return Some(sheet_frame(
            "track-menu",
            &title,
            body,
            App::close_track_menu,
            w,
            h,
            safe,
        ));
    }
    if !tracks.is_empty() {
        let t = tracks.clone();
        list = list.child(menu_item(
            "track-menu/enqueue".into(),
            "Ajouter à la file",
            p,
            move |s| {
                s.close_track_menu();
                s.enqueue(&t);
            },
        ));
        list = list.child(menu_item(
            "track-menu/add".into(),
            "Ajouter à une playlist…",
            p,
            |s: &mut App| {
                if let Some(m) = s.track_menu.as_mut() {
                    m.picking = true;
                }
            },
        ));
    }
    if let Some((id, at)) = menu.from.clone() {
        let len = s.playlists.get(&id).map_or(0, |p| p.entries.len());
        if at > 0 {
            let id = id.clone();
            list = list.child(menu_item("track-menu/up".into(), "Monter", p, move |s| {
                s.close_track_menu();
                s.move_in_playlist(&id, at, true);
            }));
        }
        if at + 1 < len {
            let id = id.clone();
            list = list.child(menu_item(
                "track-menu/down".into(),
                "Descendre",
                p,
                move |s| {
                    s.close_track_menu();
                    s.move_in_playlist(&id, at, false);
                },
            ));
        }
        list = list.child(menu_item(
            "track-menu/remove".into(),
            "Retirer de la playlist",
            p,
            move |s| {
                s.close_track_menu();
                s.remove_from_playlist(&id, at);
            },
        ));
    }
    Some(sheet_frame(
        "track-menu",
        &title,
        list,
        App::close_track_menu,
        w,
        h,
        safe,
    ))
}

/// Naming a playlist: create, rename, or save the queue.
pub fn name_sheet(s: &App, p: &Palette, w: f32, h: f32, safe: [f32; 4]) -> Option<El> {
    let sheet = s.name_sheet.as_ref()?;
    let (title, action) = match &sheet.purpose {
        NamePurpose::Create { .. } => ("Nouvelle playlist", "Créer"),
        NamePurpose::Rename(_) => ("Renommer la playlist", "Renommer"),
        NamePurpose::SaveQueue => ("Enregistrer la file", "Enregistrer"),
    };
    let input = text_input(&sheet.name, font::BODY)
        .key("name-sheet/name")
        .label("Nom de la playlist")
        .placeholder("Nom de la playlist".to_string(), p.faint)
        .color(p.text)
        .single_line()
        .grow(1.0)
        .on_edit_opt(|s: &mut App| s.name_sheet.as_mut().map(|sh| &mut sh.name))
        .on_submit(|s: &mut App, _| s.submit_name_sheet());
    let body = col()
        .w_full()
        .gap(12.0)
        .child(
            row()
                .w_full()
                .h(44.0)
                .px(14.0)
                .center_y()
                .radius(12.0)
                .fill(Color::WHITE.alpha(0.06))
                .child(input),
        )
        .child(
            row()
                .gap(10.0)
                .flex_wrap()
                .child(pill(
                    "name-sheet/ok",
                    Some(&icons::CHECK),
                    action,
                    true,
                    p,
                    |s: &mut App| s.submit_name_sheet(),
                ))
                .child(pill(
                    "name-sheet/cancel",
                    None,
                    "Annuler",
                    false,
                    p,
                    |s: &mut App| s.close_name_sheet(),
                )),
        );
    Some(sheet_frame(
        "name-sheet",
        title,
        body,
        App::close_name_sheet,
        w,
        h,
        safe,
    ))
}

/// « Supprimer la playlist ? »
pub fn delete_dialog(s: &App, p: &Palette, w: f32, h: f32) -> Option<El> {
    let id = s.playlist_delete_ask.as_ref()?;
    let name = s
        .playlists
        .get(id)
        .map(|pl| pl.name.clone())
        .unwrap_or_default();
    let card = col()
        .key("playlist/delete-dialog")
        .role("dialog")
        .label("Supprimer la playlist")
        .w((w - 32.0).min(420.0))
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
        .on_escape(|s: &mut App, _: &mut Tx| s.confirm_delete_playlist(false))
        .child(
            text(format!("Supprimer la playlist « {name} » ?"))
                .font(font::H2)
                .color(p.text)
                .wrap(),
        )
        .child(
            text("Les titres restent dans ta bibliothèque.")
                .font(font::SMALL)
                .color(p.dim)
                .wrap(),
        )
        .child(
            row()
                .gap(10.0)
                .flex_wrap()
                .child(pill(
                    "playlist/delete/yes",
                    None,
                    "Supprimer",
                    true,
                    p,
                    |s: &mut App| s.confirm_delete_playlist(true),
                ))
                .child(pill(
                    "playlist/delete/no",
                    None,
                    "Annuler",
                    false,
                    p,
                    |s: &mut App| s.confirm_delete_playlist(false),
                )),
        );
    Some(
        el().key("playlist/delete-scrim")
            .absolute(0.0, 0.0)
            .size(w, h)
            .center()
            .fill(Color::BLACK.alpha(0.55))
            .transition(Transition::opacity())
            .on_press(|s: &mut App| s.confirm_delete_playlist(false))
            .child(card),
    )
}
