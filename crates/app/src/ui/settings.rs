//! Settings: music folder, rescan, stats, shortcuts.

use rune::{Color, El, FileDialogOptions, col, el, icon, row, text, text_input};

use super::theme::{Palette, font};
use super::widgets::{pill, pill_base};
use crate::icons;
use crate::platform::Access;
use crate::state::App;

pub fn page(s: &App, p: &Palette, pad: f32) -> El {
    let field = text_input(&s.music_dir, font::BODY)
        .key("dir-field")
        .label("Dossier de musique")
        .placeholder("/chemin/vers/ma/musique", p.faint)
        .color(p.text)
        .single_line()
        .grow(1.0)
        .on_edit(|s: &mut App| &mut s.music_dir)
        .on_submit(|s: &mut App, _| s.scan());

    let dir_box = row()
        .key("dir-box")
        .w_full()
        .h(46.0)
        .px(14.0)
        .gap(10.0)
        .center_y()
        .radius(12.0)
        .fill(Color::WHITE.alpha(0.06))
        .child(icon(&icons::FOLDER, 18.0).color(p.dim))
        .child(field);

    let mut buttons = row().key("dir-actions").gap(10.0).flex_wrap();
    buttons = buttons.child(
        pill_base("browse", Some(&icons::FOLDER), "Parcourir…", false, p).on_press(
            |s: &mut App, tx: &mut rune::Tx| {
                if cfg!(any(target_os = "android", target_os = "ios")) {
                    s.open_browser();
                    return;
                }
                // System dialog on desktop; the in-app browser if there is none.
                tx.open_folder(
                    FileDialogOptions::default(),
                    |s: &mut App, res, _| match res {
                        Ok(Some(path)) => s.set_dir_and_scan(path),
                        Ok(None) => {}
                        Err(_) => s.open_browser(),
                    },
                );
            },
        ),
    );
    let scan_label = if s.scanning { "Analyse…" } else { "Analyser" };
    buttons = buttons.child(pill(
        "rescan",
        Some(&icons::REFRESH),
        scan_label,
        true,
        p,
        |s: &mut App| s.scan(),
    ));

    let card = |key: &str, title: &str, body: El| {
        col()
            .key(key.to_string())
            .w_full()
            .max_w(640.0)
            .padding(18.0)
            .gap(14.0)
            .radius(18.0)
            .fill(p.surface)
            .child(text(title.to_string()).font(font::H2).color(p.text))
            .child(body)
    };

    let stats = row()
        .gap(28.0)
        .flex_wrap()
        .child(stat("Titres", s.tracks.len(), p))
        .child(stat("Albums", s.albums.len(), p))
        .child(stat("Artistes", s.artists.len(), p));

    let mut keys = col().gap(8.0);
    for (k, what) in [
        ("Espace", "Lecture / pause"),
        ("← / →", "Reculer / avancer de 10 s"),
        ("N / P", "Titre suivant / précédent"),
        ("S / R", "Aléatoire / répétition"),
        ("Échap", "Fermer le lecteur"),
    ] {
        keys = keys.child(
            row()
                .gap(12.0)
                .center_y()
                .child(
                    el().px(8.0)
                        .py(3.0)
                        .radius(6.0)
                        .fill(Color::WHITE.alpha(0.08))
                        .child(text(k).font(font::TINY).color(p.text)),
                )
                .child(text(what).font(font::SMALL).color(p.dim)),
        );
    }

    col()
        .key("settings-page")
        .w_full()
        .px(pad)
        .pt(pad + 4.0)
        .pb(32.0)
        .gap(16.0)
        .child(text("Réglages").font(font::HERO).color(p.text))
        .child(if s.access == Access::Granted {
            el()
        } else {
            card(
                "card-access",
                "Autorisation",
                super::folders::access_card(s, p),
            )
        })
        .child(card(
            "card-dir",
            "Bibliothèque",
            col()
                .gap(12.0)
                .child(
                    text(
                        "Dossier analysé (sous-dossiers compris) : mp3, flac, ogg, opus, m4a, wav…",
                    )
                    .font(font::SMALL)
                    .color(p.dim)
                    .wrap(),
                )
                .child(dir_box)
                .child(buttons),
        ))
        .child(super::sources::card(s, p))
        .child(card(
            "card-trusted",
            "Appareils autorisés",
            super::cast::trusted(s, p),
        ))
        .child(card("card-stats", "Statistiques", stats))
        .child(card("card-keys", "Raccourcis clavier", keys))
        .child(card("card-about", "À propos", super::update::about(s, p)))
}

fn stat(label: &str, n: usize, p: &Palette) -> El {
    col()
        .gap(2.0)
        .child(text(n.to_string()).font(font::H1).color(p.accent))
        .child(text(label.to_string()).font(font::SMALL).color(p.dim))
}
