//! Cast between devices: the « Diffuser sur… » sheet, the pairing question
//! of the receiver and its « Diffusé depuis » banner.

use domain::entities::cast::{DeviceKind, CAST_PROTO};
use rune::{Color, Drag, El, Icon, Phase, ScrollSpec, Transition, Tx, col, el, icon, row, text};

use super::theme::{BOUNCY, Palette, SMOOTH, SNAPPY, WIDE, font};
use super::widgets::{icon_button, pill};
use crate::icons;
use crate::state::App;

/// What the sheet says when no device answers.
pub const NO_DEVICE: &str =
    "Aucun appareil trouvé — l'app doit être ouverte sur l'autre appareil, sur le même Wi-Fi";

/// « Sur <nom> » while playback is cast elsewhere.
pub fn target(s: &App) -> Option<String> {
    s.casting_to.as_ref().map(|name| format!("Sur {name}"))
}

/// The « Diffuser » button (accent while casting).
pub fn open_button(s: &App, p: &Palette, key: &str, size: f32) -> El {
    let color = if s.casting_to.is_some() {
        p.accent
    } else {
        p.dim
    };
    icon_button(
        key.to_string(),
        &icons::CAST,
        size,
        color,
        "Diffuser",
        |s: &mut App| s.open_cast_sheet(),
    )
}

/// One line of the sheet: an icon, a name and an optional state below it.
fn device_row(
    key: String,
    ic: &'static Icon,
    name: String,
    sub: Option<String>,
    on: bool,
    enabled: bool,
    p: &Palette,
) -> El {
    let (fg, sub_color) = match (enabled, on) {
        (false, _) => (p.faint, p.faint),
        (true, true) => (p.accent, p.accent.alpha(0.8)),
        (true, false) => (p.text, p.dim),
    };
    let mut names = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .child(text(name.clone()).font(font::BODY).color(fg).truncate());
    if let Some(sub) = sub {
        names = names.child(text(sub).font(font::SMALL).color(sub_color).truncate());
    }
    let mut r = row()
        .key(key)
        .label(name)
        .w_full()
        .h(56.0)
        .px(12.0)
        .gap(12.0)
        .center_y()
        .radius(12.0)
        .fill(if on {
            p.accent.alpha(0.14)
        } else {
            Color::TRANSPARENT
        })
        .motion(SNAPPY)
        .child(
            el().size(36.0, 36.0)
                .radius(18.0)
                .center()
                .fill(Color::WHITE.alpha(if enabled { 0.06 } else { 0.03 }))
                .child(icon(ic, 18.0).color(fg)),
        )
        .child(names)
        .child(icon(&icons::CHECK, 16.0).color(if on { p.accent } else { Color::TRANSPARENT }));
    if enabled {
        r = r
            .role("button")
            .hover_fill(Color::WHITE.alpha(0.06))
            .press_scale(0.98);
    }
    r
}

