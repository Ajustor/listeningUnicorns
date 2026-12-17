//! The interface, built with Rune. One `view` function lays out the whole
//! window: desktop (sidebar + bottom bar) or phone (tabs + mini player)
//! depending on the window width.

pub mod album_artist;
pub mod cast;
pub mod downloads;
pub mod folders;
pub mod library;
pub mod nav;
pub mod player;
pub mod playlists;
pub mod remote;
pub mod settings;
pub mod sources;
pub mod theme;
pub mod update;
pub mod widgets;

use rune::{Color, Cx, El, Key, KeyEvent, Transition, Tx, col, el, row, text};

use crate::state::App;
use theme::{Palette, SNAPPY, WIDE, font};

pub fn view(s: &App, cx: &mut Cx<App>) -> El {
    let (w, h) = cx.window_size();
    let safe = cx.safe_area();
    let [top, right, bottom, left] = safe;
    let p = Palette::unicorn();
    let wide = w >= WIDE;

    let content = library::content(s, cx, &p, wide);
    let body = if wide {
        col()
            .key("shell")
            .w_full()
            .h_full()
            .child(
                row()
                    .key("shell/main")
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .child(nav::sidebar(s, &p))
                    .child(content),
            )
            .child(cast::banner(s, &p).unwrap_or_else(el))
            .child(player::bar(s, cx, &p))
    } else {
        col()
            .key("shell")
            .w_full()
            .h_full()
            .pt(top)
            .pl(left)
            .pr(right)
            .child(content)
            .child(cast::banner(s, &p).unwrap_or_else(el))
            .child(
                row()
                    .key("shell/dock")
                    .w_full()
                    .items_center()
                    .child(player::mini(s, cx, &p).grow(1.0).min_w(0.0))
                    .child(downloads::badge(s, &p, true)),
            )
            .child(nav::tabs(s, &p, bottom))
    };

    let mut root = el().key("root").w_full().h_full().fill(p.bg).child(body);
    if s.now_playing {
        root = root.child(player::now_playing(s, cx, &p, w, h, safe));
    }
    if let Some(sheet) = cast::sheet(s, &p, w, h, safe) {
        root = root.child(sheet);
    }
    if s.show_downloads {
        root = root.child(downloads::panel(s, &p, w, h, safe));
    }
    if let Some(d) = sources::delete_dialog(s, &p, w, h) {
        root = root.child(d);
    }
    if let Some(d) = remote::delete_dialog(s, &p, w, h) {
        root = root.child(d);
    }
    if let Some(b) = &s.browser {
        root = root.child(folders::sheet(s, b, &p, w, h, safe));
    }
    if let Some(sheet) = &s.album_artist_sheet
        && let Some(sheet) = album_artist::sheet(s, sheet, &p, w, h, safe)
    {
        root = root.child(sheet);
    }
    if let Some(m) = playlists::track_menu(s, &p, w, h, safe) {
        root = root.child(m);
    }
    if let Some(n) = playlists::name_sheet(s, &p, w, h, safe) {
        root = root.child(n);
    }
    if let Some(d) = playlists::delete_dialog(s, &p, w, h) {
        root = root.child(d);
    }
    if let Some(d) = cast::pair_dialog(s, &p, w, h) {
        root = root.child(d);
    }
    if let Some(banner) = update::banner(s, &p, w, top, wide) {
        root = root.child(banner);
    }
    if !s.toasts.is_empty() {
        let mut stack = col()
            .key("toasts")
            .absolute(0.0, 0.0)
            .w(w)
            .pt(top + 16.0)
            .gap(8.0)
            .items_center();
        for t in &s.toasts {
            stack = stack.child(
                row()
                    .key(format!("toast-{}", t.id))
                    .px(16.0)
                    .py(10.0)
                    .radius(20.0)
                    .fill(p.surface_hi)
                    .border(1.0, p.line)
                    .shadow(6.0, 20.0, Color::BLACK.alpha(0.4))
                    .transition(Transition::offset(0.0, -24.0).combined(Transition::opacity()))
                    .transition_motion(theme::BOUNCY, SNAPPY)
                    .child(text(t.text.clone()).font(font::SMALL).color(p.text)),
            );
        }
        root = root.child(stack);
    }
    root
}

/// Window-wide keyboard shortcuts (ignored while typing in a field).
pub fn on_key(s: &mut App, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if s.pair_ask.is_some() && ev.key == Key::Escape {
        s.answer_pair(false);
        return true;
    }
    if s.cast_sheet && ev.key == Key::Escape {
        s.close_cast_sheet();
        return true;
    }
    if s.show_downloads && ev.key == Key::Escape {
        s.show_downloads = false;
        return true;
    }
    if s.pending_delete_count().is_some() && ev.key == Key::Escape {
        s.cancel_delete_remote();
        return true;
    }
    if ev.key == Key::Escape {
        if s.playlist_delete_ask.is_some() {
            s.confirm_delete_playlist(false);
            return true;
        }
        if s.name_sheet.is_some() {
            s.close_name_sheet();
            return true;
        }
        if s.track_menu.is_some() {
            s.close_track_menu();
            return true;
        }
    }
    if s.album_artist_sheet.is_some() && ev.key == Key::Escape {
        s.close_album_artist_sheet();
        return true;
    }
    if s.browser.is_some() {
        if ev.key == Key::Escape {
            folders::close_or_up(s);
            return true;
        }
        return false;
    }
    if tx.text_focused() {
        return false;
    }
    match &ev.key {
        Key::Text(t) if t == " " => s.toggle(),
        Key::Text(t) if t.eq_ignore_ascii_case("n") => s.next(),
        Key::Text(t) if t.eq_ignore_ascii_case("p") => s.previous(),
        Key::Text(t) if t.eq_ignore_ascii_case("s") => s.toggle_shuffle(),
        Key::Text(t) if t.eq_ignore_ascii_case("r") => s.cycle_repeat(),
        Key::Right => {
            let p = s.player.position + 10.0;
            s.seek(p)
        }
        Key::Left => {
            let p = s.player.position - 10.0;
            s.seek(p)
        }
        Key::Media(rune::MediaKey::PlayPause) => s.toggle(),
        Key::Media(rune::MediaKey::Next) => s.next(),
        Key::Media(rune::MediaKey::Previous) => s.previous(),
        Key::Escape if s.now_playing => s.now_playing = false,
        Key::Escape if !s.view.is_root() => s.back(),
        _ => return false,
    }
    true
}
