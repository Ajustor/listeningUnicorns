//! Player surfaces: desktop bottom bar, mobile mini player and the full
//! "now playing" sheet.

use domain::entities::player_state::RepeatMode;
use rune::{Color, Cx, Drag, El, Phase, Transition, Tx, col, el, icon, row, text};

use super::theme::{BOUNCY, Palette, SMOOTH, SNAPPY, font};
use super::widgets::{icon_button, play_button, slider, track_art};
use crate::icons;
use crate::state::{App, fmt_time};

fn progress(s: &App) -> f32 {
    let d = s.duration();
    if d > 0.0 {
        (s.shown_position() / d) as f32
    } else {
        0.0
    }
}

fn seek_change(s: &mut App, v: f32, done: bool) {
    let d = s.duration();
    if d <= 0.0 {
        return;
    }
    let target = v as f64 * d;
    if done {
        s.scrub = None;
        s.seek(target);
    } else {
        s.scrub = Some(target);
    }
}

fn volume_change(s: &mut App, v: f32, _done: bool) {
    s.set_volume(v);
}

fn shuffle_btn(key: &str, s: &App, p: &Palette, size: f32) -> El {
    let c = if s.player.shuffle { p.accent } else { p.dim };
    icon_button(
        key.to_string(),
        &icons::SHUFFLE,
        size,
        c,
        "Aléatoire",
        |s: &mut App| s.toggle_shuffle(),
    )
}

fn repeat_btn(key: &str, s: &App, p: &Palette, size: f32) -> El {
    let (ic, c) = match s.player.repeat {
        RepeatMode::None => (&icons::REPEAT, p.dim),
        RepeatMode::All => (&icons::REPEAT, p.accent),
        RepeatMode::One => (&icons::REPEAT_ONE, p.accent),
    };
    icon_button(key.to_string(), ic, size, c, "Répéter", |s: &mut App| {
        s.cycle_repeat()
    })
}

fn transport(s: &App, p: &Palette, key: &str, big: bool) -> El {
    let (side, skip, play) = if big {
        (22.0, 30.0, 72.0)
    } else {
        (17.0, 20.0, 40.0)
    };
    row()
        .key(key.to_string())
        .gap(if big { 14.0 } else { 6.0 })
        .center_y()
        .child(shuffle_btn(&format!("{key}/shuffle"), s, p, side))
        .child(icon_button(
            format!("{key}/prev"),
            &icons::PREV,
            skip,
            p.text,
            "Précédent",
            |s: &mut App| s.previous(),
        ))
        .child(play_button(
            &format!("{key}/play"),
            s.player.playing(),
            play,
            p,
        ))
        .child(icon_button(
            format!("{key}/next"),
            &icons::NEXT,
            skip,
            p.text,
            "Suivant",
            |s: &mut App| s.next(),
        ))
        .child(repeat_btn(&format!("{key}/repeat"), s, p, side))
}

/// The position, or « Chargement… » while a server's title is being fetched.
fn position_label(s: &App) -> String {
    if s.player.loading {
        "Chargement…".to_string()
    } else {
        fmt_time(s.shown_position())
    }
}

fn time_row(s: &App, p: &Palette) -> El {
    let d = s.duration();
    row()
        .w_full()
        .justify_between()
        .child(text(position_label(s)).font(font::TINY).color(p.dim))
        .child(
            text(if s.player.loading {
                String::new()
            } else {
                format!("-{}", fmt_time((d - s.shown_position()).max(0.0)))
            })
            .font(font::TINY)
            .color(p.dim),
        )
}

fn volume(s: &App, cx: &mut Cx<App>, p: &Palette, key: &str) -> El {
    let w = cx
        .layout_size(&format!("{key}/slider"))
        .map(|[w, _]| w)
        .unwrap_or(110.0);
    let v = s.player.volume;
    row()
        .key(key.to_string())
        .gap(4.0)
        .center_y()
        .grow(1.0)
        .min_w(0.0)
        .child(icon_button(
            format!("{key}/mute"),
            if v <= 0.001 {
                &icons::VOLUME_MUTE
            } else {
                &icons::VOLUME
            },
            16.0,
            p.dim,
            "Couper le son",
            |s: &mut App| {
                let v = if s.player.volume > 0.001 { 0.0 } else { 0.8 };
                s.set_volume(v)
            },
        ))
        .child(el().key(format!("{key}/slider")).grow(1.0).child(slider(
            &format!("{key}/s"),
            v,
            w,
            4.0,
            p,
            p.text,
            false,
            volume_change,
        )))
}

