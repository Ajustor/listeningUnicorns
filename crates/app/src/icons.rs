//! Icon set (24×24 view box, drawn in the element's colour).

use rune::Icon;

macro_rules! icon {
    ($id:ident, $name:literal, $body:literal) => {
        pub static $id: Icon = Icon {
            name: $name,
            view: 24.0,
            body: $body,
        };
    };
}

icon!(
    PLAY,
    "play",
    r#"<path d="M7 4.8v14.4a1 1 0 0 0 1.52.85l11.7-7.2a1 1 0 0 0 0-1.7L8.52 3.95A1 1 0 0 0 7 4.8z" fill="currentColor"/>"#
);
icon!(
    PAUSE,
    "pause",
    r#"<rect x="6" y="4.5" width="4.2" height="15" rx="1.2" fill="currentColor"/><rect x="13.8" y="4.5" width="4.2" height="15" rx="1.2" fill="currentColor"/>"#
);
icon!(
    NEXT,
    "next",
    r#"<path d="M4.5 5.6v12.8a.9.9 0 0 0 1.38.76l9.9-6.4a.9.9 0 0 0 0-1.52l-9.9-6.4A.9.9 0 0 0 4.5 5.6z" fill="currentColor"/><rect x="17.2" y="4.8" width="2.6" height="14.4" rx="1.1" fill="currentColor"/>"#
);
icon!(
    PREV,
    "prev",
    r#"<path d="M19.5 5.6v12.8a.9.9 0 0 1-1.38.76l-9.9-6.4a.9.9 0 0 1 0-1.52l9.9-6.4a.9.9 0 0 1 1.38.76z" fill="currentColor"/><rect x="4.2" y="4.8" width="2.6" height="14.4" rx="1.1" fill="currentColor"/>"#
);
icon!(
    SHUFFLE,
    "shuffle",
    r#"<path d="M16 3.5h4.5V8M3.5 19.5l17-16M20.5 16v4.5H16M14.5 14.5l6 6M3.5 4.5l5 5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    REPEAT,
    "repeat",
    r#"<path d="M17 2.5l3.5 3.5L17 9.5M3.5 11V9.5A3.5 3.5 0 0 1 7 6h13.5M7 21.5L3.5 18 7 14.5M20.5 13v1.5A3.5 3.5 0 0 1 17 18H3.5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    REPEAT_ONE,
    "repeat-one",
    r#"<path d="M17 2.5l3.5 3.5L17 9.5M3.5 11V9.5A3.5 3.5 0 0 1 7 6h13.5M7 21.5L3.5 18 7 14.5M20.5 13v1.5A3.5 3.5 0 0 1 17 18H3.5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/><path d="M11 10.5l1.5-1v5" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    VOLUME,
    "volume",
    r#"<path d="M11 5L6 9H3v6h3l5 4V5z" fill="currentColor"/><path d="M15.5 8.5a5 5 0 0 1 0 7M18.5 5.5a9 9 0 0 1 0 13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#
);
icon!(
    VOLUME_MUTE,
    "volume-mute",
    r#"<path d="M11 5L6 9H3v6h3l5 4V5z" fill="currentColor"/><path d="M16 9.5l5 5M21 9.5l-5 5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#
);
icon!(
    SEARCH,
    "search",
    r#"<circle cx="11" cy="11" r="6.5" fill="none" stroke="currentColor" stroke-width="2"/><path d="M16 16l4.5 4.5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#
);
icon!(
    MUSIC,
    "music",
    r#"<path d="M9 18V5.5l11-2V16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/><circle cx="6" cy="18" r="3" fill="none" stroke="currentColor" stroke-width="2"/><circle cx="17" cy="16" r="3" fill="none" stroke="currentColor" stroke-width="2"/>"#
);
icon!(
    DISC,
    "disc",
    r#"<circle cx="12" cy="12" r="9" fill="none" stroke="currentColor" stroke-width="2"/><circle cx="12" cy="12" r="2.5" fill="none" stroke="currentColor" stroke-width="2"/>"#
);
icon!(
    ARTIST,
    "artist",
    r#"<circle cx="12" cy="8" r="4" fill="none" stroke="currentColor" stroke-width="2"/><path d="M4.5 20.5a7.5 7.5 0 0 1 15 0" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#
);
icon!(
    SETTINGS,
    "settings",
    r#"<path d="M4 7h10M18 7h2M4 17h2M10 17h10" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/><circle cx="16" cy="7" r="2.2" fill="none" stroke="currentColor" stroke-width="2"/><circle cx="8" cy="17" r="2.2" fill="none" stroke="currentColor" stroke-width="2"/>"#
);
icon!(
    FOLDER,
    "folder",
    r#"<path d="M3 7.5A2.5 2.5 0 0 1 5.5 5H9l2 2.5h7.5A2.5 2.5 0 0 1 21 10v7.5a2.5 2.5 0 0 1-2.5 2.5h-13A2.5 2.5 0 0 1 3 17.5z" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round"/>"#
);
icon!(
    REFRESH,
    "refresh",
    r#"<path d="M20 11a8 8 0 0 0-14.3-4.5L4 8.5M4 4v4.5h4.5M4 13a8 8 0 0 0 14.3 4.5L20 15.5M20 20v-4.5h-4.5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    CHEVRON_DOWN,
    "chevron-down",
    r#"<path d="M6 9l6 6 6-6" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    CHEVRON_LEFT,
    "chevron-left",
    r#"<path d="M15 5l-7 7 7 7" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    QUEUE,
    "queue",
    r#"<path d="M4 6h16M4 12h10M4 18h7" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/><path d="M16 15.5v5l4-2.5z" fill="currentColor"/>"#
);
icon!(
    CLOSE,
    "close",
    r#"<path d="M6 6l12 12M18 6L6 18" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"/>"#
);
icon!(
    CHEVRON_RIGHT,
    "chevron-right",
    r#"<path d="M9 5l7 7-7 7" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    CHECK,
    "check",
    r#"<path d="M5 12.5l4.5 4.5L19 7.5" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    LOCK,
    "lock",
    r#"<rect x="5" y="10.5" width="14" height="10" rx="2.5" fill="none" stroke="currentColor" stroke-width="2"/><path d="M8.5 10.5V8a3.5 3.5 0 0 1 7 0v2.5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>"#
);

icon!(
    DOWNLOAD,
    "download",
    r#"<path d="M12 4v10m0 0l-4-4m4 4l4-4M5 19h14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#
);
icon!(
    CAST,
    "cast",
    r#"<path d="M3.5 8.5V6.5a2 2 0 0 1 2-2h13a2 2 0 0 1 2 2v11a2 2 0 0 1-2 2h-5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/><path d="M3.5 12.5a7 7 0 0 1 7 7M3.5 16a3.5 3.5 0 0 1 3.5 3.5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/><circle cx="3.9" cy="19.1" r="1.2" fill="currentColor"/>"#
);
icon!(
    SPEAKER,
    "speaker",
    r#"<rect x="6" y="3" width="12" height="18" rx="2.5" fill="none" stroke="currentColor" stroke-width="2"/><circle cx="12" cy="14.5" r="3" fill="none" stroke="currentColor" stroke-width="2"/><circle cx="12" cy="7.5" r="1.1" fill="currentColor"/>"#
);
icon!(
    CLOUD,
    "cloud",
    r#"<path d="M18 10h-1.26A8 8 0 1 0 9 20h9a5 5 0 0 0 0-10z" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#
);
