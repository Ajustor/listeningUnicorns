//! Update banner and the "About" card of the settings.

use rune::{Color, El, Transition, Tx, col, el, icon, row, text};

use super::theme::{BOUNCY, Palette, SNAPPY, font};
use super::widgets::pill_base;
use crate::icons;
use crate::state::App;
use crate::update::{CURRENT_VERSION, SELF_REPLACE, UpdateState};

fn action(s: &App, p: &Palette) -> Option<El> {
    Some(match &s.update {
        UpdateState::Available(_) => {
            let label = if SELF_REPLACE {
                "Mettre à jour"
            } else {
                "Télécharger"
            };
            pill_base("update-go", Some(&icons::REFRESH), label, true, p)
                .on_press(|s: &mut App, tx: &mut Tx| s.install_update(tx))
        }
        UpdateState::Downloading(_) => pill_base("update-go", None, "Téléchargement…", false, p),
        UpdateState::Installed(_) => {
            pill_base("update-go", Some(&icons::REFRESH), "Redémarrer", true, p)
                .on_press(|s: &mut App, tx: &mut Tx| s.restart(tx))
        }
        _ => return None,
    })
}

/// Floating card shown when a newer version exists.
pub fn banner(s: &App, p: &Palette, width: f32, top: f32, wide: bool) -> Option<El> {
    if s.update_dismissed {
        return None;
    }
    let version = match &s.update {
        UpdateState::Available(r) | UpdateState::Downloading(r) | UpdateState::Installed(r) => {
            r.version.clone()
        }
        _ => return None,
    };
    let card_w = if wide {
        380.0
    } else {
        (width - 24.0).max(200.0)
    };
    let x = if wide { width - card_w - 24.0 } else { 12.0 };
    let card = row()
        .key("update-banner")
        .role("alert")
        .label(format!("Version {version} disponible"))
        .absolute(x, top + 12.0)
        .w(card_w)
        .padding(14.0)
        .gap(12.0)
        .center_y()
        .radius(18.0)
        .fill(p.surface_hi)
        .border(1.0, p.accent.alpha(0.35))
        .shadow(10.0, 30.0, Color::BLACK.alpha(0.5))
        .transition(Transition::offset(0.0, -30.0).combined(Transition::opacity()))
        .transition_motion(BOUNCY, SNAPPY)
        .child(
            el().size(38.0, 38.0)
                .radius(19.0)
                .center()
                .fill(p.accent.alpha(0.18))
                .child(icon(&icons::REFRESH, 18.0).color(p.accent)),
        )
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(text("Nouvelle version").font(font::BODY).color(p.text))
                .child(
                    text(format!("{CURRENT_VERSION} → {version}"))
                        .font(font::SMALL)
                        .color(p.dim),
                ),
        )
        .child(action(s, p)?)
        .child(
            el().key("update-close")
                .role("button")
                .label("Plus tard")
                .size(28.0, 28.0)
                .radius(14.0)
                .center()
                .hover_fill(Color::WHITE.alpha(0.08))
                .on_press(|s: &mut App| s.update_dismissed = true)
                .child(icon(&icons::CLOSE, 12.0).color(p.dim)),
        );
    Some(card)
}

/// Settings card: version, status and a manual check.
pub fn about(s: &App, p: &Palette) -> El {
    let status = match &s.update {
        UpdateState::Idle => "Mises à jour vérifiées au démarrage.".to_string(),
        UpdateState::Checking => "Recherche d'une mise à jour…".to_string(),
        UpdateState::UpToDate => "L'application est à jour.".to_string(),
        UpdateState::Available(r) => format!("Version {} disponible.", r.version),
        UpdateState::Downloading(r) => format!("Téléchargement de la version {}…", r.version),
        UpdateState::Installed(r) => format!(
            "Version {} installée : redémarre pour l'utiliser.",
            r.version
        ),
        UpdateState::Failed(e) => format!("Échec : {e}"),
    };
    let mut buttons = row().gap(10.0).flex_wrap();
    if let Some(a) = action(s, p) {
        buttons = buttons.child(a);
    } else {
        let busy = matches!(s.update, UpdateState::Checking);
        buttons = buttons.child(
            pill_base(
                "update-check",
                Some(&icons::REFRESH),
                if busy {
                    "Recherche…"
                } else {
                    "Rechercher une mise à jour"
                },
                false,
                p,
            )
            .on_press(|s: &mut App| s.check_updates(true)),
        );
    }
    col()
        .gap(12.0)
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(text("Version").font(font::BODY).color(p.dim))
                .child(text(CURRENT_VERSION).font(font::BODY).color(p.text)),
        )
        .child(text(status).font(font::SMALL).color(p.dim).wrap())
        .child(buttons)
}
