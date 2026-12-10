//! The sheet to choose the artist of a whole album.

use rune::{
    Color, Drag, El, Phase, ScrollSpec, Transition, Tx, col, el, icon, row, text, text_input,
};

use super::theme::{Palette, SMOOTH, SNAPPY, font};
use super::widgets::{icon_button, pill};
use crate::icons;
use crate::state::{AlbumArtistSheet, App};

/// Full-window sheet on a phone, centred card on a wide window.
pub fn sheet(
    s: &App,
    sheet: &AlbumArtistSheet,
    p: &Palette,
    w: f32,
    h: f32,
    safe: [f32; 4],
) -> Option<El> {
    let album = s.albums.iter().position(|a| a.key == sheet.album)?;
    let current = s.albums[album].artist.clone();
    let [top, right, bottom, left] = safe;
    let wide = w >= super::theme::WIDE;
    let (sheet_w, sheet_h) = if wide {
        (480.0_f32.min(w - 48.0), (h - 96.0).min(640.0))
    } else {
        (w, h)
    };

    let header = row()
        .key("album-artist/top")
        .w_full()
        .gap(4.0)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .pl(10.0)
                .child(
                    text("Artiste de l'album")
                        .font(font::H2)
                        .color(p.text)
                        .truncate(),
                )
                .child(
                    text(s.albums[album].title.clone())
                        .font(font::TINY)
                        .color(p.faint)
                        .truncate(),
                ),
        )
        .child(icon_button(
            "album-artist/close",
            &icons::CLOSE,
            18.0,
            p.dim,
            "Fermer",
            |s: &mut App| s.close_album_artist_sheet(),
        ));

    let mut list = col().key("album-artist/list").w_full().gap(2.0);
    for (i, artist) in s.artists.iter().enumerate() {
        let on = artist.name == current;
        let name = artist.name.clone();
        list = list.child(
            row()
                .key(format!("album-artist/pick/{i}"))
                .role("button")
                .label(artist.name.clone())
                .w_full()
                .h(48.0)
                .px(12.0)
                .gap(12.0)
                .center_y()
                .radius(12.0)
                .fill(if on {
                    p.accent.alpha(0.14)
                } else {
                    Color::TRANSPARENT
                })
                .hover_fill(Color::WHITE.alpha(0.06))
                .press_scale(0.98)
                .motion(SNAPPY)
                .on_press(move |s: &mut App| {
                    if let Some(album) = s
                        .album_artist_sheet
                        .as_ref()
                        .and_then(|sh| s.albums.iter().position(|a| a.key == sh.album))
                    {
                        s.album_artist_sheet = None;
                        s.assign_album_artist(album, name.clone());
                    }
                })
                .child(
                    text(artist.name.clone())
                        .font(font::BODY)
                        .color(if on { p.accent } else { p.text })
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                )
                .child(if on {
                    icon(&icons::CHECK, 16.0).color(p.accent)
                } else {
                    icon(&icons::CHECK, 16.0).color(Color::TRANSPARENT)
                }),
        );
    }

    let input = text_input(&sheet.name, font::BODY)
        .key("album-artist/name")
        .label("Autre artiste")
        .placeholder("Autre artiste".to_string(), p.faint)
        .color(p.text)
        .single_line()
        .grow(1.0)
        .on_edit_opt(|s: &mut App| s.album_artist_sheet.as_mut().map(|sh| &mut sh.name));
    let field = col()
        .w_full()
        .gap(4.0)
        .child(text("Autre artiste").font(font::TINY).color(p.dim))
        .child(
            row()
                .w_full()
                .h(44.0)
                .px(14.0)
                .center_y()
                .radius(12.0)
                .fill(Color::WHITE.alpha(0.06))
                .child(input),
        );

    let mut actions = row()
        .key("album-artist/actions")
        .w_full()
        .gap(10.0)
        .flex_wrap()
        .child(pill(
            "album-artist/save",
            Some(&icons::CHECK),
            "Valider",
            true,
            p,
            |s: &mut App| s.save_album_artist_sheet(),
        ));
    if s.album_has_chosen_artist(album) {
        actions = actions.child(pill(
            "album-artist/reset",
            Some(&icons::REFRESH),
            "Rétablir",
            false,
            p,
            |s: &mut App| s.reset_album_artist_sheet(),
        ));
    }
    actions = actions.child(pill(
        "album-artist/cancel",
        None,
        "Annuler",
        false,
        p,
        |s: &mut App| s.close_album_artist_sheet(),
    ));

    let footer = col()
        .key("album-artist/foot")
        .w_full()
        .pt(12.0)
        .gap(12.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], p.line)
        .child(field)
        .child(actions);

    let panel = col()
        .key("album-artist/sheet")
        .role("dialog")
        .label("Artiste de l'album")
        .size(sheet_w, sheet_h)
        .gap(12.0)
        .fill(p.surface)
        .on_escape(|s: &mut App, _: &mut Tx| s.close_album_artist_sheet())
        .child(header)
        .child(
            el().key("album-artist/scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(list),
        )
        .child(footer);
    let panel = if wide {
        panel
            .padding(20.0)
            .radius(22.0)
            .border(1.0, p.line)
            .shadow(20.0, 60.0, Color::BLACK.alpha(0.5))
            .transition(Transition::opacity().combined(Transition::scale(0.94)))
            .transition_motion(SMOOTH, SNAPPY)
    } else {
        panel
            .pt(top + 8.0)
            .pb(bottom + 16.0)
            .pl(left + 16.0)
            .pr(right + 16.0)
            .transition(Transition::offset(0.0, h))
            .transition_motion(SMOOTH, SMOOTH)
            // Swipe down to close.
            .on_drag(|s: &mut App, d: &mut Drag, _: &mut Tx| {
                if d.phase == Phase::Up && d.dy > 120.0 && d.dx.abs() < 60.0 {
                    s.close_album_artist_sheet();
                }
            })
    };

    Some(
        el().key("album-artist")
            .absolute(0.0, 0.0)
            .size(w, h)
            .center()
            .fill(if wide {
                Color::BLACK.alpha(0.55)
            } else {
                Color::TRANSPARENT
            })
            .transition(Transition::opacity())
            .on_press(|s: &mut App| s.close_album_artist_sheet())
            .child(panel.on_press(|_s: &mut App| {})),
    )
}
