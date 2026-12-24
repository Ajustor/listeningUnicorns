//! Settings › Sources: the personal servers (Subsonic) and Bandcamp
//! collections the app can browse and download from, their add / edit form
//! and the "delete files too?" question.

use domain::entities::source::{Source, SourceKind};
use infrastructure::remote::bandcamp;
use rune::{Color, El, TextEdit, Transition, Tx, col, el, row, text, text_input};

use super::theme::{Palette, SMOOTH, SNAPPY, font, rgb};
use super::widgets::{icon_button, pill, pill_base};
use crate::icons;
use crate::state::{App, QUALITY_RAW, STREAM_QUALITIES, SourceForm, unix_now};

/// The "Sources" card: the list, the form (when open) and the offline folder.
pub fn card(s: &App, p: &Palette) -> El {
    let mut body = col().key("settings/sources").gap(12.0).child(
        text("Serveurs personnels (Subsonic, Navidrome…) et collection Bandcamp : parcourir et télécharger.")
            .font(font::SMALL)
            .color(p.dim)
            .wrap(),
    );
    for src in s.sources.sources() {
        body = body.child(source_row(s, src, p));
    }
    body = match &s.source_form {
        Some(form) => body.child(form_view(form, p)),
        None => body.child(
            row()
                .key("sources/add-row")
                .gap(10.0)
                .flex_wrap()
                .child(pill(
                    "sources/add",
                    Some(&icons::DOWNLOAD),
                    "Ajouter un serveur",
                    true,
                    p,
                    |s: &mut App| s.open_source_form(None),
                ))
                .child(pill(
                    "sources/add-bandcamp",
                    Some(&icons::DOWNLOAD),
                    "Ajouter Bandcamp",
                    false,
                    p,
                    |s: &mut App| s.open_source_form_kind(SourceKind::Bandcamp),
                ))
                .child(pill(
                    "sources/add-jamendo",
                    Some(&icons::DOWNLOAD),
                    "Ajouter Jamendo",
                    false,
                    p,
                    |s: &mut App| s.open_source_form_kind(SourceKind::Jamendo),
                ))
                .child(pill(
                    "sources/add-archive",
                    Some(&icons::DOWNLOAD),
                    "Ajouter Internet Archive",
                    false,
                    p,
                    |s: &mut App| s.open_source_form_kind(SourceKind::InternetArchive),
                ))
                .child(pill(
                    "sources/add-youtube",
                    Some(&icons::DOWNLOAD),
                    "Ajouter YouTube Music",
                    false,
                    p,
                    |s: &mut App| s.open_source_form_kind(SourceKind::YouTubeMusic),
                )),
        ),
    };
    if !cfg!(any(target_os = "android", target_os = "ios")) {
        body = body.child(pill_open_folder(p));
    }
    col()
        .key("card-sources")
        .w_full()
        .max_w(640.0)
        .padding(18.0)
        .gap(14.0)
        .radius(18.0)
        .fill(p.surface)
        .child(text("Sources").font(font::H2).color(p.text))
        .child(body)
}

fn pill_open_folder(p: &Palette) -> El {
    super::widgets::pill_base(
        "settings/offline-folder",
        Some(&icons::FOLDER),
        "Ouvrir le dossier hors ligne",
        false,
        p,
    )
    .on_press(|s: &mut App, tx: &mut Tx| {
        let url = format!("file://{}", crate::platform::offline_root().display());
        if tx.open_url(&url).is_err() {
            s.toast("Impossible d'ouvrir le dossier hors ligne");
        }
    })
}