/// Desktop: the bar along the bottom of the window.
pub fn bar(s: &App, cx: &mut Cx<App>, p: &Palette) -> El {
    let cur = s.now_track();
    let seek_w = cx
        .layout_size("bar/seek-wrap")
        .map(|[w, _]| w)
        .unwrap_or(400.0);
    let (title, artist) = match (cur, &s.player.external) {
        (Some(t), _) => (t.title.clone(), t.artist.clone()),
        (None, Some((title, artist))) => (title.clone(), artist.clone()),
        (None, None) => (
            "Rien en lecture".to_string(),
            "Choisis un titre pour commencer".to_string(),
        ),
    };
    let (artist, artist_color) = match super::cast::target(s) {
        Some(on) => (on, p.accent),
        None => (artist, p.dim),
    };
    let left = row()
        .key("bar/left")
        .w(280.0)
        .shrink()
        .min_w(0.0)
        .gap(12.0)
        .center_y()
        .role("button")
        .label("Ouvrir le lecteur")
        .on_press(|s: &mut App| s.now_playing = cur_some(s))
        .child(track_art(s, "bar/art", cur, Some(56.0), 10.0, p))
        .child(
            col()
                .shrink()
                .min_w(0.0)
                .gap(3.0)
                .child(text(title).font(font::BODY).color(p.text).truncate())
                .child(
                    text(artist)
                        .font(font::SMALL)
                        .color(artist_color)
                        .truncate(),
                ),
        );
    let center = col()
        .key("bar/center")
        .grow(1.0)
        .max_w(620.0)
        .items_center()
        .gap(2.0)
        .child(transport(s, p, "bar/t", false))
        .child(
            row()
                .w_full()
                .gap(10.0)
                .center_y()
                .child(text(position_label(s)).font(font::TINY).color(p.dim))
                .child(el().key("bar/seek-wrap").grow(1.0).child(slider(
                    "bar/seek",
                    progress(s),
                    seek_w,
                    4.0,
                    p,
                    p.accent,
                    s.scrub.is_none(),
                    seek_change,
                )))
                .child(text(fmt_time(s.duration())).font(font::TINY).color(p.dim)),
        );
    let right = row()
        .key("bar/right")
        .w(280.0)
        .shrink()
        .gap(6.0)
        .center_y()
        .justify_end()
        .child(super::cast::open_button(s, p, "bar/cast", 18.0))
        .child(icon_button(
            "bar/queue",
            &icons::QUEUE,
            18.0,
            p.dim,
            "File d'attente",
            |s: &mut App| {
                s.now_playing = cur_some(s);
                s.show_queue = true;
            },
        ))
        .child(el().w(150.0).child(volume(s, cx, p, "bar/vol")));
    row()
        .key("bar")
        .w_full()
        .h(92.0)
        .px(20.0)
        .gap(16.0)
        .center_y()
        .justify_between()
        .fill(p.surface)
        .border_sides([1.0, 0.0, 0.0, 0.0], p.line)
        .child(left)
        .child(center)
        .child(right)
}

fn cur_some(s: &App) -> bool {
    s.player.current.is_some()
}

