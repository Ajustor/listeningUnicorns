//! Small reusable pieces: icon buttons, artwork, sliders, equaliser.

use rune::{
    Color, Curve, Drag, Easing, El, Icon, Image, Phase, SurfaceFit, Transition, Tx, col, el, icon,
    row, text,
};

use super::theme::{Palette, SNAPPY, font};
use crate::icons;
use crate::state::App;

/// Round, borderless icon button with hover and press feedback.
pub fn icon_button(
    key: impl Into<String>,
    ic: &'static Icon,
    size: f32,
    color: Color,
    label: &'static str,
    on_press: impl Fn(&mut App) + 'static,
) -> El {
    let pad = (size * 0.55).max(8.0);
    el().key(key.into())
        .role("button")
        .label(label)
        .size(size + pad * 2.0, size + pad * 2.0)
        .radius(size + pad)
        .center()
        .hover_fill(Color::WHITE.alpha(0.08))
        .press_scale(0.86)
        .motion(SNAPPY)
        .on_press(on_press)
        .child(icon(ic, size).color(color))
}

/// The big round play/pause button.
pub fn play_button(key: &str, playing: bool, size: f32, p: &Palette) -> El {
    let ic = if playing { &icons::PAUSE } else { &icons::PLAY };
    el().key(key.to_string())
        .role("button")
        .label(if playing { "Pause" } else { "Lecture" })
        .size(size, size)
        .radius(size / 2.0)
        .center()
        .fill(p.text)
        .shadow(6.0, 18.0, Color::BLACK.alpha(0.35))
        .hover_scale(1.05)
        .press_scale(0.9)
        .motion(SNAPPY)
        .on_press(|s: &mut App| s.toggle())
        // Keyed by state so the glyph cross-fades with a little pop.
        .child(
            icon(ic, size * 0.42)
                .key(if playing { "pause" } else { "play" })
                .color(p.bg)
                .transition(Transition::scale(0.5).combined(Transition::opacity()))
                .transition_motion(SNAPPY, Curve::tween(0.12, Easing::EASE_OUT)),
        )
}

/// Album artwork (or a soft placeholder), filling a `size`×`size` square. The
/// image fades in over the placeholder once decoded.
pub fn artwork(
    s: &App,
    key: impl Into<String>,
    album: Option<usize>,
    size: Option<f32>,
    radius: f32,
    p: &Palette,
) -> El {
    let key = key.into();
    if let Some(a) = album {
        s.wants_cover(a);
    }
    artwork_image(key, album, album.and_then(|a| s.cover(a)), size, radius, p)
}

/// The artwork of a track: its album's when the library shows it, else the
/// server's cover (a title explored but not added).
pub fn track_art(
    s: &App,
    key: impl Into<String>,
    track: Option<&domain::entities::track::Track>,
    size: Option<f32>,
    radius: f32,
    p: &Palette,
) -> El {
    let key = key.into();
    let Some(t) = track else {
        return artwork(s, key, None, size, radius, p);
    };
    if let Some(&i) = s.by_id.get(&t.id) {
        return artwork(s, key, s.album_of.get(i).copied(), size, radius, p);
    }
    let cover = s.explored_cover(&t.id);
    let image = cover.as_ref().and_then(|(src, c)| s.remote_cover(src, c));
    artwork_image(
        key,
        cover.as_ref().map(|(_, c)| c.len()),
        image,
        size,
        radius,
        p,
    )
}

/// [`artwork`] for an image that is already at hand (or not yet): `seed`
/// picks the placeholder's hue.
pub fn artwork_image(
    key: String,
    seed: Option<usize>,
    image: Option<&Image>,
    size: Option<f32>,
    radius: f32,
    p: &Palette,
) -> El {
    let mut base = el()
        .key(key.clone())
        .radius(radius)
        .clip_rounded(radius)
        .center();
    base = match size {
        Some(sz) => base.size(sz, sz),
        None => base.w_full().aspect_ratio(1.0),
    };
    // Placeholder: a night gradient whose hue stays in the suite's
    // teal-to-violet range (215°-305°).
    let hue = seed
        .map(|a| 215.0 + (a as f32 * 47.0) % 90.0)
        .unwrap_or(290.0);
    base = base.linear_gradient(
        2.4,
        [
            (0.0, rune::oklch(0.34, 0.07, hue)),
            (1.0, rune::oklch(0.2, 0.05, hue + 25.0)),
        ],
    );
    let glyph = (size.unwrap_or(120.0) * 0.36).clamp(14.0, 56.0);
    base = base.child(icon(&icons::MUSIC, glyph).color(p.text.alpha(0.35)));
    if let Some(img) = image {
        base = base.child(
            el().key(format!("{key}/img"))
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .pixels_fit(img.pixels(), SurfaceFit::Fill)
                .transition(Transition::opacity())
                .transition_motion(
                    Curve::tween(0.35, Easing::EASE_OUT),
                    Curve::tween(0.15, Easing::EASE_OUT),
                ),
        );
    }
    base
}