fn source_row(s: &App, src: &Source, p: &Palette) -> El {
    let id = src.id.clone();
    let (edit_id, browse_id, delete_id, refresh_id) =
        (id.clone(), id.clone(), id.clone(), id.clone());
    let streams = s.streams_from(&id);
    let mut detail = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(text(src.name.clone()).font(font::BODY).color(p.text))
        .child(text(row_detail(src)).font(font::SMALL).color(p.dim));
    if let Some(line) = streams.then(|| s.catalog_line(&id, unix_now())).flatten() {
        detail = detail.child(
            text(line)
                .key(format!("sources/{id}/catalog"))
                .font(font::SMALL)
                .color(p.dim),
        );
    }
    // The press areas are siblings: a pressable parent would swallow its buttons' taps.
    let info = row()
        .key(format!("sources/row/{id}"))
        .role("button")
        .label(src.name.clone())
        .grow(1.0)
        .min_w(0.0)
        .py(2.0)
        .on_press(move |s: &mut App| s.open_source_form(Some(&edit_id)))
        .child(detail);
    let refresh = streams.then(|| {
        let key = format!("sources/{id}/refresh");
        if s.syncing.contains(&id) {
            // Under way: shown, and silent.
            pill_base(&key, Some(&icons::REFRESH), "Actualisation…", false, p).opacity(0.6)
        } else {
            pill(
                &key,
                Some(&icons::REFRESH),
                "Actualiser",
                false,
                p,
                move |s: &mut App| s.refresh_catalog(&refresh_id),
            )
        }
    });
    row()
        .w_full()
        .px(14.0)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .radius(12.0)
        .fill(Color::WHITE.alpha(0.05))
        .child(info)
        .children(refresh)
        .child(icon_button(
            format!("sources/browse/{id}"),
            &icons::CHEVRON_RIGHT,
            18.0,
            p.dim,
            "Parcourir",
            move |s: &mut App| s.open_remote(browse_id.clone()),
        ))
        .child(icon_button(
            format!("sources/delete/{id}"),
            &icons::CLOSE,
            18.0,
            p.dim,
            "Supprimer",
            move |s: &mut App| s.ask_delete_source(&delete_id),
        ))
}

/// The second line of a source's row: its account, Bandcamp's format, or the
/// plain name of a Jamendo / Internet Archive source.
fn row_detail(src: &Source) -> String {
    match src.kind {
        SourceKind::Subsonic => format!("{} · {}", src.user, src.base_url),
        SourceKind::Jamendo => "Jamendo".to_string(),
        SourceKind::InternetArchive => "Internet Archive".to_string(),
        SourceKind::YouTubeMusic => "YouTube Music".to_string(),
        SourceKind::Bandcamp => format!(
            "Bandcamp · {}",
            bandcamp::format_label(src.format.as_deref().unwrap_or(bandcamp::FORMATS[0].0))
        ),
    }
}

type Lens = fn(&mut SourceForm) -> &mut TextEdit;

fn field(key: &str, label: &str, hint: &str, edit: &TextEdit, lens: Lens, p: &Palette) -> El {
    let input = text_input(edit, font::BODY)
        .key(format!("sources/form/{key}"))
        .label(label.to_string())
        .placeholder(hint.to_string(), p.faint)
        .color(p.text)
        .single_line()
        .grow(1.0)
        .on_edit_opt(move |s: &mut App| s.source_form.as_mut().map(lens));
    col()
        .w_full()
        .gap(4.0)
        .child(text(label.to_string()).font(font::TINY).color(p.dim))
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
}

/// The Bandcamp fields: the `identity` cookie and the download format.
fn bandcamp_fields(f: &SourceForm, p: &Palette) -> El {
    let mut formats = row().key("sources/form/formats").gap(8.0).flex_wrap();
    for (key, label, _) in bandcamp::FORMATS {
        formats = formats.child(pill(
            &format!("sources/form/format/{key}"),
            None,
            label,
            f.format == key,
            p,
            move |s: &mut App| s.set_form_format(key),
        ));
    }
    col()
        .w_full()
        .gap(10.0)
        .child(field(
            "password",
            "Cookie identity",
            if f.editing.is_some() {
                "Laisser vide pour le garder"
            } else {
                "identity"
            },
            &f.password,
            |f| &mut f.password,
            p,
        ))
        .children(cfg!(target_os = "android").then(|| {
            pill(
                "sources/form/login",
                None,
                "Se connecter à Bandcamp",
                false,
                p,
                |s: &mut App| {
                    if !crate::platform::bandcamp_login() {
                        s.toast("Connexion intégrée indisponible : colle le cookie");
                    }
                },
            )
        }))
        .child(
            text("Navigateur connecté à bandcamp.com › outils de développement › Stockage › Cookies › identity")
                .key("sources/form/cookie-help")
                .font(font::SMALL)
                .color(p.dim)
                .wrap(),
        )
        .child(text("Format").font(font::TINY).color(p.dim))
        .child(formats)
        .child(
            text("Streaming : MP3 128 (Bandcamp)")
                .key("sources/form/stream-quality")
                .font(font::SMALL)
                .color(p.dim),
        )
}

