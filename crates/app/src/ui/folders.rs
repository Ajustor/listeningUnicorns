//! Folder browser sheet and the storage-permission card.

use rune::{Color, Drag, El, Phase, ScrollSpec, Transition, Tx, col, el, icon, row, text};

use super::theme::{Palette, SMOOTH, SNAPPY, font};
use super::widgets::{icon_button, pill};
use crate::folders::Browser;
use crate::icons;
use crate::platform::{self, Access};
use crate::state::App;

/// Shown instead of the library while Android hasn't granted access.
pub fn access_card(s: &App, p: &Palette) -> El {
    let denied = s.access == Access::Denied;
    col()
        .key("access")
        .w_full()
        .py(56.0)
        .px(24.0)
        .gap(12.0)
        .items_center()
        .transition(Transition::opacity().combined(Transition::offset(0.0, 12.0)))
        .child(
            el().size(72.0, 72.0)
                .radius(36.0)
                .center()
                .fill(p.accent.alpha(0.14))
                .child(icon(&icons::LOCK, 30.0).color(p.accent)),
        )
        .child(text("Accès à ta musique").font(font::H2).color(p.text))
        .child(
            text(if denied {
                "L'app a besoin de l'autorisation « Musique et audio » pour lire les fichiers de ton téléphone."
            } else {
                "Autorise l'accès à tes fichiers audio pour remplir la bibliothèque."
            })
            .font(font::SMALL)
            .color(p.dim)
            .wrap()
            .max_w(320.0),
        )
        .child(
            row()
                .gap(10.0)
                .pt(6.0)
                .flex_wrap()
                .justify_center()
                .child(pill(
                    "access-ask",
                    Some(&icons::CHECK),
                    "Autoriser",
                    true,
                    p,
                    |s: &mut App| s.ask_access(),
                ))
                .child(pill("access-settings", Some(&icons::SETTINGS), "Réglages", false, p, |s: &mut App| {
                    if !platform::open_app_settings() {
                        s.toast("Ouvre les réglages Android de l'app");
                    }
                })),
        )
}

