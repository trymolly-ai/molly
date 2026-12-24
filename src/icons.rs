//! Molly symbols share a 16-point grid. The visible bounds vary to balance round and square shapes.

use rune::Icon;

macro_rules! outline {
    ($body:literal) => {
        concat!(
            r#"<g fill="none" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round" stroke-linecap="round">"#,
            $body,
            "</g>"
        )
    };
}

pub static NEW_CHAT: Icon = Icon {
    name: "molly-new-chat",
    view: 16.0,
    body: outline!(
        r#"<path d="M2 13.9l.8-3.35 8.42-8.42a1.52 1.52 0 0 1 2.16 0l.49.49a1.52 1.52 0 0 1 0 2.16L5.45 13.2 2 13.9Zm7.8-10.35 2.65 2.65"/>"#
    ),
};

pub static SEARCH: Icon = Icon {
    name: "molly-search",
    view: 16.0,
    body: outline!(r#"<circle cx="6.95" cy="6.95" r="5.15"/><path d="m10.7 10.7 3.55 3.55"/>"#),
};

pub static PULL_REQUEST: Icon = Icon {
    name: "molly-pr",
    view: 16.0,
    body: outline!(
        r#"<circle cx="3.6" cy="3.45" r="1.65"/><circle cx="3.6" cy="12.55" r="1.65"/><circle cx="12.4" cy="12.55" r="1.65"/><path d="M3.6 5.1v5.8m8.8 0V6.5a3 3 0 0 0-3-3H7.8m1.9-2-2 2 2 2"/>"#
    ),
};

pub static CLOCK: Icon = Icon {
    name: "molly-clock",
    view: 16.0,
    body: outline!(r#"<circle cx="8" cy="8" r="6.25"/><path d="M8 4.25v4l2.8 1.6"/>"#),
};

pub static FOLDER: Icon = Icon {
    name: "molly-folder",
    view: 16.0,
    body: outline!(
        r#"<path d="M1.35 4.4a1.65 1.65 0 0 1 1.65-1.65h2.6c1.3 0 1.35 1.8 2.9 1.8H13A1.65 1.65 0 0 1 14.65 6.2v5.4A1.65 1.65 0 0 1 13 13.25H3a1.65 1.65 0 0 1-1.65-1.65Z"/>"#
    ),
};

pub static FOLDER_OPEN: Icon = Icon {
    name: "molly-folder-open",
    view: 16.0,
    body: outline!(
        r#"<path d="M1.4 12V4.4c0-.9.7-1.65 1.65-1.65h2.6c1.3 0 1.35 1.8 2.9 1.8h3.6c.95 0 1.65.7 1.65 1.65v1.1M1.4 12l1.3-3.7c.2-.6.65-1 1.35-1h9.6q1.45 0 1 1.4l-1.15 3.55q-.3 1-1.45 1H2.6q-1.2 0-1.2-1.25Z"/>"#
    ),
};

pub static VIDEO: Icon = Icon {
    name: "molly-video",
    view: 16.0,
    body: outline!(r#"<rect x="1.5" y="2.5" width="13" height="11" rx="2"/><path d="M6.45 5.6v4.8L10.3 8Z"/>"#),
};

pub static UPDATE: Icon = Icon {
    name: "molly-update",
    view: 16.0,
    body: outline!(r#"<circle cx="8" cy="8" r="6.25"/><path d="M8 4.6v6.6m-2.65-2.65L8 11.2l2.65-2.65"/>"#),
};

pub static PLUS: Icon = Icon { name: "molly-plus", view: 16.0, body: outline!(r#"<path d="M8 2v12M2 8h12"/>"#) };

pub static SEND_ARROW: Icon =
    Icon { name: "molly-send", view: 16.0, body: outline!(r#"<path d="M8 13.5v-11m-4.7 4.7L8 2.5l4.7 4.7"/>"#) };

/// A turn to the right: the message changes the run under way.
pub static STEER: Icon = Icon {
    name: "molly-steer",
    view: 16.0,
    body: outline!(r#"<path d="M3 13.5V9.25A3.75 3.75 0 0 1 6.75 5.5h6.75m-3.4-3.4 3.4 3.4-3.4 3.4"/>"#),
};

pub static MINUS: Icon = Icon { name: "molly-minus", view: 16.0, body: outline!(r#"<path d="M2 8h12"/>"#) };

pub static ALIGN_LEFT: Icon =
    Icon { name: "molly-align-left", view: 16.0, body: outline!(r#"<path d="M2.25 4h11.5M2.25 8h6.5M2.25 12h9"/>"#) };

pub static ALIGN_CENTER: Icon =
    Icon { name: "molly-align-center", view: 16.0, body: outline!(r#"<path d="M2.25 4h11.5M4.75 8h6.5M3.5 12h9"/>"#) };

pub static ALIGN_RIGHT: Icon =
    Icon { name: "molly-align-right", view: 16.0, body: outline!(r#"<path d="M2.25 4h11.5M7.25 8h6.5M4.75 12h9"/>"#) };

pub static ARROW_UP: Icon =
    Icon { name: "molly-arrow-up", view: 16.0, body: outline!(r#"<path d="M8 13.5v-11M3.3 7.2 8 2.5l4.7 4.7"/>"#) };

pub static ARROW_LEFT: Icon =
    Icon { name: "molly-arrow-left", view: 16.0, body: outline!(r#"<path d="M13.5 8h-11m4.7-4.7L2.5 8l4.7 4.7"/>"#) };

pub static CHEVRON_DOWN: Icon =
    Icon { name: "molly-chevron-down", view: 16.0, body: outline!(r#"<path d="M3.5 5.75 8 10.25l4.5-4.5"/>"#) };

pub static SIDEBAR: Icon = Icon {
    name: "molly-sidebar",
    view: 16.0,
    body: outline!(r#"<rect x="1.5" y="2.25" width="13" height="11.5" rx="3.75"/><path d="M6 5.25v5.5"/>"#),
};

pub static WORKSPACE_RIGHT: Icon = Icon {
    name: "molly-workspace-right",
    view: 16.0,
    body: outline!(r#"<rect x="1.5" y="2.25" width="13" height="11.5" rx="3.75"/><path d="M10 5.25v5.5"/>"#),
};

pub static WRAP_TEXT: Icon = Icon {
    name: "molly-wrap-text",
    view: 16.0,
    body: outline!(
        r#"<path d="M1.75 3.5h12.5M1.75 8h9.75a2.35 2.35 0 1 1 0 4.7H8m1.9-1.95L8 12.7l1.9 1.9m-8.15-1.9H5"/>"#
    ),
};

pub static HELP_CIRCLE: Icon = Icon {
    name: "molly-help",
    view: 16.0,
    body: outline!(
        r#"<circle cx="8" cy="8" r="6.25"/><path d="M5.95 6a2.1 1.9 0 1 1 3.25 1.6Q8 8.35 8 9.1"/><circle cx="8" cy="11.55" r="0.85" fill="currentColor" stroke="none"/>"#
    ),
};

pub static SETTINGS: Icon = Icon {
    name: "molly-settings",
    view: 16.0,
    body: outline!(
        r#"<path d="M6.45 2.75 7 1.5h2l.55 1.25 1.35.55 1.3-.45 1.45 1.45-.45 1.3.55 1.3L15 7.45v1.1l-1.25.55-.55 1.3.45 1.3-1.45 1.45-1.3-.45-1.35.55L9 14.5H7l-.55-1.25-1.35-.55-1.3.45-1.45-1.45.45-1.3-.55-1.3L1 8.55v-1.1l1.25-.55.55-1.3-.45-1.3L3.8 2.85l1.3.45Z"/><circle cx="8" cy="8" r="2.35"/>"#
    ),
};

pub static PALETTE: Icon = Icon {
    name: "molly-palette",
    view: 16.0,
    body: outline!(
        r#"<path d="M8 1.65a6.35 6.35 0 0 0 0 12.7c1.55 0 2.1-1.05 1.35-2.2-.95-1.5.05-2.45 1.45-2.45h.95c1.85 0 2.75-1.1 2.55-2.85C13.95 3.95 11.35 1.65 8 1.65Z"/><circle cx="4.65" cy="8.7" r="0.85" fill="currentColor" stroke="none"/><circle cx="5.55" cy="5.5" r="0.85" fill="currentColor" stroke="none"/><circle cx="8.45" cy="4.55" r="0.85" fill="currentColor" stroke="none"/><circle cx="11.3" cy="6.15" r="0.85" fill="currentColor" stroke="none"/>"#
    ),
};

/// The sizes a design is made for.
pub static PHONE: Icon = Icon {
    name: "molly-phone",
    view: 16.0,
    body: outline!(r#"<rect x="4.25" y="1.5" width="7.5" height="13" rx="2"/><path d="M7.15 12.15h1.7"/>"#),
};

pub static TABLET: Icon = Icon {
    name: "molly-tablet",
    view: 16.0,
    body: outline!(r#"<rect x="2.5" y="1.75" width="11" height="12.5" rx="2"/><path d="M7.15 11.9h1.7"/>"#),
};

pub static DESKTOP: Icon = Icon {
    name: "molly-desktop",
    view: 16.0,
    body: outline!(r#"<rect x="1.5" y="2.25" width="13" height="8.75" rx="2"/><path d="M5.5 13.75h5M8 11v2.75"/>"#),
};

pub static BELL: Icon = Icon {
    name: "molly-bell",
    view: 16.0,
    body: outline!(
        r#"<path d="M2.15 11.75c1.35-1.65 1.5-2.65 1.5-5.15a4.35 4.35 0 0 1 8.7 0c0 2.5.15 3.5 1.5 5.15Zm4.4 1.9q1.45 1.7 2.9 0M8 1.25v1"/>"#
    ),
};

pub static SLIDERS: Icon = Icon {
    name: "molly-sliders",
    view: 16.0,
    body: outline!(
        r#"<path d="M1.6 5h2.6m3.6 0h6.6M1.6 11h6.6m3.6 0h2.6"/><circle cx="6" cy="5" r="1.8"/><circle cx="10" cy="11" r="1.8"/>"#
    ),
};

pub static KEYBOARD: Icon = Icon {
    name: "molly-keyboard",
    view: 16.0,
    body: outline!(
        r#"<rect x="1.25" y="3" width="13.5" height="10" rx="2"/><path d="M4.1 10.2h7.8"/><circle cx="4.1" cy="6.2" r="0.75" fill="currentColor" stroke="none"/><circle cx="6.7" cy="6.2" r="0.75" fill="currentColor" stroke="none"/><circle cx="9.3" cy="6.2" r="0.75" fill="currentColor" stroke="none"/><circle cx="11.9" cy="6.2" r="0.75" fill="currentColor" stroke="none"/>"#
    ),
};

pub static PLUG: Icon = Icon {
    name: "molly-plug",
    view: 16.0,
    body: outline!(r#"<path d="M5.5 1.6V5m5-3.4V5M3.45 5h9.1v2.2a4.55 4.55 0 1 1-9.1 0ZM8 11.75v2.65"/>"#),
};

pub static LAYERS: Icon = Icon {
    name: "molly-layers",
    view: 16.0,
    body: outline!(
        r#"<path d="M8 1.9 14.5 5.5 8 9.1 1.5 5.5ZM1.55 8.2 8 11.75l6.45-3.55M1.55 10.85 8 14.4l6.45-3.55"/>"#
    ),
};

pub static SPARKLE: Icon = Icon {
    name: "molly-sparkle",
    view: 16.0,
    body: outline!(
        r#"<path d="M8 1.4C9.1 6.25 9.75 6.9 14.6 8 9.75 9.1 9.1 9.75 8 14.6 6.9 9.75 6.25 9.1 1.4 8 6.25 6.9 6.9 6.25 8 1.4Z"/>"#
    ),
};

pub static WORKTREE: Icon = Icon {
    name: "molly-worktree",
    view: 16.0,
    body: outline!(
        r#"<circle cx="4" cy="3.5" r="1.65"/><circle cx="4" cy="12.5" r="1.65"/><path d="M4 5.15v5.7"/><circle cx="12" cy="8" r="1.65"/><path d="M4 8h6.35"/>"#
    ),
};

/// Fork a chat from a message: its history branches into a new chat.
pub static FORK: Icon = Icon {
    name: "molly-fork",
    view: 16.0,
    body: outline!(
        r#"<circle cx="4" cy="3.5" r="1.65"/><circle cx="4" cy="12.5" r="1.65"/><path d="M4 5.15v5.7"/><path d="M4 10.5c0-5.3 6.25-.7 8-7.5M8.7 4.45 12 3l1.55 3.2"/>"#
    ),
};

/// Play a video or sound.
pub static PLAY: Icon = Icon {
    name: "molly-play",
    view: 16.0,
    body: outline!(r#"<path d="M4.25 2.9a.6.6 0 0 1 .9-.5l8.05 5.1a.6.6 0 0 1 0 1l-8.05 5.1a.6.6 0 0 1-.9-.5Z"/>"#),
};

/// A sound file.
pub static SOUND: Icon = Icon {
    name: "molly-sound",
    view: 16.0,
    body: outline!(
        r#"<path d="M1.55 5.9h2.9l3.8-3.2v10.6l-3.8-3.2h-2.9ZM10.8 5.85a3.15 3.15 0 0 1 0 4.3m1.95-6.25a5.95 5.95 0 0 1 0 8.2"/>"#
    ),
};

pub static ARCHIVE: Icon = Icon {
    name: "molly-archive",
    view: 16.0,
    body: outline!(
        r#"<rect x="1.5" y="2.25" width="13" height="3.5" rx="1"/><path d="M2.65 5.75v6.35c0 .9.7 1.65 1.65 1.65h7.4c.95 0 1.65-.75 1.65-1.65V5.75M6.4 8.7h3.2"/>"#
    ),
};

pub static USER: Icon = Icon {
    name: "molly-user",
    view: 16.0,
    body: outline!(r#"<circle cx="8" cy="5" r="3"/><path d="M2.5 13.85c0-2.4 2.5-3.95 5.5-3.95s5.5 1.55 5.5 3.95"/>"#),
};

pub static TERMINAL: Icon = Icon {
    name: "molly-terminal",
    view: 16.0,
    body: outline!(
        r#"<rect x="1.5" y="2.5" width="13" height="11" rx="2"/><path d="M4.25 5.95 6.55 8l-2.3 2.05m4.3.1h3"/>"#
    ),
};

pub static DIFF: Icon = Icon {
    name: "molly-diff",
    view: 16.0,
    body: outline!(
        r#"<rect x="1.5" y="2.5" width="13" height="11" rx="2"/><path d="M8 2.75v10.5M3.3 8h2.9M4.75 6.55v2.9M9.8 8h2.9"/>"#
    ),
};

pub static FILES: Icon = Icon {
    name: "molly-files",
    view: 16.0,
    body: outline!(
        r#"<path d="M3 3.1c0-.85.65-1.5 1.5-1.5h4.25L13 5.85v7.05c0 .85-.65 1.5-1.5 1.5h-7c-.85 0-1.5-.65-1.5-1.5ZM8.5 1.85v3.2c0 .6.4 1 1 1h3.25"/>"#
    ),
};

/// Lines of words, on a document's mark.
pub static LINES: Icon =
    Icon { name: "molly-lines", view: 16.0, body: outline!(r#"<path d="M3.25 5h9.5M3.25 8h9.5M3.25 11h5.5"/>"#) };

/// The page an attachment's mark is drawn on, solid, its folded corner a lighter shade.
pub static DOC_MARK: Icon = Icon {
    name: "molly-doc-mark",
    view: 26.0,
    body: r#"<path fill="currentColor" d="M6.5 0H14V5A2.75 2.75 0 0 0 16.75 7.75H22V21.5A4.5 4.5 0 0 1 17.5 26H6.5A4.5 4.5 0 0 1 2 21.5V4.5A4.5 4.5 0 0 1 6.5 0Z"/><path fill="currentColor" fill-opacity="0.45" d="M14 0 22 7.75H16.75A2.75 2.75 0 0 1 14 5Z"/>"#,
};

pub static CHECKLIST: Icon = Icon {
    name: "molly-checklist",
    view: 16.0,
    body: outline!(r#"<path d="M1.65 4.6l1.6 1.6 3-3.25M8.6 4.7h5.7M1.65 11.2l1.6 1.6 3-3.25M8.6 11.3h5.7"/>"#),
};

pub static MORE_HORIZONTAL: Icon = Icon {
    name: "molly-more",
    view: 16.0,
    body: outline!(
        r#"<circle cx="3" cy="8" r="1.12" fill="currentColor" stroke="none"/><circle cx="8" cy="8" r="1.12" fill="currentColor" stroke="none"/><circle cx="13" cy="8" r="1.12" fill="currentColor" stroke="none"/>"#
    ),
};

pub static CHECK: Icon =
    Icon { name: "molly-check", view: 16.0, body: outline!(r#"<path d="M2.4 8.2 6.2 12l7.4-8"/>"#) };

pub static PIN: Icon = Icon {
    name: "molly-pin",
    view: 16.0,
    body: outline!(
        r#"<path d="M10.1 1.7l4.2 4.2-1.8 1.8-1.45-.25-2.85 2.85.15 1.85-1.1 1.1-4.5-4.5 1.1-1.1 1.85.15 2.85-2.85L8.3 3.5ZM5 11l-3.25 3.25"/>"#
    ),
};

pub static TRASH: Icon = Icon {
    name: "molly-trash",
    view: 16.0,
    body: outline!(
        r#"<path d="M1.85 4h12.3M5.65 4V2.8q0-1.15 1.15-1.15h2.4q1.15 0 1.15 1.15V4M3.2 4.15l.55 8.55q.1 1.6 1.7 1.6h5.1q1.6 0 1.7-1.6l.55-8.55M6.55 6.8v4.7m2.9-4.7v4.7"/>"#
    ),
};

pub static SORT_FILTER: Icon = Icon {
    name: "molly-sort-filter",
    view: 16.0,
    body: outline!(r#"<path d="M1.6 3.85h12.8M4 8h8m-5.75 4.15h3.5"/>"#),
};

pub static FOLDER_PLUS: Icon = Icon {
    name: "molly-folder-plus",
    view: 16.0,
    body: outline!(
        r#"<path d="M1.35 4.4a1.65 1.65 0 0 1 1.65-1.65h2.6c1.3 0 1.35 1.8 2.9 1.8H13A1.65 1.65 0 0 1 14.65 6.2v5.4A1.65 1.65 0 0 1 13 13.25H3a1.65 1.65 0 0 1-1.65-1.65Z"/><path d="M8 6.95v4M6 8.95h4"/>"#
    ),
};

pub static REFRESH: Icon = Icon {
    name: "molly-refresh",
    view: 16.0,
    body: outline!(r#"<path d="M13.7 8.9a5.75 5.75 0 1 1-1.55-4.85l1.6 1.65m0-3.85V5.7H9.9"/>"#),
};

/// A clock turning back: put files back as they were (a message's checkpoint).
pub static RESTORE: Icon = Icon {
    name: "molly-restore",
    view: 16.0,
    body: outline!(r#"<path d="M2.3 8.9a5.75 5.75 0 1 0 1.55-4.85l-1.6 1.65m0-3.85V5.7H6.1M8 5.25v3l2.1 1.2"/>"#),
};

pub static CLOSE: Icon =
    Icon { name: "molly-close", view: 16.0, body: outline!(r#"<path d="M3.5 3.5l9 9m0-9-9 9"/>"#) };

pub static GLOBE: Icon = Icon {
    name: "molly-globe",
    view: 16.0,
    body: outline!(
        r#"<circle cx="8" cy="8" r="6.25"/><ellipse cx="8" cy="8" rx="2.7" ry="6.25"/><path d="M1.75 8h12.5"/>"#
    ),
};

pub static CHEVRON_RIGHT: Icon =
    Icon { name: "molly-chevron-right", view: 16.0, body: outline!(r#"<path d="M5.75 3.5 10.25 8l-4.5 4.5"/>"#) };

pub static CHEVRON_LEFT: Icon =
    Icon { name: "molly-chevron-left", view: 16.0, body: outline!(r#"<path d="M10.25 3.5 5.75 8l4.5 4.5"/>"#) };

/// A chat's board: a page with things put on it.
pub static NOTE: Icon = Icon {
    name: "molly-note",
    view: 16.0,
    body: outline!(
        r#"<path d="M9.3 13.9H3.8a1.7 1.7 0 0 1-1.7-1.7V3.8a1.7 1.7 0 0 1 1.7-1.7h8.4a1.7 1.7 0 0 1 1.7 1.7v5.5Zm0 0v-2.9a1.7 1.7 0 0 1 1.7-1.7h2.9"/>"#
    ),
};

pub static GROUP: Icon = Icon {
    name: "molly-group",
    view: 16.0,
    body: outline!(
        r#"<path d="M1.9 4.9V3.5a1.6 1.6 0 0 1 1.6-1.6h1.4m6.2 0h1.4a1.6 1.6 0 0 1 1.6 1.6v1.4m0 6.2v1.4a1.6 1.6 0 0 1-1.6 1.6h-1.4m-6.2 0H3.5a1.6 1.6 0 0 1-1.6-1.6v-1.4"/><path d="M5.4 5.4h5.2v5.2H5.4Z"/>"#
    ),
};

pub static EXPAND: Icon = Icon {
    name: "molly-expand",
    view: 16.0,
    body: outline!(r#"<path d="M9.8 2.3h3.9v3.9M6.2 13.7H2.3V9.8M13.4 2.6 9.5 6.5M2.6 13.4l3.9-3.9"/>"#),
};

pub static UNDO: Icon = Icon {
    name: "molly-undo",
    view: 16.0,
    body: outline!(r#"<path d="M5.4 2.5 2.1 5.8l3.3 3.3M2.4 5.8h7.4a3.85 3.85 0 0 1 0 7.7H6.3"/>"#),
};

pub static REDO: Icon = Icon {
    name: "molly-redo",
    view: 16.0,
    body: outline!(r#"<path d="m10.6 2.5 3.3 3.3-3.3 3.3m3-3.3H6.2a3.85 3.85 0 0 0 0 7.7h3.5"/>"#),
};

pub static BOARD: Icon = Icon {
    name: "molly-board",
    view: 16.0,
    body: outline!(
        r#"<rect x="1.75" y="2.25" width="12.5" height="11.5" rx="2"/><rect x="4.7" y="5.1" width="3.5" height="2.9" rx=".5" fill="currentColor" stroke="none"/><rect x="8.7" y="8.7" width="2.6" height="2.2" rx=".5" fill="currentColor" stroke="none"/>"#
    ),
};

pub static ARROW_RIGHT: Icon =
    Icon { name: "molly-arrow-right", view: 16.0, body: outline!(r#"<path d="M2.5 8h11M8.8 3.3 13.5 8l-4.7 4.7"/>"#) };

pub static CODE_FILE: Icon = Icon {
    name: "molly-code-file",
    view: 16.0,
    body: outline!(r#"<path d="M5 4 1.3 8 5 12m6-8 3.7 4-3.7 4M9.15 2.5l-2.3 11"/>"#),
};

pub static SERVER: Icon = Icon {
    name: "molly-server",
    view: 16.0,
    body: outline!(
        r#"<rect x="1.55" y="1.9" width="12.9" height="4.9" rx="1.55"/><rect x="1.55" y="9.2" width="12.9" height="4.9" rx="1.55"/><circle cx="4.3" cy="4.35" r="0.85" fill="currentColor" stroke="none"/><circle cx="4.3" cy="11.65" r="0.85" fill="currentColor" stroke="none"/>"#
    ),
};

pub static PAPERCLIP: Icon = Icon {
    name: "molly-paperclip",
    view: 16.0,
    body: outline!(
        r#"<path d="M13.9 7.85 8.5 13.25a4.05 4.05 0 0 1-5.73-5.73l5.45-5.45a2.7 2.7 0 0 1 3.82 3.82l-5.4 5.4a1.35 1.35 0 0 1-1.91-1.91l4.9-4.9"/>"#
    ),
};

pub static IMAGE: Icon = Icon {
    name: "molly-image",
    view: 16.0,
    body: outline!(
        r#"<rect x="1.5" y="2.5" width="13" height="11" rx="2"/><circle cx="10.95" cy="5.95" r="1.05"/><path d="m1.7 11 4-4 4 4 2-1.9 2.6 2.45"/>"#
    ),
};

pub static STOP: Icon = Icon {
    name: "molly-stop",
    view: 16.0,
    body: outline!(r#"<rect x="3.6" y="3.6" width="8.8" height="8.8" rx="2" fill="currentColor" stroke="none"/>"#),
};

pub use NEW_CHAT as PENCIL;

pub static ALERT: Icon = Icon {
    name: "molly-alert",
    view: 16.0,
    body: outline!(
        r#"<circle cx="8" cy="8" r="6.25"/><path d="M8 4.5v4"/><circle cx="8" cy="11.25" r="0.85" fill="currentColor" stroke="none"/>"#
    ),
};

pub static CIRCLE: Icon =
    Icon { name: "molly-circle", view: 16.0, body: outline!(r#"<circle cx="8" cy="8" r="6.25"/>"#) };

pub static CIRCLE_HALF: Icon = Icon {
    name: "molly-circle-half",
    view: 16.0,
    body: outline!(
        r#"<circle cx="8" cy="8" r="6.25"/><path fill="currentColor" stroke="none" d="M8 1.75a6.25 6.25 0 0 0 0 12.5Z"/>"#
    ),
};

pub static CIRCLE_X: Icon = Icon {
    name: "molly-circle-x",
    view: 16.0,
    body: outline!(r#"<circle cx="8" cy="8" r="6.25"/><path d="m5.9 5.9 4.2 4.2m0-4.2-4.2 4.2"/>"#),
};

pub static EYE: Icon = Icon {
    name: "molly-eye",
    view: 16.0,
    body: outline!(r#"<path d="M1.25 8Q8-2 14.75 8 8 18 1.25 8Z"/><circle cx="8" cy="8" r="2.2"/>"#),
};

pub static EYE_OFF: Icon = Icon {
    name: "molly-eye-off",
    view: 16.0,
    body: outline!(
        r#"<path d="M2 2l12 12M5.8 3.55Q11 1.75 14.75 8q-.65 1.25-2 2.55M3.5 5.3Q2 6.6 1.25 8q4.1 6.5 9.5 4.1M5.9 7.05a2.3 2.3 0 0 0 3.05 3.05"/>"#
    ),
};

pub static CIRCLE_CHECK: Icon = Icon {
    name: "molly-circle-check",
    view: 16.0,
    body: outline!(r#"<circle cx="8" cy="8" r="6.25"/><path d="m4.95 8.15 2.1 2.15 4.2-4.55"/>"#),
};

pub static ZAP: Icon = Icon {
    name: "molly-zap",
    view: 16.0,
    body: outline!(r#"<path d="M9.25 1.35 2.8 9h4.45l-.5 5.65L13.2 7H8.75Z"/>"#),
};

pub static KEY: Icon = Icon {
    name: "molly-key",
    view: 16.0,
    body: outline!(
        r#"<circle cx="5.05" cy="10.95" r="3.25"/><path d="M7.4 8.6 14 2m-4 4 1.85 1.85M12.4 3.6l1.5 1.5"/>"#
    ),
};

pub static EXTERNAL: Icon = Icon {
    name: "molly-external",
    view: 16.0,
    body: outline!(
        r#"<path d="M9.1 2h4.9v4.9M13.7 2.3 7.3 8.7M6.35 3H4a2 2 0 0 0-2 2v7a2 2 0 0 0 2 2h7a2 2 0 0 0 2-2V9.65"/>"#
    ),
};

pub static COPY: Icon = Icon {
    name: "molly-copy",
    view: 16.0,
    body: outline!(
        r#"<rect x="5.5" y="5.5" width="8.7" height="8.7" rx="1.85"/><path d="M10.5 3.55c0-.95-.8-1.75-1.75-1.75H3.6c-1 0-1.8.8-1.8 1.8v5.15c0 .95.8 1.75 1.75 1.75"/>"#
    ),
};

/// `COPY` with a plus on the one in front.
pub static DUPLICATE: Icon = Icon {
    name: "molly-duplicate",
    view: 16.0,
    body: outline!(
        r#"<rect x="5.5" y="5.5" width="8.7" height="8.7" rx="1.85"/><path d="M10.5 3.55c0-.95-.8-1.75-1.75-1.75H3.6c-1 0-1.8.8-1.8 1.8v5.15c0 .95.8 1.75 1.75 1.75M9.85 7.9v3.9M7.9 9.85h3.9"/>"#
    ),
};

pub static CLIPBOARD: Icon = Icon {
    name: "molly-clipboard",
    view: 16.0,
    body: outline!(
        r#"<path d="M5.6 3.1H4.4c-.95 0-1.75.8-1.75 1.75v7.6c0 .95.8 1.75 1.75 1.75h7.2c.95 0 1.75-.8 1.75-1.75v-7.6c0-.95-.8-1.75-1.75-1.75h-1.2"/><rect x="5.6" y="1.8" width="4.8" height="2.6" rx="1.1"/>"#
    ),
};

pub static DOWNLOAD: Icon = Icon {
    name: "molly-download",
    view: 16.0,
    body: outline!(
        r#"<path d="M8 2.25v7.5M4.9 6.9 8 10l3.1-3.1M2.5 11.25V12c0 .97.78 1.75 1.75 1.75h7.5c.97 0 1.75-.78 1.75-1.75v-.75"/>"#
    ),
};

pub static ARROW_DOWN: Icon =
    Icon { name: "molly-arrow-down", view: 16.0, body: outline!(r#"<path d="M8 2.5v11M3.3 8.8 8 13.5l4.7-4.7"/>"#) };

pub static CHEVRON_UP: Icon =
    Icon { name: "molly-chevron-up", view: 16.0, body: outline!(r#"<path d="M3.5 10.25 8 5.75l4.5 4.5"/>"#) };

pub static POINTER: Icon = Icon {
    name: "molly-pointer",
    view: 16.0,
    body: outline!(r#"<path d="M2.8 2.05 14 7.15l-5 1.9-1.9 5ZM9 9.05l4.55 4.55"/>"#),
};

/// Words straight on a board's page.
pub static TEXT: Icon = Icon {
    name: "molly-text",
    view: 16.0,
    body: outline!(r#"<path d="M3.1 4.5V2.9h9.8v1.6M8 2.9v10.2M6.2 13.1h3.6"/>"#),
};

pub static BOX: Icon = Icon {
    name: "molly-box",
    view: 16.0,
    body: outline!(
        r#"<path d="M4 3.2h8a1.8 1.8 0 0 1 1.8 1.8v6a1.8 1.8 0 0 1-1.8 1.8H4A1.8 1.8 0 0 1 2.2 11V5A1.8 1.8 0 0 1 4 3.2Z"/>"#
    ),
};

pub static OVAL: Icon = Icon {
    name: "molly-oval",
    view: 16.0,
    body: outline!(r#"<path d="M8 3.1c3.4 0 6 2.1 6 4.9s-2.600 4.900-6 4.900S2 10.800 2 8s2.600-4.900 6-4.900Z"/>"#),
};

pub static DIAMOND: Icon =
    Icon { name: "molly-diamond", view: 16.0, body: outline!(r#"<path d="M8 1.900 14.100 8 8 14.100 1.900 8Z"/>"#) };

/// An arrow from one thing on a board to another.
pub static CONNECT: Icon =
    Icon { name: "molly-connect", view: 16.0, body: outline!(r#"<path d="M3 13 12.700 3.300M6.600 3h6.400v6.400"/>"#) };

pub static CONNECT_BOTH: Icon = Icon {
    name: "molly-connect-both",
    view: 16.0,
    body: outline!(r#"<path d="M3.300 12.700 12.700 3.300M8 3h5v5M3 8v5h5"/>"#),
};

pub static CONNECT_PLAIN: Icon =
    Icon { name: "molly-connect-plain", view: 16.0, body: outline!(r#"<path d="M3 13 13 3"/>"#) };

/// A line drawn by hand.
pub static PEN: Icon = Icon {
    name: "molly-pen",
    view: 16.0,
    body: outline!(
        r#"<path d="M1.900 10.900C3.400 6.300 5.500 3.300 6.900 4.200c1.900 1.200-2.900 6.900-1.200 7.900 1.600.9 3.200-4.300 4.800-3.500 1.300.6-.6 3 3.600 2.700"/>"#
    ),
};

/// Things set straight.
pub static TIDY: Icon = Icon {
    name: "molly-tidy",
    view: 16.0,
    body: outline!(
        r#"<path d="M2.300 2.300h4.400v4.400H2.300ZM9.300 2.300h4.400v4.400H9.300ZM2.300 9.300h4.400v4.400H2.300ZM9.300 9.300h4.400v4.400H9.300Z"/>"#
    ),
};

/// A comment on a page: a speech bubble with its tail at the lower left, like a pin.
pub static COMMENT: Icon = Icon {
    name: "molly-comment",
    view: 16.0,
    body: outline!(r#"<path d="M2 13.9V8a5.95 5.95 0 1 1 5.95 5.9Z"/><path d="M5.6 7.1h4.7M5.6 9.6h3"/>"#),
};

/// Text picked out of a page: an I-beam beside lines of text.
pub static TEXT_SELECT: Icon = Icon {
    name: "molly-text-select",
    view: 16.0,
    body: outline!(r#"<path d="M1.5 3.9H8M1.5 8H6.9M1.5 12.1H8M12.1 2v12m-2.05-12h4.1m-4.1 12h4.1"/>"#),
};

/// The icon for a piece of page context sent to the chat.
pub fn context_icon(kind: crate::thread::ContextKind) -> &'static Icon {
    match kind {
        crate::thread::ContextKind::Element => &POINTER,
        crate::thread::ContextKind::Selection => &TEXT_SELECT,
        crate::thread::ContextKind::Page => &GLOBE,
        crate::thread::ContextKind::PullRequest => &PULL_REQUEST,
        crate::thread::ContextKind::Diff => &DIFF,
        crate::thread::ContextKind::File => &FILES,
        crate::thread::ContextKind::Terminal => &TERMINAL,
        crate::thread::ContextKind::Annotation => &PENCIL,
        crate::thread::ContextKind::Board => &BOARD,
        crate::thread::ContextKind::Pasted | crate::thread::ContextKind::Log => &LINES,
    }
}

/// How words and lines are written in a note.
pub static BOLD: Icon = Icon {
    name: "molly-bold",
    view: 16.0,
    body: outline!(
        r#"<path d="M4.3 2.6h4.2a2.6 2.6 0 0 1 0 5.2H4.3Zm0 5.2h5a2.8 2.8 0 0 1 0 5.6h-5Z" stroke-width="1.8"/>"#
    ),
};

pub static ITALIC: Icon = Icon {
    name: "molly-italic",
    view: 16.0,
    body: outline!(r#"<path d="M6.6 2.7h5.2M4.2 13.3h5.2M9.6 2.7 6.4 13.3"/>"#),
};

pub static STRIKE: Icon = Icon {
    name: "molly-strike",
    view: 16.0,
    body: outline!(
        r#"<path d="M1.9 8h12.2M11.5 4.7a3.1 2.4 0 0 0-3.2-2.1C6.1 2.6 4.7 3.7 4.7 5.2c0 .9.4 1.5 1.1 1.9M4.3 11.1a3.3 2.5 0 0 0 3.6 2.3c2.2 0 3.7-1.1 3.7-2.7 0-.2 0-.4-.1-.6"/>"#
    ),
};

pub static LINK: Icon = Icon {
    name: "molly-link",
    view: 16.0,
    body: outline!(
        r#"<path d="M6.7 9.3a2.75 2.75 0 0 0 3.9 0l2.7-2.7a2.75 2.75 0 0 0-3.9-3.9l-1 1M9.3 6.7a2.75 2.75 0 0 0-3.9 0L2.7 9.4a2.75 2.75 0 0 0 3.9 3.9l1-1"/>"#
    ),
};

pub static HEADING: Icon = Icon {
    name: "molly-heading",
    view: 16.0,
    body: outline!(r#"<path d="M3.7 2.7v10.6M12.3 2.7v10.6M3.7 8h8.6" stroke-width="1.6"/>"#),
};

pub static SUBHEADING: Icon =
    Icon { name: "molly-subheading", view: 16.0, body: outline!(r#"<path d="M5 4.6v7.2M11 4.6v7.2M5 8.2h6"/>"#) };

pub static BULLETS: Icon = Icon {
    name: "molly-bullets",
    view: 16.0,
    body: outline!(
        r#"<path d="M6 4h8M6 8h8M6 12h8"/><g fill="currentColor" stroke="none"><circle cx="2.7" cy="4" r="1.05"/><circle cx="2.7" cy="8" r="1.05"/><circle cx="2.7" cy="12" r="1.05"/></g>"#
    ),
};

pub static NUMBERS: Icon = Icon {
    name: "molly-numbers",
    view: 16.0,
    body: outline!(
        r#"<path d="M7 4.2h7M7 11.8h7M2.2 3.1l1.2-.8v4M1.9 10.3c.2-.6.7-.9 1.2-.9.7 0 1.2.4 1.2 1 0 .9-2.4 1.7-2.4 3.1h2.5"/>"#
    ),
};

pub static TODO: Icon = Icon {
    name: "molly-todo",
    view: 16.0,
    body: outline!(r#"<rect x="2.3" y="2.3" width="11.4" height="11.4" rx="2.6"/><path d="m5.3 8.2 1.9 1.9 3.6-4"/>"#),
};

pub static QUOTE: Icon =
    Icon { name: "molly-quote", view: 16.0, body: outline!(r#"<path d="M2.7 3v10M6 4.5h8M6 8h8M6 11.5h5"/>"#) };

pub static RULE: Icon = Icon {
    name: "molly-rule",
    view: 16.0,
    body: outline!(r#"<path d="M2 8h12"/><path d="M4 4h8M4 12h8" opacity=".4"/>"#),
};

// Provider logos from Simple Icons (CC0, simpleicons.org), drawn in one ink like every other icon.
pub static LOGO_CLAUDE: Icon = Icon {
    name: "molly-logo-claude",
    view: 24.0,
    body: r#"<path d="m4.7144 15.9555 4.7174-2.6471.079-.2307-.079-.1275h-.2307l-.7893-.0486-2.6956-.0729-2.3375-.0971-2.2646-.1214-.5707-.1215-.5343-.7042.0546-.3522.4797-.3218.686.0608 1.5179.1032 2.2767.1578 1.6514.0972 2.4468.255h.3886l.0546-.1579-.1336-.0971-.1032-.0972L6.973 9.8356l-2.55-1.6879-1.3356-.9714-.7225-.4918-.3643-.4614-.1578-1.0078.6557-.7225.8803.0607.2246.0607.8925.686 1.9064 1.4754 2.4893 1.8336.3643.3035.1457-.1032.0182-.0728-.164-.2733-1.3539-2.4467-1.445-2.4893-.6435-1.032-.17-.6194c-.0607-.255-.1032-.4674-.1032-.7285L6.287.1335 6.6997 0l.9957.1336.419.3642.6192 1.4147 1.0018 2.2282 1.5543 3.0296.4553.8985.2429.8318.091.255h.1579v-.1457l.1275-1.706.2368-2.0947.2307-2.6957.0789-.7589.3764-.9107.7468-.4918.5828.2793.4797.686-.0668.4433-.2853 1.8517-.5586 2.9021-.3643 1.9429h.2125l.2429-.2429.9835-1.3053 1.6514-2.0643.7286-.8196.85-.9046.5464-.4311h1.0321l.759 1.1293-.34 1.1657-1.0625 1.3478-.8804 1.1414-1.2628 1.7-.7893 1.36.0729.1093.1882-.0183 2.8535-.607 1.5421-.2794 1.8396-.3157.8318.3886.091.3946-.3278.8075-1.967.4857-2.3072.4614-3.4364.8136-.0425.0304.0486.0607 1.5482.1457.6618.0364h1.621l3.0175.2247.7892.522.4736.6376-.079.4857-1.2142.6193-1.6393-.3886-3.825-.9107-1.3113-.3279h-.1822v.1093l1.0929 1.0686 2.0035 1.8092 2.5075 2.3314.1275.5768-.3218.4554-.34-.0486-2.2039-1.6575-.85-.7468-1.9246-1.621h-.1275v.17l.4432.6496 2.3436 3.5214.1214 1.0807-.17.3521-.6071.2125-.6679-.1214-1.3721-1.9246L14.38 17.959l-1.1414-1.9428-.1397.079-.674 7.2552-.3156.3703-.7286.2793-.6071-.4614-.3218-.7468.3218-1.4753.3886-1.9246.3157-1.53.2853-1.9004.17-.6314-.0121-.0425-.1397.0182-1.4328 1.9672-2.1796 2.9446-1.7243 1.8456-.4128.164-.7164-.3704.0667-.6618.4008-.5889 2.386-3.0357 1.4389-1.882.929-1.0868-.0062-.1579h-.0546l-6.3385 4.1164-1.1293.1457-.4857-.4554.0608-.7467.2307-.2429 1.9064-1.3114Z" fill="currentColor"/>"#,
};

pub static LOGO_OPENAI: Icon = Icon {
    name: "molly-logo-openai",
    view: 24.0,
    body: r#"<path d="M22.2819 9.8211a5.9847 5.9847 0 0 0-.5157-4.9108 6.0462 6.0462 0 0 0-6.5098-2.9A6.0651 6.0651 0 0 0 4.9807 4.1818a5.9847 5.9847 0 0 0-3.9977 2.9 6.0462 6.0462 0 0 0 .7427 7.0966 5.98 5.98 0 0 0 .511 4.9107 6.051 6.051 0 0 0 6.5146 2.9001A5.9847 5.9847 0 0 0 13.2599 24a6.0557 6.0557 0 0 0 5.7718-4.2058 5.9894 5.9894 0 0 0 3.9977-2.9001 6.0557 6.0557 0 0 0-.7475-7.0729zm-9.022 12.6081a4.4755 4.4755 0 0 1-2.8764-1.0408l.1419-.0804 4.7783-2.7582a.7948.7948 0 0 0 .3927-.6813v-6.7369l2.02 1.1686a.071.071 0 0 1 .038.052v5.5826a4.504 4.504 0 0 1-4.4945 4.4944zm-9.6607-4.1254a4.4708 4.4708 0 0 1-.5346-3.0137l.142.0852 4.783 2.7582a.7712.7712 0 0 0 .7806 0l5.8428-3.3685v2.3324a.0804.0804 0 0 1-.0332.0615L9.74 19.9502a4.4992 4.4992 0 0 1-6.1408-1.6464zM2.3408 7.8956a4.485 4.485 0 0 1 2.3655-1.9728V11.6a.7664.7664 0 0 0 .3879.6765l5.8144 3.3543-2.0201 1.1685a.0757.0757 0 0 1-.071 0l-4.8303-2.7865A4.504 4.504 0 0 1 2.3408 7.872zm16.5963 3.8558L13.1038 8.364 15.1192 7.2a.0757.0757 0 0 1 .071 0l4.8303 2.7913a4.4944 4.4944 0 0 1-.6765 8.1042v-5.6772a.79.79 0 0 0-.407-.667zm2.0107-3.0231l-.142-.0852-4.7735-2.7818a.7759.7759 0 0 0-.7854 0L9.409 9.2297V6.8974a.0662.0662 0 0 1 .0284-.0615l4.8303-2.7866a4.4992 4.4992 0 0 1 6.6802 4.66zM8.3065 12.863l-2.02-1.1638a.0804.0804 0 0 1-.038-.0567V6.0742a4.4992 4.4992 0 0 1 7.3757-3.4537l-.142.0805L8.704 5.459a.7948.7948 0 0 0-.3927.6813zm1.0976-2.3654l2.602-1.4998 2.6069 1.4998v2.9994l-2.5974 1.4997-2.6067-1.4997Z" fill="currentColor"/>"#,
};

pub static LOGO_COPILOT: Icon = Icon {
    name: "molly-logo-githubcopilot",
    view: 24.0,
    body: r#"<path d="M23.922 16.997C23.061 18.492 18.063 22.02 12 22.02 5.937 22.02.939 18.492.078 16.997A.641.641 0 0 1 0 16.741v-2.869a.883.883 0 0 1 .053-.22c.372-.935 1.347-2.292 2.605-2.656.167-.429.414-1.055.644-1.517a10.098 10.098 0 0 1-.052-1.086c0-1.331.282-2.499 1.132-3.368.397-.406.89-.717 1.474-.952C7.255 2.937 9.248 1.98 11.978 1.98c2.731 0 4.767.957 6.166 2.093.584.235 1.077.546 1.474.952.85.869 1.132 2.037 1.132 3.368 0 .368-.014.733-.052 1.086.23.462.477 1.088.644 1.517 1.258.364 2.233 1.721 2.605 2.656a.841.841 0 0 1 .053.22v2.869a.641.641 0 0 1-.078.256Zm-11.75-5.992h-.344a4.359 4.359 0 0 1-.355.508c-.77.947-1.918 1.492-3.508 1.492-1.725 0-2.989-.359-3.782-1.259a2.137 2.137 0 0 1-.085-.104L4 11.746v6.585c1.435.779 4.514 2.179 8 2.179 3.486 0 6.565-1.4 8-2.179v-6.585l-.098-.104s-.033.045-.085.104c-.793.9-2.057 1.259-3.782 1.259-1.59 0-2.738-.545-3.508-1.492a4.359 4.359 0 0 1-.355-.508Zm2.328 3.25c.549 0 1 .451 1 1v2c0 .549-.451 1-1 1-.549 0-1-.451-1-1v-2c0-.549.451-1 1-1Zm-5 0c.549 0 1 .451 1 1v2c0 .549-.451 1-1 1-.549 0-1-.451-1-1v-2c0-.549.451-1 1-1Zm3.313-6.185c.136 1.057.403 1.913.878 2.497.442.544 1.134.938 2.344.938 1.573 0 2.292-.337 2.657-.751.384-.435.558-1.15.558-2.361 0-1.14-.243-1.847-.705-2.319-.477-.488-1.319-.862-2.824-1.025-1.487-.161-2.192.138-2.533.529-.269.307-.437.808-.438 1.578v.021c0 .265.021.562.063.893Zm-1.626 0c.042-.331.063-.628.063-.894v-.02c-.001-.77-.169-1.271-.438-1.578-.341-.391-1.046-.69-2.533-.529-1.505.163-2.347.537-2.824 1.025-.462.472-.705 1.179-.705 2.319 0 1.211.175 1.926.558 2.361.365.414 1.084.751 2.657.751 1.21 0 1.902-.394 2.344-.938.475-.584.742-1.44.878-2.497Z" fill="currentColor"/>"#,
};

/// Google Antigravity's arch, one-color variant from its official press assets
/// (antigravity.google/press), drawn in one ink like every other logo.
pub static LOGO_ANTIGRAVITY: Icon = Icon {
    name: "molly-logo-antigravity",
    view: 180.0,
    body: r#"<path d="M144.248 149.062C151.748 154.688 162.998 150.938 152.685 140.625C121.748 110.625 128.31 28.125 89.8727 28.125C51.4352 28.125 57.9977 110.625 27.0602 140.625C15.8102 151.875 27.9977 154.688 35.4977 149.062C64.5602 129.375 62.6852 94.6875 89.8727 94.6875C117.06 94.6875 115.185 129.375 144.248 149.062Z" fill="currentColor"/>"#,
};

pub static LOGO_OPENCODE: Icon = Icon {
    name: "molly-logo-opencode",
    view: 24.0,
    body: r#"<path d="M22 24H2V0h20zM17 4.8H7v14.4h10z" fill="currentColor"/>"#,
};

// grok.com/product/build · the mark in its header
pub static LOGO_GROK: Icon = Icon::svg(
    "molly-logo-grok",
    r#"<svg viewBox="-1.8 -0.8 37.9 33.6"><path fill="currentColor" d="M13.374 20.5407L24.4555 12.3506C24.9988 11.9491 25.7753 12.1057 26.0342 12.7294C27.3966 16.0185 26.7879 19.9712 24.0772 22.6851C21.3666 25.3989 17.595 25.9941 14.1477 24.6386L10.3818 26.3843C15.7832 30.0806 22.3422 29.1665 26.4409 25.0601C29.692 21.8051 30.6989 17.3683 29.7574 13.3673L29.7659 13.3758C28.4006 7.49809 30.1016 5.14871 33.5859 0.344576C33.6683 0.230667 33.7508 0.116757 33.8333 0L29.2482 4.59055V4.57631L13.3712 20.5436M11.0867 22.5312C7.20979 18.8234 7.87821 13.0852 11.1862 9.77618C13.6323 7.3271 17.64 6.32755 21.1385 7.79698L24.8959 6.05986C24.219 5.57005 23.3514 5.04322 22.3559 4.67301C17.8562 2.81914 12.469 3.7418 8.81115 7.40114C5.29271 10.9238 4.18626 16.3402 6.08628 20.9621C7.5056 24.4164 5.17893 26.8597 2.8352 29.3259C2.00465 30.2001 1.17126 31.0744 0.5 31.9999L11.0838 22.534"/></svg>"#,
);

// kiro.dev/icon.svg · the two eye paths knock out the silhouette
pub static LOGO_KIRO: Icon = Icon::svg(
    "molly-logo-kiro",
    r#"<svg viewBox="272 202 655 796"><path fill="currentColor" fill-rule="evenodd" d="M398.554 818.914C316.315 1001.03 491.477 1046.74 620.672 940.156C658.687 1059.66 801.052 970.473 852.234 877.795C964.787 673.567 919.318 465.357 907.64 422.374C827.637 129.443 427.623 128.946 358.8 423.865C342.651 475.544 342.402 534.18 333.458 595.051C328.986 625.86 325.507 645.488 313.83 677.785C306.873 696.424 297.68 712.819 282.773 740.645C259.915 783.881 269.604 867.113 387.87 823.883L399.051 818.914H398.554ZM636.123 549.353C603.328 549.353 598.359 510.097 598.359 486.742C598.359 465.623 602.086 448.977 609.293 438.293C615.504 428.852 624.697 424.131 636.123 424.131C647.555 424.131 657.492 428.852 664.447 438.541C672.398 449.474 676.623 466.12 676.623 486.742C676.623 525.998 661.471 549.353 636.375 549.353H636.123ZM771.24 549.353C738.445 549.353 733.477 510.097 733.477 486.742C733.477 465.623 737.203 448.977 744.41 438.293C750.621 428.852 759.814 424.131 771.24 424.131C782.672 424.131 792.609 428.852 799.564 438.541C807.516 449.474 811.74 466.12 811.74 486.742C811.74 525.998 796.588 549.353 771.492 549.353H771.24Z"/></svg>"#,
);

// fx.sh · logo-fx-glyph
pub static LOGO_FX: Icon = Icon::svg(
    "molly-logo-fx",
    r#"<svg viewBox="166.241 0 155.861 156"><path fill="currentColor" fill-rule="evenodd" d="M237.89 0C243.18 0 249.38 1.42 253.03 3.07L255.09 4.01L250.08 18.63L247.68 17.75C244.9 16.72 241.94 15.8 238.49 15.8C234.98 15.8 232.79 16.56 231.08 18.32C229.23 20.23 227.63 23.64 226.23 29.76L226.23 29.76L226.23 29.76L225.14 34.85H241.67L260.43 34.95L260.69 34.95L260.84 35.17L278.85 61.63L296.74 34.95H320.87L291.68 76.74L322.1 119.75H299.33L299.18 119.55L241.14 40.48L239.35 49.4H222.07L205.69 127.21C203.93 135.71 201.19 142.84 196.78 147.87C192.27 153.01 186.2 155.75 178.34 155.75C174.18 155.75 170.75 155.11 167.91 154.11L166.24 153.52V137.18L166.9 137.4L169.53 138.28C172.18 139.16 174.41 139.8 177.14 139.8C178.53 139.8 179.7 139.53 180.73 138.98C181.76 138.43 182.68 137.6 183.52 136.44C185.3 133.99 186.72 130.13 187.9 124.67L203.76 49.4H189.87L191.76 39.44L192.04 39.35L206.82 34.47L208.15 28.64C210.52 18.21 213.77 10.94 218.71 6.32C223.74 1.61 230.13 0 237.89 0ZM273.99 99.08L260.07 120.25H234.54L261 82.02L273.99 99.08Z"/></svg>"#,
);

// pi.dev · pi-logo-mark, retaining the three original segments
pub static LOGO_PI: Icon = Icon::svg(
    "molly-logo-pi",
    r#"<svg viewBox="165.29 165.29 469.43 469.43"><path fill="currentColor" fill-rule="evenodd" d="M165.29 165.29H517.36V400H400V282.65H165.29ZM165.29 282.65H282.65V400H400V517.36H282.65V634.72H165.29ZM517.36 400H634.72V634.72H517.36Z"/></svg>"#,
);

// meta-models.github.io/muse-code-sdk/1.4/favicon.svg · documentation mark
pub static LOGO_MUSE: Icon = Icon::svg(
    "molly-logo-muse",
    r#"<svg viewBox="14 18 36 28"><path fill="currentColor" fill-rule="evenodd" d="M14 46V18h8l10 15 10-15h8v28h-8V31L32 46 22 31v15z"/></svg>"#,
);

/// The logo for an agent, when Molly has one.
pub fn provider_logo(provider: &str) -> Option<&'static Icon> {
    match provider {
        "claude" => Some(&LOGO_CLAUDE),
        "codex" => Some(&LOGO_OPENAI),
        "copilot" => Some(&LOGO_COPILOT),
        "antigravity" => Some(&LOGO_ANTIGRAVITY),
        "opencode" => Some(&LOGO_OPENCODE),
        "cursor" => Some(&LOGO_GROK),
        "kiro" => Some(&LOGO_KIRO),
        "fx" => Some(&LOGO_FX),
        "pi" => Some(&LOGO_PI),
        "muse" => Some(&LOGO_MUSE),
        _ => None,
    }
}

/// A shield: Supervised, where Molly asks before it acts.
pub static SHIELD: Icon = Icon {
    name: "molly-shield",
    view: 16.0,
    body: outline!(r#"<path d="M8 1.35 13.6 3.5v4c0 3.15-2.1 5.5-5.6 7.15C4.5 13 2.4 10.65 2.4 7.5v-4Z"/>"#),
};

/// A shield with a tick: Auto, where Claude checks each action itself.
pub static SHIELD_CHECK: Icon = Icon {
    name: "molly-shield-check",
    view: 16.0,
    body: outline!(
        r#"<path d="M8 1.35 13.6 3.5v4c0 3.15-2.1 5.5-5.6 7.15C4.5 13 2.4 10.65 2.4 7.5v-4ZM5.6 7.9l1.75 1.75 3.2-3.4"/>"#
    ),
};

/// A pencil with a tick: Auto-accept edits.
pub static EDIT_CHECK: Icon = Icon {
    name: "molly-edit-check",
    view: 16.0,
    body: outline!(
        r#"<path d="M2 12.45l.65-3.1 7.25-7.2a1.3 1.3 0 0 1 1.85 0l.55.55a1.3 1.3 0 0 1 0 1.85l-7.2 7.25ZM8.35 3.7l2.4 2.4M8 12.2l2.1 2.1 4.5-4.8"/>"#
    ),
};

/// An open padlock: Full access, nothing asks first.
pub static UNLOCK: Icon = Icon {
    name: "molly-unlock",
    view: 16.0,
    body: outline!(
        r#"<rect x="2.8" y="7" width="10.4" height="7.25" rx="1.85"/><path d="M4.9 7V4.85a3.1 3.1 0 0 1 6.1-.8"/>"#
    ),
};

/// A closed padlock: private GitHub repository.
pub static LOCK: Icon = Icon {
    name: "molly-lock",
    view: 16.0,
    body: outline!(
        r#"<rect x="2.8" y="7" width="10.4" height="7.25" rx="1.85"/><path d="M4.9 7V4.85a3.1 3.1 0 1 1 6.2 0V7"/>"#
    ),
};

/// GitHub mark in outline style for cloning repositories from GitHub.
pub static GITHUB: Icon = Icon {
    name: "molly-github",
    view: 16.0,
    body: outline!(
        r#"<g transform="translate(8 8) scale(1.1) translate(-8 -8)"><path d="M6.2 12.6C3.9 13.3 3.9 11.4 3 11.1M10 13.5V11.3C10 10.6 9.8 10.2 9.4 9.9C11.3 9.7 13 9 13 6.2C13 5.4 12.7 4.7 12.2 4.1C12.3 3.8 12.5 3 12.1 2C12.1 2 11.4 1.8 10 2.7C9.3 2.5 8.7 2.4 8 2.4C7.3 2.4 6.7 2.5 6 2.7C4.6 1.8 3.9 2 3.9 2C3.5 3 3.7 3.8 3.8 4.1C3.3 4.7 3 5.4 3 6.2C3 9 4.7 9.7 6.6 9.9C6.2 10.2 6 10.6 6 11.3V13.5" stroke-width="1.23"/></g>"#
    ),
};