/// A discovery source's fields: the client id (Jamendo only) and the format.
fn discovery_fields(f: &SourceForm, p: &Palette) -> El {
    if f.kind == SourceKind::YouTubeMusic {
        return text(
            "Sans compte, en écoute seule (AAC 128 kbit/s). Accès non officiel : YouTube ne \
             l'autorise pas et peut le couper à tout moment.",
        )
        .key("sources/form/youtube-help")
        .font(font::SMALL)
        .color(p.dim)
        .wrap();
    }
    let mut formats = row().key("sources/form/formats").gap(8.0).flex_wrap();
    for (key, label) in crate::state::formats_of(&f.kind) {
        formats = formats.child(pill(
            &format!("sources/form/format/{key}"),
            None,
            label,
            f.format == key,
            p,
            move |s: &mut App| s.set_form_format(key),
        ));
    }
    let mut fields = col().w_full().gap(10.0);
    if f.kind == SourceKind::Jamendo {
        fields = fields
            .child(field(
                "password",
                "Identifiant client",
                if f.editing.is_some() {
                    "Laisser vide pour le garder"
                } else {
                    "Identifiant client"
                },
                &f.password,
                |f| &mut f.password,
                p,
            ))
            .child(
                text("Gratuit à créer sur devportal.jamendo.com")
                    .key("sources/form/client-id-help")
                    .font(font::SMALL)
                    .color(p.dim)
                    .wrap(),
            );
    }
    fields
        .child(text("Format").font(font::TINY).color(p.dim))
        .child(formats)
}

fn form_view(f: &SourceForm, p: &Palette) -> El {
    if crate::state::discovery(&f.kind) {
        let default = match f.kind {
            SourceKind::Jamendo => "Jamendo",
            SourceKind::YouTubeMusic => "YouTube Music",
            _ => "Internet Archive",
        };
        let form = col()
            .key("sources/form")
            .w_full()
            .gap(10.0)
            .child(field("name", "Nom", default, &f.name, |f| &mut f.name, p))
            .child(discovery_fields(f, p));
        return form_end(form, f, p);
    }
    if f.kind == SourceKind::Bandcamp {
        let form = col()
            .key("sources/form")
            .w_full()
            .gap(10.0)
            .child(field(
                "name",
                "Nom",
                "Bandcamp",
                &f.name,
                |f| &mut f.name,
                p,
            ))
            .child(bandcamp_fields(f, p));
        return form_end(form, f, p);
    }
    let mut form = col()
        .key("sources/form")
        .w_full()
        .gap(10.0)
        .child(field("name", "Nom", "Maison", &f.name, |f| &mut f.name, p))
        .child(field(
            "url",
            "Adresse",
            "https://musique.exemple.fr",
            &f.url,
            |f| &mut f.url,
            p,
        ));
    if f.is_cleartext() {
        form = form.child(
            text("Connexion non chiffrée : le mot de passe circule en clair sur le réseau.")
                .key("sources/form/cleartext")
                .font(font::SMALL)
                .color(rgb(0xff, 0xb8, 0x59))
                .wrap(),
        );
    }
    form = form
        .child(field(
            "user",
            "Utilisateur",
            "alice",
            &f.user,
            |f| &mut f.user,
            p,
        ))
        .child(field(
            "password",
            "Mot de passe",
            if f.editing.is_some() {
                "Laisser vide pour le garder"
            } else {
                "Mot de passe"
            },
            &f.password,
            |f| &mut f.password,
            p,
        ))
        .child(quality_selector(f, p));
    form_end(form, f, p)
}