/// The « Diffuser sur… » sheet: this device first, then the devices found.
/// Bottom sheet on a phone, centred card on a wide window.
pub fn sheet(s: &App, p: &Palette, w: f32, h: f32, safe: [f32; 4]) -> Option<El> {
    if !s.cast_sheet {
        return None;
    }
    let [_, right, bottom, left] = safe;
    let wide = w >= WIDE;

    let header = row()
        .key("cast/top")
        .w_full()
        .gap(4.0)
        .center_y()
        .child(
            text("Diffuser sur…")
                .font(font::H2)
                .color(p.text)
                .grow(1.0)
                .min_w(0.0)
                .pl(10.0)
                .truncate(),
        )
        .child(icon_button(
            "cast/close",
            &icons::CLOSE,
            18.0,
            p.dim,
            "Fermer",
            |s: &mut App| s.close_cast_sheet(),
        ));

    let here_name = s.cast.as_ref().map(|hub| hub.name().to_string());
    let mut list = col().key("cast/list").w_full().gap(2.0).child(
        device_row(
            "cast/here".into(),
            &icons::VOLUME,
            "Cet appareil".into(),
            here_name,
            s.casting_to.is_none(),
            true,
            p,
        )
        .on_press(|s: &mut App| s.cast_here()),
    );

    list = list.child(
        row()
            .key("cast/found")
            .w_full()
            .pt(10.0)
            .px(12.0)
            .gap(8.0)
            .center_y()
            .child(
                text("Sur le réseau")
                    .font(font::NAV)
                    .color(p.faint)
                    .grow(1.0),
            )
            .child(text("Recherche…").font(font::TINY).color(p.faint)),
    );

    let devices = s.cast_devices();
    if devices.is_empty() {
        list = list.child(
            text(NO_DEVICE)
                .key("cast/empty")
                .font(font::SMALL)
                .color(p.dim)
                .wrap()
                .px(12.0)
                .py(14.0),
        );
    }
    for d in devices {
        let chromecast = d.kind == DeviceKind::Chromecast;
        let enabled = chromecast || d.proto == CAST_PROTO;
        let on = s.casting_to.as_deref() == Some(d.name.as_str());
        let waiting = s.cast_waiting.as_deref() == Some(d.id.as_str());
        let sub = if chromecast {
            Some(
                if on {
                    "Diffusion en cours"
                } else if waiting {
                    "Connexion…"
                } else {
                    "Chromecast"
                }
                .to_string(),
            )
        } else if !enabled {
            Some("Mise à jour nécessaire".to_string())
        } else if waiting {
            Some("En attente d'acceptation…".to_string())
        } else if on {
            Some("Diffusion en cours".to_string())
        } else {
            None
        };
        let r = device_row(
            format!("cast/device/{}", d.id),
            &icons::SPEAKER,
            d.name.clone(),
            sub,
            on,
            enabled,
            p,
        );
        // A Chromecast still connecting: a second tap would start over.
        list = list.child(if enabled && !on && !(chromecast && waiting) {
            r.on_press(move |s: &mut App| s.cast_to(d.clone()))
        } else {
            r
        });
    }

    let panel = col()
        .key("cast/sheet")
        .role("dialog")
        .label("Diffuser sur…")
        .w(if wide { 440.0_f32.min(w - 48.0) } else { w })
        .max_h(if wide { (h - 96.0).min(560.0) } else { h * 0.8 })
        .gap(8.0)
        .fill(p.surface)
        .on_escape(|s: &mut App, _: &mut Tx| s.close_cast_sheet())
        .on_press(|_s: &mut App| {})
        .child(header)
        .child(
            el().key("cast/scroll")
                .w_full()
                .shrink()
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(list),
        );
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
            .pt(14.0)
            .pb(bottom + 16.0)
            .pl(left + 12.0)
            .pr(right + 12.0)
            .radius(22.0)
            .border_sides([1.0, 0.0, 0.0, 0.0], p.line)
            .transition(Transition::offset(0.0, h * 0.6))
            .transition_motion(SMOOTH, SMOOTH)
            // Swipe down to close.
            .on_drag(|s: &mut App, d: &mut Drag, _: &mut Tx| {
                if d.phase == Phase::Up && d.dy > 80.0 && d.dx.abs() < 60.0 {
                    s.close_cast_sheet();
                }
            })
    };

    let scrim = col()
        .key("cast")
        .absolute(0.0, 0.0)
        .size(w, h)
        .items_center()
        .fill(Color::BLACK.alpha(0.55))
        .transition(Transition::opacity())
        .on_press(|s: &mut App| s.close_cast_sheet());
    let scrim = if wide {
        scrim.justify_center()
    } else {
        scrim.justify_end()
    };
    Some(scrim.child(panel))
}