/// Full-window sheet to pick the music folder.
pub fn sheet(s: &App, b: &Browser, p: &Palette, w: f32, h: f32, safe: [f32; 4]) -> El {
    let [top, right, bottom, left] = safe;
    let wide = w >= super::theme::WIDE;
    let (sheet_w, sheet_h) = if wide {
        (560.0_f32.min(w - 48.0), (h - 96.0).min(720.0))
    } else {
        (w, h)
    };

    let up = b.parent();
    let header = row()
        .key("fb/top")
        .w_full()
        .gap(4.0)
        .center_y()
        .child(match up {
            Some(parent) => icon_button(
                "fb/up",
                &icons::CHEVRON_LEFT,
                22.0,
                p.text,
                "Dossier parent",
                move |s: &mut App| {
                    if let Some(b) = &mut s.browser {
                        b.enter(parent.clone());
                    }
                },
            ),
            None => el().size(46.0, 46.0),
        })
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(text(b.title()).font(font::H2).color(p.text).truncate())
                .child(
                    text(b.path.to_string_lossy().into_owned())
                        .font(font::TINY)
                        .color(p.faint)
                        .truncate(),
                ),
        )
        .child(icon_button(
            "fb/close",
            &icons::CLOSE,
            18.0,
            p.dim,
            "Fermer",
            |s: &mut App| s.browser = None,
        ));

    // Storage roots as chips.
    let all_roots = platform::roots();
    // The closest root containing the current folder.
    let current = all_roots
        .iter()
        .enumerate()
        .filter(|(_, (_, r))| b.path.starts_with(r))
        .max_by_key(|(_, (_, r))| r.components().count())
        .map(|(i, _)| i);
    let mut roots = row().key("fb/roots").w_full().gap(8.0).flex_wrap();
    for (i, (label, path)) in all_roots.into_iter().enumerate() {
        let on = current == Some(i);
        roots = roots.child(
            row()
                .key(format!("fb/root-{i}"))
                .role("button")
                .label(label.clone())
                .px(12.0)
                .h(32.0)
                .center_y()
                .radius(16.0)
                .fill(if on {
                    p.accent.alpha(0.18)
                } else {
                    Color::WHITE.alpha(0.06)
                })
                .hover_brightness(1.15)
                .press_scale(0.96)
                .motion(SNAPPY)
                .on_press(move |s: &mut App| {
                    if let Some(b) = &mut s.browser {
                        b.enter(path.clone());
                    }
                })
                .child(
                    text(label)
                        .font(font::SMALL)
                        .color(if on { p.accent } else { p.dim }),
                ),
        );
    }

    let mut list = col()
        .key(format!("fb/list-{}", b.path.display()))
        .w_full()
        .gap(2.0)
        .transition(Transition::opacity().combined(Transition::offset(14.0, 0.0)));
    if let Some(err) = &b.error {
        list = list.child(
            col()
                .w_full()
                .py(32.0)
                .gap(12.0)
                .items_center()
                .child(text(err.clone()).font(font::BODY).color(p.dim))
                .child(if s.access == Access::Granted {
                    el()
                } else {
                    pill(
                        "fb/ask",
                        Some(&icons::CHECK),
                        "Autoriser l'accès",
                        true,
                        p,
                        |s: &mut App| s.ask_access(),
                    )
                }),
        );
    } else if b.dirs.is_empty() {
        list = list.child(
            text("Aucun sous-dossier")
                .font(font::SMALL)
                .color(p.faint)
                .py(24.0)
                .w_full()
                .center(),
        );
    }
    for d in &b.dirs {
        let path = d.path.clone();
        let plus = if d.more { "+" } else { "" };
        let sub = match d.songs {
            0 => None,
            1 => Some(format!("1{plus} titre")),
            n => Some(format!("{n}{plus} titres")),
        };
        let mut info = col().grow(1.0).min_w(0.0).gap(1.0).child(
            text(d.name.clone())
                .font(font::BODY)
                .color(p.text)
                .truncate(),
        );
        if let Some(sub) = sub {
            info = info.child(text(sub).font(font::TINY).color(p.accent));
        }
        list = list.child(
            row()
                .key(format!("fb/d-{}", d.name))
                .role("button")
                .label(d.name.clone())
                .w_full()
                .h(56.0)
                .px(10.0)
                .gap(12.0)
                .center_y()
                .radius(12.0)
                .hover_fill(Color::WHITE.alpha(0.06))
                .press_scale(0.98)
                .motion(SNAPPY)
                .on_press(move |s: &mut App| {
                    if let Some(b) = &mut s.browser {
                        b.enter(path.clone());
                    }
                })
                .child(
                    el().size(38.0, 38.0)
                        .radius(10.0)
                        .center()
                        .fill(if d.songs > 0 {
                            p.accent.alpha(0.16)
                        } else {
                            Color::WHITE.alpha(0.06)
                        })
                        .child(icon(&icons::FOLDER, 18.0).color(if d.songs > 0 {
                            p.accent
                        } else {
                            p.dim
                        })),
                )
                .child(info)
                .child(icon(&icons::CHEVRON_RIGHT, 16.0).color(p.faint)),
        );
    }

    let total = b.songs + b.dirs.iter().map(|d| d.songs).sum::<usize>();
    let plus = if b.dirs.iter().any(|d| d.more) {
        "+"
    } else {
        ""
    };
    let here = match total {
        0 => "Aucun titre trouvé ici pour l'instant".to_string(),
        1 => "1 titre dans ce dossier".to_string(),
        n => format!("{n}{plus} titres dans ce dossier et ses sous-dossiers"),
    };
    let footer = col()
        .key("fb/foot")
        .w_full()
        .pt(12.0)
        .gap(10.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], p.line)
        .child(text(here).font(font::SMALL).color(p.dim).wrap())
        .child(
            row().w_full().justify_end().child(
                pill(
                    "fb/pick",
                    Some(&icons::CHECK),
                    "Utiliser ce dossier",
                    true,
                    p,
                    |s: &mut App| s.pick_browsed(),
                )
                .opacity(if b.error.is_some() { 0.4 } else { 1.0 }),
            ),
        );

    let panel = col()
        .key("fb/panel")
        .role("dialog")
        .label("Choisir le dossier de musique")
        .size(sheet_w, sheet_h)
        .gap(12.0)
        .fill(p.surface)
        .on_escape(|s: &mut App, _: &mut Tx| close_or_up(s))
        .child(header)
        .child(roots)
        .child(
            el().key("fb/scroll")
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
                    s.browser = None;
                }
            })
    };

    el().key("fb")
        .absolute(0.0, 0.0)
        .size(w, h)
        .center()
        .fill(if wide {
            Color::BLACK.alpha(0.55)
        } else {
            Color::TRANSPARENT
        })
        .transition(Transition::opacity())
        .on_press(|s: &mut App| {
            if s.browser.is_some() {
                s.browser = None;
            }
        })
        .child(panel.on_press(|_s: &mut App| {}))
}

/// Back / Escape: one folder up, then close.
pub fn close_or_up(s: &mut App) {
    let Some(b) = &mut s.browser else { return };
    match b.parent() {
        Some(parent) if !platform::roots().iter().any(|(_, r)| *r == b.path) => b.enter(parent),
        _ => s.browser = None,
    }
}