/// Mobile: floating card above the tab bar. Tap to expand, swipe up too.
pub fn mini(s: &App, cx: &mut Cx<App>, p: &Palette) -> El {
    let Some(tr) = s.now_track() else {
        return el().key("mini-none");
    };
    let w = cx.layout_size("mini").map(|[w, _]| w).unwrap_or(340.0);
    let prog = progress(s);
    row()
        .key("mini")
        .mx(8.0)
        .mb(6.0)
        .h(64.0)
        .pl(8.0)
        .pr(4.0)
        .gap(10.0)
        .center_y()
        .radius(16.0)
        .fill(p.surface_hi.mix(p.accent, 0.12))
        .shadow(8.0, 24.0, Color::BLACK.alpha(0.45))
        .role("button")
        .label("Ouvrir le lecteur")
        .press_scale(0.98)
        .motion(SNAPPY)
        .transition(Transition::offset(0.0, 90.0).combined(Transition::opacity()))
        .transition_motion(BOUNCY, SNAPPY)
        .on_press(|s: &mut App| s.now_playing = true)
        .on_drag(|s: &mut App, d: &mut Drag, _: &mut Tx| {
            if d.phase == Phase::Up && d.dy < -30.0 {
                s.now_playing = true;
            }
        })
        .child(track_art(s, "mini/art", Some(tr), Some(48.0), 10.0, p))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(tr.title.clone())
                        .font(font::BODY)
                        .color(p.text)
                        .truncate(),
                )
                .child(match super::cast::target(s) {
                    _ if s.player.loading => text("Chargement…")
                        .font(font::SMALL)
                        .color(p.dim)
                        .truncate(),
                    Some(on) => text(on).font(font::SMALL).color(p.accent).truncate(),
                    None => text(tr.artist.clone())
                        .font(font::SMALL)
                        .color(p.dim)
                        .truncate(),
                }),
        )
        .child(icon_button(
            "mini/play",
            if s.player.playing() {
                &icons::PAUSE
            } else {
                &icons::PLAY
            },
            22.0,
            p.text,
            "Lecture / pause",
            |s: &mut App| s.toggle(),
        ))
        .child(icon_button(
            "mini/next",
            &icons::NEXT,
            20.0,
            p.text,
            "Suivant",
            |s: &mut App| s.next(),
        ))
        // Thin progress line along the bottom edge.
        .child(
            el().key("mini/progress-track")
                .absolute(14.0, 61.0)
                .size((w - 28.0).max(0.0), 2.0)
                .radius(1.0)
                .fill(Color::WHITE.alpha(0.1))
                .child(
                    el().key("mini/progress")
                        .h(2.0)
                        .w_frac(prog.clamp(0.0, 1.0))
                        .radius(1.0)
                        .fill(p.accent)
                        .frame_motion(rune::Curve::tween(0.26, rune::Easing::LINEAR)),
                ),
        )
}

/// Full-screen player that slides up over everything.
pub fn now_playing(s: &App, cx: &mut Cx<App>, p: &Palette, w: f32, h: f32, safe: [f32; 4]) -> El {
    let [top, right, bottom, left] = safe;
    let cur = s.now_track();
    let cur_key = cur.map(|t| t.id.to_string()).unwrap_or_default();
    let wide = w >= 820.0;
    let (title, artist, album) = match cur {
        Some(t) => (t.title.clone(), t.artist.clone(), t.album.clone()),
        None => ("Rien en lecture".into(), String::new(), String::new()),
    };
    let seek_w = cx
        .layout_size("np/seek-wrap")
        .map(|[w, _]| w)
        .unwrap_or(320.0);

    // Artwork: full size while playing, gently shrinks when paused.
    let avail_h = h - top - bottom - if wide { 160.0 } else { 330.0 };
    let art_size = if wide {
        avail_h.min(w * 0.36).clamp(200.0, 460.0)
    } else {
        (w - 48.0).min(avail_h).clamp(160.0, 420.0)
    };
    let art = el()
        .key("np/art-wrap")
        .size(art_size, art_size)
        .scale(if s.player.playing() { 1.0 } else { 0.88 })
        .motion(BOUNCY)
        .shadow(24.0, 60.0, Color::BLACK.alpha(0.55))
        .radius(22.0)
        .child(
            track_art(s, "np/art", cur, Some(art_size), 22.0, p)
                // Changing track swaps the key: the new artwork slides in.
                .key(format!("np/art-{cur_key}"))
                .transition(Transition::opacity().combined(Transition::scale(0.92)))
                .transition_motion(SMOOTH, SNAPPY),
        );

    let titles = col()
        .key(format!("np/titles-{cur_key}"))
        .w_full()
        .gap(4.0)
        .transition(Transition::opacity().combined(Transition::offset(0.0, 10.0)))
        .child(text(title).font(font::H1).color(p.text).truncate())
        .child(
            text(if album.is_empty() {
                artist
            } else {
                format!("{artist} — {album}")
            })
            .font(font::BODY)
            .color(p.dim)
            .truncate(),
        );

    let controls = col()
        .key("np/controls")
        .w_full()
        .max_w(520.0)
        .gap(14.0)
        .child(titles)
        .child(
            col()
                .w_full()
                .gap(2.0)
                .child(el().key("np/seek-wrap").w_full().child(slider(
                    "np/seek",
                    progress(s),
                    seek_w,
                    6.0,
                    p,
                    p.text,
                    s.scrub.is_none(),
                    seek_change,
                )))
                .child(time_row(s, p)),
        )
        .child(
            row()
                .w_full()
                .justify_center()
                .child(transport(s, p, "np/t", true)),
        )
        .child(
            row()
                .w_full()
                .pt(6.0)
                .gap(8.0)
                .center_y()
                .child(volume(s, cx, p, "np/vol"))
                .child(icon_button(
                    "np/queue",
                    &icons::QUEUE,
                    18.0,
                    if s.show_queue { p.accent } else { p.dim },
                    "File d'attente",
                    |s: &mut App| s.show_queue = !s.show_queue,
                )),
        );

    let top_bar = row()
        .key("np/top")
        .w_full()
        .justify_between()
        .center_y()
        .child(icon_button(
            "np/close",
            &icons::CHEVRON_DOWN,
            24.0,
            p.text,
            "Fermer",
            |s: &mut App| s.now_playing = false,
        ))
        .child(match super::cast::target(s) {
            Some(on) => row()
                .gap(6.0)
                .center_y()
                .child(icon(&icons::CAST, 14.0).color(p.accent))
                .child(text(on).font(font::BODY).color(p.accent)),
            None => row().child(text("EN LECTURE").font(font::NAV).color(p.dim)),
        })
        .child(super::cast::open_button(s, p, "cast/open", 22.0));

    let main: El = if s.show_queue && !wide {
        col()
            .key("np/main-queue")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .gap(16.0)
            .child(queue_panel(s, p))
            .child(controls)
    } else if wide {
        let mut r = row()
            .key("np/main-wide")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .gap(48.0)
            .center()
            .child(art)
            .child(col().w(400.0).child(controls));
        if s.show_queue {
            r = r.child(
                col()
                    .w(320.0)
                    .h_full()
                    .max_h(560.0)
                    .child(queue_panel(s, p)),
            );
        }
        r
    } else {
        col()
            .key("np/main")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .items_center()
            .justify_evenly()
            .child(art)
            .child(controls)
    };

    col()
        .key("now-playing")
        .role("dialog")
        .label("Lecteur")
        .absolute(0.0, 0.0)
        .size(w, h)
        .pt(top + 8.0)
        .pb(bottom + 16.0)
        .pl(left + 20.0)
        .pr(right + 20.0)
        .gap(8.0)
        .fill(p.bg)
        .linear_gradient(
            std::f32::consts::PI,
            [
                (0.0, p.accent.alpha(0.42)),
                (0.55, p.accent.alpha(0.08)),
                (1.0, Color::TRANSPARENT),
            ],
        )
        .transition(Transition::offset(0.0, h))
        .transition_motion(SMOOTH, SMOOTH)
        .on_escape(|s: &mut App, _: &mut Tx| s.now_playing = false)
        // Swipe down anywhere to close.
        .on_drag(|s: &mut App, d: &mut Drag, _: &mut Tx| {
            if d.phase == Phase::Up && d.dy > 80.0 {
                s.now_playing = false;
            }
        })
        .child(top_bar)
        .child(main)
}

