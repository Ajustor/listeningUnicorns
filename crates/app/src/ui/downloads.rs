//! Downloads: the badge counting what is in flight and the panel listing it.

use rune::{col, el, icon, row, text, Color, Drag, El, Phase, ScrollSpec, Transition, Tx};

use super::theme::{font, Palette, SMOOTH, SNAPPY, WIDE};
use super::widgets::{icon_button, pill, progress_bar};
use crate::icons;
use crate::state::{App, DownloadRow, DownloadState};

/// The count pill (sidebar on desktop, right of the mini player on phones).
/// Empty while nothing is downloading.
pub fn badge(s: &App, p: &Palette, phone: bool) -> El {
    if s.downloads.is_empty() {
        return el().key("downloads/none");
    }
    let n = s.downloads.len();
    let pill = row()
        .key("downloads/badge")
        .role("button")
        .label(format!(
            "{n} téléchargement{} en cours",
            if n > 1 { "s" } else { "" }
        ))
        .h(36.0)
        .px(12.0)
        .gap(8.0)
        .center_y()
        .radius(18.0)
        .fill(p.accent.alpha(0.16))
        .border(1.0, p.accent.alpha(0.35))
        .hover_brightness(1.15)
        .press_scale(0.94)
        .motion(SNAPPY)
        .transition(Transition::scale(0.7).combined(Transition::opacity()))
        .on_press(|s: &mut App| s.show_downloads = !s.show_downloads)
        .child(icon(&icons::DOWNLOAD, 16.0).color(p.accent))
        .child(text(n.to_string()).font(font::SMALL).color(p.accent));
    if phone {
        pill.mr(8.0).mb(6.0)
    } else {
        pill.mt(10.0).ml(12.0).self_start()
    }
}

fn line(r: &DownloadRow, p: &Palette) -> El {
    let id = r.id;
    let (value, mut note) = match (r.state, r.percent()) {
        (DownloadState::Waiting, _) => (None, "En attente".to_string()),
        (DownloadState::Running, Some(pc)) => (Some(pc as f32 / 100.0), format!("{pc} %")),
        (DownloadState::Running, None) if r.done > 0 => (None, megabytes(r.done)),
        (DownloadState::Running, None) => (None, "En cours".to_string()),
    };
    if let (DownloadState::Running, Some(rate)) = (r.state, r.rate) {
        note = format!("{note} · {}/s", megabytes(rate));
    }
    row()
        .key(format!("downloads/row/{id}"))
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(6.0)
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .child(
                            text(r.title.clone())
                                .font(font::BODY)
                                .color(p.text)
                                .grow(1.0)
                                .min_w(0.0)
                                .truncate(),
                        )
                        .child(text(note).font(font::TINY).color(p.dim)),
                )
                .child(progress_bar(
                    &format!("downloads/bar/{id}"),
                    value,
                    4.0,
                    p.accent,
                )),
        )
        .child(icon_button(
            format!("downloads/cancel/{id}"),
            &icons::CLOSE,
            16.0,
            p.dim,
            "Annuler",
            move |s: &mut App| s.cancel_download(id),
        ))
}

/// The downloads sheet: a card over a scrim, one line per download.
pub fn panel(s: &App, p: &Palette, w: f32, h: f32, safe: [f32; 4]) -> El {
    let [top, _, bottom, _] = safe;
    let wide = w >= WIDE;
    let card_w = if wide { 440.0 } else { (w - 24.0).max(200.0) };

    let mut list = col().key("downloads/list").w_full().gap(14.0);
    if s.downloads.is_empty() {
        list = list.child(
            text("Aucun téléchargement en cours")
                .font(font::SMALL)
                .color(p.faint)
                .py(20.0)
                .w_full()
                .center(),
        );
    }
    for r in &s.downloads {
        list = list.child(line(r, p));
    }

    let header = row()
        .w_full()
        .gap(4.0)
        .center_y()
        .child(
            text("Téléchargements")
                .font(font::H2)
                .color(p.text)
                .grow(1.0),
        )
        .child(icon_button(
            "downloads/close",
            &icons::CLOSE,
            18.0,
            p.dim,
            "Fermer",
            |s: &mut App| s.show_downloads = false,
        ));

    let mut card = col()
        .key("downloads/panel")
        .role("dialog")
        .label("Téléchargements")
        .w(card_w)
        .max_h(h - top - bottom - 48.0)
        .padding(16.0)
        .gap(14.0)
        .radius(22.0)
        .fill(p.surface)
        .border(1.0, p.line)
        .shadow(20.0, 60.0, Color::BLACK.alpha(0.5))
        .transition(Transition::offset(0.0, 40.0).combined(Transition::opacity()))
        .transition_motion(SMOOTH, SNAPPY)
        .on_press(|_s: &mut App| {})
        .on_drag(|s: &mut App, d: &mut Drag, _: &mut Tx| {
            if d.phase == Phase::Up && d.dy > 100.0 && d.dx.abs() < 60.0 {
                s.show_downloads = false;
            }
        })
        .child(header)
        .child(
            el().key("downloads/scroll")
                .w_full()
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(list),
        );
    if !s.downloads.is_empty() {
        card = card.child(row().w_full().justify_end().child(pill(
            "downloads/cancel-all",
            None,
            "Tout annuler",
            false,
            p,
            |s: &mut App| s.cancel_all_downloads(),
        )));
    }

    el().key("downloads")
        .absolute(0.0, 0.0)
        .size(w, h)
        .center()
        .fill(Color::BLACK.alpha(0.55))
        .transition(Transition::opacity())
        .on_press(|s: &mut App| s.show_downloads = false)
        .child(card)
}

/// `1 234 567` → `1,2 Mo`; under a megabyte `850 ko`, from 100 Mo no decimal.
pub(crate) fn megabytes(bytes: u64) -> String {
    if bytes < 1_000_000 {
        format!("{} ko", bytes / 1000)
    } else if bytes >= 100_000_000 {
        format!("{} Mo", bytes / 1_000_000)
    } else {
        format!("{:.1} Mo", bytes as f64 / 1e6).replace('.', ",")
    }
}