/// « Qualité en streaming »: Origine, or an MP3 bit rate the server converts to.
fn quality_selector(f: &SourceForm, p: &Palette) -> El {
    let mut choices = row().key("source-form/quality").gap(8.0).flex_wrap();
    let all = std::iter::once((QUALITY_RAW, "Origine")).chain(STREAM_QUALITIES);
    for (key, label) in all {
        let on = match (&f.quality, key) {
            (None, QUALITY_RAW) => true,
            (Some(q), k) => q == k,
            _ => false,
        };
        choices = choices.child(pill(
            &format!("source-form/quality/{key}"),
            None,
            label,
            on,
            p,
            move |s: &mut App| s.set_form_quality(key),
        ));
    }
    col()
        .w_full()
        .gap(6.0)
        .child(text("Qualité en streaming").font(font::TINY).color(p.dim))
        .child(choices)
}

/// The form's buttons and the outcome of the last test or save.
fn form_end(mut form: El, f: &SourceForm, p: &Palette) -> El {
    let test_label = if f.testing { "Test…" } else { "Tester" };
    let mut actions = row().key("sources/form/actions").gap(10.0).flex_wrap();
    actions = actions
        .child(pill(
            "sources/form/test",
            Some(&icons::REFRESH),
            test_label,
            false,
            p,
            |s: &mut App| s.test_source(),
        ))
        .child(pill(
            "sources/form/save",
            Some(&icons::CHECK),
            "Enregistrer",
            true,
            p,
            |s: &mut App| s.save_source(),
        ))
        .child(pill(
            "sources/form/cancel",
            None,
            "Annuler",
            false,
            p,
            |s: &mut App| s.close_source_form(),
        ));
    form = form.child(actions);

    match &f.result {
        Some(Ok(())) => {
            form = form.child(
                text("Connexion réussie")
                    .key("sources/form/result")
                    .font(font::SMALL)
                    .color(p.accent),
            )
        }
        Some(Err(msg)) => {
            form = form.child(
                text(msg.clone())
                    .key("sources/form/result")
                    .font(font::SMALL)
                    .color(rgb(0xff, 0x80, 0x80))
                    .wrap(),
            )
        }
        None => {}
    }
    form
}

/// The question shown when a source with downloaded files is deleted.
pub fn delete_dialog(s: &App, p: &Palette, w: f32, h: f32) -> Option<El> {
    let (id, n) = s.pending_source_delete.as_ref()?;
    let name = s
        .sources
        .sources()
        .iter()
        .find(|src| &src.id == id)
        .map(|src| src.name.clone())
        .unwrap_or_default();
    let card_w = (w - 32.0).min(420.0);
    let card = col()
        .key("sources/delete-dialog")
        .role("dialog")
        .label("Supprimer le serveur")
        .w(card_w)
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
        .child(
            text(format!("Supprimer aussi les {n} fichiers téléchargés ?"))
                .font(font::H2)
                .color(p.text)
                .wrap(),
        )
        .child(
            text(format!("Serveur : {name}"))
                .font(font::SMALL)
                .color(p.dim)
                .wrap(),
        )
        .child(
            row()
                .gap(10.0)
                .flex_wrap()
                .child(pill(
                    "sources/delete/files",
                    None,
                    "Supprimer les fichiers",
                    true,
                    p,
                    |s: &mut App| s.confirm_delete_source(true),
                ))
                .child(pill(
                    "sources/delete/keep",
                    None,
                    "Garder les fichiers",
                    false,
                    p,
                    |s: &mut App| s.confirm_delete_source(false),
                ))
                .child(pill(
                    "sources/delete/cancel",
                    None,
                    "Annuler",
                    false,
                    p,
                    |s: &mut App| s.cancel_delete_source(),
                )),
        );
    Some(
        el().key("sources/delete-scrim")
            .absolute(0.0, 0.0)
            .size(w, h)
            .center()
            .fill(Color::BLACK.alpha(0.55))
            .transition(Transition::opacity())
            .on_press(|s: &mut App| s.cancel_delete_source())
            .child(card),
    )
}
