//! Navigation: sidebar on wide windows, tab bar on phones.

use rune::{Color, El, Icon, SurfaceFit, col, el, icon, row, text};

use super::theme::{Palette, SNAPPY, font};
use crate::icons;
use crate::state::{App, View};

const ITEMS: [(&str, &Icon, View); 5] = [
    ("Titres", &icons::MUSIC, View::Tracks),
    ("Albums", &icons::DISC, View::Albums),
    ("Artistes", &icons::ARTIST, View::Artists),
    ("Playlists", &icons::QUEUE, View::Playlists),
    ("Réglages", &icons::SETTINGS, View::Settings),
];

fn section_of(v: &View, history: &[View]) -> View {
    match v {
        View::Album(_)
        | View::Artist(_)
        | View::Folder(_)
        | View::Remote(_)
        | View::RemoteArtist(..)
        | View::RemoteAlbum(..) => history
            .first()
            .cloned()
            .filter(View::is_root)
            .unwrap_or(View::Albums),
        View::Playlist(_) => View::Playlists,
        other => other.clone(),
    }
}

pub fn sidebar(s: &App, p: &Palette) -> El {
    let active = section_of(&s.view, &s.history);
    let mut items = col().key("side/items").w_full().gap(2.0);
    for (i, (label, ic, view)) in ITEMS.iter().enumerate() {
        let on = *view == active;
        let target = view.clone();
        items = items.child(
            row()
                .key(format!("side/{i}"))
                .role("tab")
                .label(*label)
                .checked(on)
                .w_full()
                .h(40.0)
                .px(12.0)
                .gap(12.0)
                .center_y()
                .radius(10.0)
                .fill(if on {
                    Color::WHITE.alpha(0.08)
                } else {
                    Color::TRANSPARENT
                })
                .hover_fill(Color::WHITE.alpha(0.05))
                .press_scale(0.97)
                .motion(SNAPPY)
                .on_press(move |s: &mut App| s.go(target.clone()))
                .child(icon(ic, 18.0).color(if on { p.accent } else { p.dim }))
                .child(
                    text(*label)
                        .font(font::BODY)
                        .color(if on { p.text } else { p.dim }),
                ),
        );
    }
    let brand = row()
        .key("side/brand")
        .px(12.0)
        .pt(22.0)
        .pb(18.0)
        .gap(10.0)
        .center_y()
        .child(logo(s, p, 30.0))
        .child(text("listeningUnicorns").font(font::H2).color(p.text));
    let mut stats = col().key("side/stats").px(12.0).gap(2.0);
    if !s.tracks.is_empty() {
        stats = stats
            .child(
                text(format!("{} titres", s.tracks.len()))
                    .font(font::TINY)
                    .color(p.faint),
            )
            .child(
                text(format!(
                    "{} albums · {} artistes",
                    s.albums.len(),
                    s.artists.len()
                ))
                .font(font::TINY)
                .color(p.faint),
            );
    }
    col()
        .key("sidebar")
        .w(220.0)
        .h_full()
        .px(10.0)
        .pb(16.0)
        .fill(p.surface.mix(p.bg, 0.5))
        .border_sides([0.0, 1.0, 0.0, 0.0], p.line)
        .child(brand)
        .child(items)
        .child(el().grow(1.0))
        .child(stats)
        .child(super::downloads::badge(s, p, false))
}

pub fn tabs(s: &App, p: &Palette, bottom_inset: f32) -> El {
    let active = section_of(&s.view, &s.history);
    let mut r = row()
        .key("tabs")
        .w_full()
        .pb(bottom_inset)
        .pt(4.0)
        .fill(p.bg)
        .border_sides([1.0, 0.0, 0.0, 0.0], p.line);
    for (i, (label, ic, view)) in ITEMS.iter().enumerate() {
        let on = *view == active;
        let target = view.clone();
        r = r.child(
            col()
                .key(format!("tab/{i}"))
                .role("tab")
                .label(*label)
                .checked(on)
                .grow(1.0)
                .h(56.0)
                .gap(4.0)
                .center()
                .press_scale(0.9)
                .motion(SNAPPY)
                .on_press(move |s: &mut App| s.go(target.clone()))
                .child(
                    el().key(format!("tab/{i}/pill"))
                        .h(28.0)
                        .w(if on { 56.0 } else { 32.0 })
                        .radius(14.0)
                        .center()
                        .fill(if on {
                            p.accent.alpha(0.18)
                        } else {
                            Color::TRANSPARENT
                        })
                        .motion(SNAPPY)
                        .child(icon(ic, 20.0).color(if on { p.accent } else { p.dim })),
                )
                .child(
                    text(*label)
                        .font(font::NAV)
                        .color(if on { p.text } else { p.dim }),
                ),
        );
    }
    r
}

/// The app icon (a unicorn with a music note); until it is decoded, a tile in
/// the suite gradient with a note.
pub fn logo(s: &App, p: &Palette, size: f32) -> El {
    let tile = el()
        .key("brand/logo")
        .size(size, size)
        .radius(size * 0.3)
        .clip_rounded(size * 0.3)
        .center();
    match s.logo.as_ref().filter(|img| img.is_ready()) {
        Some(img) => tile.child(
            el().key("brand/logo/img")
                .w_full()
                .h_full()
                .pixels_fit(img.pixels(), SurfaceFit::Fill),
        ),
        None => tile
            .linear_gradient(2.1, p.gradient_stops())
            .child(icon(&icons::MUSIC, size * 0.53).color(Color::WHITE)),
    }
}
