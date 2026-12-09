//! gitux's icons: 16-unit outline glyphs drawn in the element's colour, sized to sit on the
//! same grid as the text beside them.

use rune::Icon;

macro_rules! glyph {
    ($name:ident, $id:literal, $body:literal) => {
        pub static $name: Icon = Icon {
            name: concat!("gitux-", $id),
            view: 16.0,
            body: concat!(
                r#"<g fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round">"#,
                $body,
                "</g>"
            ),
        };
    };
}

glyph!(FETCH, "fetch", r#"<path d="M13.5 8a5.5 5.5 0 1 1-1.6-3.9"/><path d="M13.5 2.5v3h-3"/>"#);
glyph!(PULL, "pull", r#"<path d="M8 2.5v8"/><path d="M4.5 7 8 10.5 11.5 7"/><path d="M3 13.5h10"/>"#);
glyph!(PUSH, "push", r#"<path d="M8 13.5v-8"/><path d="M4.5 9 8 5.5 11.5 9"/><path d="M3 2.5h10"/>"#);
glyph!(
    BRANCH,
    "branch",
    r#"<circle cx="5" cy="3.5" r="1.5"/><circle cx="5" cy="12.5" r="1.5"/><circle cx="11" cy="3.5" r="1.5"/><path d="M5 5v6"/><path d="M11 5c0 3.5-6 2.5-6 6"/>"#
);
glyph!(STASH, "stash", r#"<path d="M2.5 3h11v3h-11z"/><path d="M3.5 6v7h9V6"/><path d="M6.5 8.5h3"/>"#);
glyph!(DISCARD, "discard", r#"<path d="M3 6.5h7a3.5 3.5 0 0 1 0 7H6"/><path d="M5.5 4 3 6.5 5.5 9"/>"#);
glyph!(STAGE, "stage", r#"<path d="M8 3.5v9"/><path d="M3.5 8h9"/>"#);
glyph!(UNSTAGE, "unstage", r#"<path d="M3.5 8h9"/>"#);
glyph!(STAGE_ALL, "stage-all", r#"<path d="M2.5 2.5h11v11h-11z"/><path d="M8 5v6"/><path d="M5 8h6"/>"#);
glyph!(UNSTAGE_ALL, "unstage-all", r#"<path d="M2.5 2.5h11v11h-11z"/><path d="M5 8h6"/>"#);
glyph!(SEARCH, "search", r#"<circle cx="7" cy="7" r="4.5"/><path d="M13.5 13.5 10.2 10.2"/>"#);
glyph!(CHANGES, "changes", r#"<path d="M3.5 2.5h6l3 3v8h-9z"/><path d="M8 6.5v4"/><path d="M6 8.5h4"/>"#);
glyph!(HISTORY, "history", r#"<circle cx="8" cy="8" r="5.5"/><path d="M8 5v3l2 1.5"/>"#);
glyph!(TAG, "tag", r#"<path d="M2.5 2.5h5.5l5.5 5.5-5.5 5.5-5.5-5.5z"/><circle cx="5.5" cy="5.5" r="1"/>"#);
glyph!(
    REMOTE,
    "remote",
    r#"<path d="M4.5 12.5a3 3 0 0 1-.4-6 4 4 0 0 1 7.8 0 3 3 0 0 1-.4 6z"/>"#
);
glyph!(MINIMIZE, "minimize", r#"<path d="M4 8.5h8"/>"#);
glyph!(MAXIMIZE, "maximize", r#"<path d="M4.5 4.5h7v7h-7z"/>"#);
glyph!(RESTORE, "restore", r#"<path d="M4.5 6.5h5v5h-5z"/><path d="M6.5 6.5v-2h5v5h-2"/>"#);
glyph!(CLOSE, "close", r#"<path d="M4.5 4.5l7 7M11.5 4.5l-7 7"/>"#);
glyph!(RESET, "reset", r#"<path d="M3.5 8a4.5 4.5 0 1 0 1.3-3.2"/><path d="M4.5 2v3h3"/><circle cx="8" cy="8" r="1"/>"#);
glyph!(GRIP, "grip", r#"<path d="M4 5.5h8"/><path d="M4 8h8"/><path d="M4 10.5h8"/>"#);
glyph!(FILE, "file", r#"<path d="M3.5 2.5h6l3 3v8h-9z"/><path d="M9.5 2.5v3h3"/>"#);
glyph!(WARNING, "warning", r#"<path d="M8 2.5 14 13.5H2z"/><path d="M8 6.5v3.5"/><path d="M8 12v.01"/>"#);
glyph!(TAKE_OURS, "take-ours", r#"<path d="M2.5 3v10"/><path d="M5.5 8h8"/><path d="M10.5 5l3 3-3 3"/>"#);
glyph!(TAKE_THEIRS, "take-theirs", r#"<path d="M13.5 3v10"/><path d="M10.5 8h-8"/><path d="M5.5 5l-3 3 3 3"/>"#);
glyph!(TAKE_BOTH, "take-both", r#"<path d="M2.5 4.5 6.5 8l-4 3.5"/><path d="M13.5 4.5 9.5 8l4 3.5"/>"#);
glyph!(RESOLVED, "resolved", r#"<path d="M3 8.5 6.5 12 13 4.5"/>"#);
glyph!(SKIP, "skip", r#"<path d="M3.5 3.5 9.5 8l-6 4.5z"/><path d="M12.5 3.5v9"/>"#);
glyph!(ABORT, "abort", r#"<circle cx="8" cy="8" r="5.5"/><path d="M6 6l4 4M10 6l-4 4"/>"#);
glyph!(FOLDER, "folder", r#"<path d="M2.5 4.5v8h11v-6.5h-6l-1.5-1.5z"/>"#);
glyph!(CHECKOUT, "checkout", r#"<path d="M2.5 8h7"/><path d="M7 5.5 9.5 8 7 10.5"/><path d="M9.5 2.5h4v11h-4"/>"#);
glyph!(CHERRY_PICK, "cherry-pick", r#"<circle cx="5" cy="11.5" r="2"/><circle cx="11" cy="11.5" r="2"/><path d="M5 9.5C5 6 7 3.5 10 2.5"/><path d="M11 9.5c0-2.5-.5-5-1-7"/>"#);
glyph!(REVERT, "revert", r#"<path d="M5 6.5h5a3 3 0 0 1 0 6H6"/><path d="M7 3.5 4 6.5l3 3"/>"#);
glyph!(REBASE, "rebase", r#"<circle cx="4.5" cy="3.5" r="1.5"/><circle cx="4.5" cy="12.5" r="1.5"/><circle cx="11.5" cy="8" r="1.5"/><path d="M4.5 5v6"/><path d="M6 3.5h1.5a4 4 0 0 1 4 3"/>"#);
glyph!(MERGE, "merge", r#"<circle cx="4.5" cy="3.5" r="1.5"/><circle cx="4.5" cy="12.5" r="1.5"/><circle cx="11.5" cy="8" r="1.5"/><path d="M4.5 5v6"/><path d="M4.5 5c0 2.5 2.5 3 5.5 3"/>"#);
glyph!(TRASH, "trash", r#"<path d="M3 4.5h10"/><path d="M6.5 4.5V3h3v1.5"/><path d="M4.5 4.5l.7 9h5.6l.7-9"/>"#);
glyph!(RENAME, "rename", r#"<path d="M10.5 2.5l3 3L6 13H3v-3z"/>"#);
glyph!(COMPARE, "compare", r#"<path d="M3 5.5h9"/><path d="M9.5 3 12 5.5 9.5 8"/><path d="M13 10.5H4"/><path d="M6.5 8 4 10.5 6.5 13"/>"#);
glyph!(LINK, "link", r#"<path d="M7 9a2.5 2.5 0 0 0 3.5 0l2-2A2.5 2.5 0 0 0 9 3.5l-.7.7"/><path d="M9 7a2.5 2.5 0 0 0-3.5 0l-2 2A2.5 2.5 0 0 0 7 12.5l.7-.7"/>"#);
glyph!(BLAME, "blame", r#"<path d="M2.5 4h2"/><path d="M6.5 4h7"/><path d="M2.5 8h2"/><path d="M6.5 8h7"/><path d="M2.5 12h2"/><path d="M6.5 12h5"/>"#);
glyph!(LIST, "list", r#"<path d="M5.5 4h8"/><path d="M5.5 8h8"/><path d="M5.5 12h8"/><path d="M2.5 4h.01"/><path d="M2.5 8h.01"/><path d="M2.5 12h.01"/>"#);
glyph!(TREE, "tree", r#"<path d="M2.5 3.5h5"/><path d="M4 3.5v8.5h3.5"/><path d="M4 8h3.5"/><path d="M9.5 8h4"/><path d="M9.5 12h4"/><path d="M9.5 3.5h4"/>"#);