/// The receiver's question: « Accepter « Pixel 8 » ? ».
pub fn pair_dialog(s: &App, p: &Palette, w: f32, h: f32) -> Option<El> {
    let ask = s.pair_ask.as_ref()?;
    let card = col()
        .key("cast/pair")
        .role("dialog")
        .label("Demande de diffusion")
        .w((w - 32.0).min(420.0))
        .max_h(h - 48.0)
        .padding(18.0)
        .gap(14.0)
        .radius(22.0)
        .fill(p.surface)
        .border(1.0, p.accent.alpha(0.35))
        .shadow(20.0, 60.0, Color::BLACK.alpha(0.5))
        .transition(Transition::offset(0.0, 40.0).combined(Transition::opacity()))
        .transition_motion(BOUNCY, SNAPPY)
        .on_escape(|s: &mut App, _: &mut Tx| s.answer_pair(false))
        .on_press(|_s: &mut App| {})
        .child(
            el().size(44.0, 44.0)
                .radius(22.0)
                .center()
                .fill(p.accent.alpha(0.18))
                .child(icon(&icons::CAST, 20.0).color(p.accent)),
        )
        .child(
            text(format!("Accepter « {} » ?", ask.name))
                .font(font::H2)
                .color(p.text)
                .wrap(),
        )
        .child(
            text(format!(
                "{} pourra diffuser sa musique sur cet appareil. Tu peux le retirer dans les réglages.",
                ask.name
            ))
            .font(font::SMALL)
            .color(p.dim)
            .wrap(),
        )
        .child(
            row()
                .gap(10.0)
                .flex_wrap()
                .child(pill(
                    "cast/pair/refuse",
                    None,
                    "Refuser",
                    false,
                    p,
                    |s: &mut App| s.answer_pair(false),
                ))
                .child(pill(
                    "cast/pair/accept",
                    Some(&icons::CHECK),
                    "Accepter",
                    true,
                    p,
                    |s: &mut App| s.answer_pair(true),
                )),
        );
    // The question needs an answer: tapping beside it does nothing.
    Some(
        el().key("cast/pair-scrim")
            .absolute(0.0, 0.0)
            .size(w, h)
            .center()
            .fill(Color::BLACK.alpha(0.55))
            .transition(Transition::opacity())
            .on_press(|_s: &mut App| {})
            .child(card),
    )
}

/// « Diffusé depuis <nom> » with what plays, pause and « Arrêter ».
pub fn banner(s: &App, p: &Palette) -> Option<El> {
    let from = s.receiving_from.as_ref()?;
    let mut names = col().grow(1.0).shrink().min_w(0.0).gap(2.0).child(
        text(format!("Diffusé depuis {from}"))
            .font(font::BODY)
            .color(p.text)
            .truncate(),
    );
    if let Some((title, artist)) = &s.player.external {
        let line = if artist.is_empty() {
            title.clone()
        } else {
            format!("{title} — {artist}")
        };
        names = names.child(text(line).font(font::SMALL).color(p.dim).truncate());
    }
    Some(
        row()
            .key("cast/banner")
            .role("status")
            .w_full()
            .px(12.0)
            .py(8.0)
            .gap(10.0)
            .center_y()
            .fill(p.surface_hi.mix(p.accent, 0.12))
            .border_sides([1.0, 0.0, 0.0, 0.0], p.accent.alpha(0.3))
            .transition(Transition::offset(0.0, 40.0).combined(Transition::opacity()))
            .transition_motion(BOUNCY, SNAPPY)
            .child(icon(&icons::CAST, 18.0).color(p.accent))
            .child(names)
            .child(icon_button(
                "cast/toggle",
                if s.player.playing() {
                    &icons::PAUSE
                } else {
                    &icons::PLAY
                },
                18.0,
                p.text,
                "Lecture / pause",
                |s: &mut App| s.toggle(),
            ))
            .child(pill(
                "cast/stop",
                None,
                "Arrêter",
                false,
                p,
                |s: &mut App| s.stop_receiving(),
            )),
    )
}

/// The devices allowed to cast here, each with « Retirer » (settings).
pub fn trusted(s: &App, p: &Palette) -> El {
    let list = s.trusted_devices();
    let mut c = col().key("settings/trusted").gap(8.0).child(
        text("Ces appareils peuvent diffuser sur celui-ci sans demander.")
            .font(font::SMALL)
            .color(p.dim)
            .wrap(),
    );
    if list.is_empty() {
        c = c.child(
            text("Aucun appareil autorisé pour l'instant.")
                .font(font::SMALL)
                .color(p.faint),
        );
    }
    for d in list {
        let id = d.id.clone();
        c = c.child(
            row()
                .key(format!("settings/trusted/{}", d.id))
                .w_full()
                .gap(12.0)
                .center_y()
                .child(icon(&icons::SPEAKER, 18.0).color(p.dim))
                .child(
                    text(d.name.clone())
                        .font(font::BODY)
                        .color(p.text)
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                )
                .child(pill(
                    &format!("settings/trusted/{}/remove", d.id),
                    None,
                    "Retirer",
                    false,
                    p,
                    move |s: &mut App| s.remove_trusted(&id),
                )),
        );
    }
    c
}