fn queue_panel(s: &App, p: &Palette) -> El {
    let next = s.up_next_tracks();
    let mut list = col().key("queue-list").w_full().gap(2.0);
    if next.is_empty() {
        list = list.child(
            text("Rien après ce titre.")
                .font(font::SMALL)
                .color(p.dim)
                .py(12.0),
        );
    }
    for (n, tr) in next.into_iter().enumerate() {
        let offset = n + 1;
        list = list.child(
            row()
                .key(format!("q-{}", tr.id))
                .role("button")
                .label(tr.title.clone())
                .w_full()
                .h(52.0)
                .px(6.0)
                .gap(10.0)
                .center_y()
                .radius(10.0)
                .hover_fill(Color::WHITE.alpha(0.06))
                .motion(SNAPPY)
                .transition(Transition::opacity())
                .on_press(move |s: &mut App| {
                    for _ in 0..offset {
                        s.next();
                    }
                })
                .child(track_art(
                    s,
                    format!("q-art-{}", tr.id),
                    Some(tr),
                    Some(38.0),
                    6.0,
                    p,
                ))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            text(tr.title.clone())
                                .font(font::BODY)
                                .color(p.text)
                                .truncate(),
                        )
                        .child(
                            text(tr.artist.clone())
                                .font(font::SMALL)
                                .color(p.dim)
                                .truncate(),
                        ),
                ),
        );
    }
    col()
        .key("queue")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .padding(12.0)
        .gap(8.0)
        .radius(18.0)
        .fill(Color::BLACK.alpha(0.25))
        .transition(Transition::opacity().combined(Transition::offset(0.0, 20.0)))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(text("À suivre").font(font::H2).color(p.text).grow(1.0))
                .child(super::widgets::pill(
                    "queue/save",
                    None,
                    "Enregistrer comme playlist",
                    false,
                    p,
                    |s: &mut App| s.open_name_sheet(crate::state::NamePurpose::SaveQueue),
                )),
        )
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(rune::ScrollSpec::default())
                .child(list),
        )
}