/// A horizontal slider (progress or volume). `width` is the laid-out width,
/// used to map drags to values; `on_change(state, value, done)` receives a
/// value in `[0, 1]`.
#[allow(clippy::too_many_arguments)]
pub fn slider(
    key: &str,
    value: f32,
    width: f32,
    thick: f32,
    p: &Palette,
    color: Color,
    smooth: bool,
    on_change: impl Fn(&mut App, f32, bool) + Copy + 'static,
) -> El {
    let value = value.clamp(0.0, 1.0);
    let hit = 22.0_f32.max(thick + 12.0);
    let fill = el()
        .key(format!("{key}/fill"))
        .h(thick)
        .w_frac(value)
        .radius(thick / 2.0)
        .fill(color);
    // Progress follows playback linearly between polls; volume springs.
    let fill = if smooth {
        fill.frame_motion(Curve::tween(0.26, Easing::LINEAR))
    } else {
        fill.motion(SNAPPY)
    };
    let knob_x = (value * width - 7.0).clamp(-7.0, width - 7.0);
    let knob = el()
        .key(format!("{key}/knob"))
        .size(14.0, 14.0)
        .radius(7.0)
        .fill(p.text)
        .shadow(1.0, 4.0, Color::BLACK.alpha(0.4))
        .absolute(knob_x, (hit - 14.0) / 2.0)
        .group_opacity(0.0, 1.0)
        .motion(SNAPPY);
    let knob = if smooth {
        knob.frame_motion(Curve::tween(0.26, Easing::LINEAR))
    } else {
        knob
    };
    let track = el()
        .key(format!("{key}/track"))
        .w_full()
        .h(thick)
        .radius(thick / 2.0)
        .fill(Color::WHITE.alpha(0.14))
        .child(fill);
    let w = width.max(1.0);
    el().key(key.to_string())
        .role("slider")
        .range_value(value as f64, 0.0, 1.0)
        .range_step(0.05)
        .on_set_value(move |s: &mut App, v, _| on_change(s, v as f32, true))
        .w_full()
        .h(hit)
        .center_y()
        .hover_group()
        .on_drag(move |s: &mut App, d: &mut Drag, tx: &mut Tx| {
            let v = (d.x / w).clamp(0.0, 1.0);
            match d.phase {
                Phase::Down | Phase::Move => {
                    on_change(s, v, false);
                    tx.instant();
                }
                Phase::Up => on_change(s, v, !d.cancelled()),
            }
        })
        .child(track)
        .child(knob)
}

/// A thin, non-interactive progress bar (`value` in `[0, 1]`; `None` shows a
/// faint full-width track for an unknown size).
pub fn progress_bar(key: &str, value: Option<f32>, thick: f32, color: Color) -> El {
    let fill = el()
        .key(format!("{key}/fill"))
        .h(thick)
        .w_frac(value.unwrap_or(0.0).clamp(0.0, 1.0))
        .radius(thick / 2.0)
        .fill(color)
        .motion(SNAPPY);
    el().key(key.to_string())
        .w_full()
        .h(thick)
        .radius(thick / 2.0)
        .fill(Color::WHITE.alpha(0.14))
        .child(fill)
}

/// Three little bars that dance while the track plays.
pub fn equalizer(key: &str, phase: u32, playing: bool, color: Color) -> El {
    let mut r = row()
        .key(key.to_string())
        .size(14.0, 14.0)
        .gap(2.0)
        .items_end();
    for i in 0..3u32 {
        let h = if playing {
            let x = phase.wrapping_mul(2654435761).wrapping_add(i * 977) >> 7;
            4.0 + (x % 10) as f32
        } else {
            [6.0, 10.0, 4.0][i as usize]
        };
        r = r.child(
            el().key(format!("{key}/b{i}"))
                .size(3.0, h)
                .radius(1.5)
                .fill(color)
                .motion(rune::Spring::new(0.24, 0.35)),
        );
    }
    r
}

/// Pill button with optional leading icon.
pub fn pill(
    key: &str,
    ic: Option<&'static Icon>,
    label: &str,
    primary: bool,
    p: &Palette,
    on_press: impl Fn(&mut App) + 'static,
) -> El {
    pill_base(key, ic, label, primary, p).on_press(on_press)
}

/// [`pill`] without a handler, for callers that need `Tx` in theirs.
pub fn pill_base(
    key: &str,
    ic: Option<&'static Icon>,
    label: &str,
    primary: bool,
    p: &Palette,
) -> El {
    let (bg, fg) = if primary {
        (p.accent, p.bg)
    } else {
        (Color::WHITE.alpha(0.08), p.text)
    };
    let mut b = row()
        .key(key.to_string())
        .role("button")
        .label(label.to_string())
        .h(40.0)
        .px(18.0)
        .gap(8.0)
        .center_y()
        .radius(20.0)
        .fill(bg)
        .hover_brightness(1.12)
        .press_scale(0.95)
        .motion(SNAPPY);
    if let Some(ic) = ic {
        b = b.child(icon(ic, 16.0).color(fg));
    }
    b.child(text(label.to_string()).font(font::BODY).color(fg))
}

/// Centered message with an icon, for empty lists.
pub fn empty(key: &str, ic: &'static Icon, title: &str, body: &str, p: &Palette) -> El {
    col()
        .key(key.to_string())
        .w_full()
        .py(64.0)
        .gap(10.0)
        .items_center()
        .transition(Transition::opacity().combined(Transition::offset(0.0, 12.0)))
        .child(
            el().size(72.0, 72.0)
                .radius(36.0)
                .center()
                .fill(Color::WHITE.alpha(0.05))
                .child(icon(ic, 30.0).color(p.dim)),
        )
        .child(text(title.to_string()).font(font::H2).color(p.text))
        .child(
            text(body.to_string())
                .font(font::SMALL)
                .color(p.dim)
                .wrap()
                .max_w(320.0),
        )
}
