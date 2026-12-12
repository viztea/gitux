//! gitux's icons: 16-unit outline glyphs drawn in the element's colour at 16
//! points, one unit to a point. Strokes are one unit wide and every straight
//! line runs along a half unit (x = 8.5, not 8), so at 1× each fills exactly
//! one pixel column or row instead of smearing across two; shapes centre on 8.5
//! so they stay symmetric.

use rune::Icon;

macro_rules! glyph {
    ($name:ident, $id:literal, $body:literal) => {
        pub static $name: Icon = Icon {
            name: concat!("gitux-", $id),
            view: 16.0,
            body: concat!(
                r#"<g fill="none" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round">"#,
                $body,
                "</g>"
            ),
        };
    };
}

glyph!(
  FETCH,
  "fetch",
  r#"<path d="M13.5 8.5a5 5 0 1 1-1.5-3.6"/><path d="M12.5 2.5v3h-3"/>"#
);
glyph!(
  REFRESH,
  "refresh",
  r#"<path d="M13.5 7.5a5 5 0 0 0-9-2.5"/><path d="M4.5 2.5v2.5h2.5"/><path d="M2.5 8.5a5 5 0 0 0 9 2.5"/><path d="M11.5 13.5v-2.5h-2.5"/>"#
);
glyph!(
  PULL,
  "pull",
  r#"<path d="M8.5 2.5v8"/><path d="M5 7.5l3.5 3.5 3.5-3.5"/><path d="M3.5 13.5h10"/>"#
);
glyph!(
  PUSH,
  "push",
  r#"<path d="M8.5 13.5v-8"/><path d="M5 8.5l3.5-3.5 3.5 3.5"/><path d="M3.5 2.5h10"/>"#
);
glyph!(
  BRANCH,
  "branch",
  r#"<circle cx="5.5" cy="3.5" r="2"/><circle cx="5.5" cy="12.5" r="2"/><circle cx="11.5" cy="3.5" r="2"/><path d="M5.5 5.5v5"/><path d="M11.5 5.5c0 3.5-6 2-6 5"/>"#
);
glyph!(
  STASH,
  "stash",
  r#"<path d="M2.5 3.5h11v3h-11z"/><path d="M3.5 6.5v7h9v-7"/><path d="M6.5 9.5h3"/>"#
);
glyph!(
  DISCARD,
  "discard",
  r#"<path d="M3.5 6.5h6.5a3.5 3.5 0 0 1 0 7H6.5"/><path d="M6 4l-2.5 2.5L6 9"/>"#
);
glyph!(
  STAGE,
  "stage",
  r#"<path d="M8.5 4v9"/><path d="M4 8.5h9"/>"#
);
glyph!(UNSTAGE, "unstage", r#"<path d="M4 8.5h9"/>"#);
glyph!(
  STAGE_ALL,
  "stage-all",
  r#"<path d="M3.5 3.5h10v10h-10z"/><path d="M8.5 6v5"/><path d="M6 8.5h5"/>"#
);
glyph!(
  UNSTAGE_ALL,
  "unstage-all",
  r#"<path d="M3.5 3.5h10v10h-10z"/><path d="M6 8.5h5"/>"#
);
glyph!(
  SEARCH,
  "search",
  r#"<circle cx="7.5" cy="7.5" r="4.5"/><path d="M13.5 13.5l-2.8-2.8"/>"#
);
glyph!(
  CHANGES,
  "changes",
  r#"<path d="M3.5 1.5h6l4 4v9h-10z"/><path d="M8.5 7v5"/><path d="M6 9.5h5"/>"#
);
glyph!(
  HISTORY,
  "history",
  r#"<circle cx="8.5" cy="8.5" r="6"/><path d="M8.5 5.5v3h3"/>"#
);
glyph!(
  TAG,
  "tag",
  r#"<path d="M2.5 2.5h5l6 6-5 5-6-6z"/><circle cx="5.5" cy="5.5" r="1"/>"#
);
glyph!(
  REMOTE,
  "remote",
  r#"<path d="M4.5 12.5a3 3 0 0 1-.4-6 4 4 0 0 1 7.8 0 3 3 0 0 1-.4 6z"/>"#
);
glyph!(MINIMIZE, "minimize", r#"<path d="M4 8.5h8"/>"#);
glyph!(MAXIMIZE, "maximize", r#"<path d="M4.5 4.5h7v7h-7z"/>"#);
glyph!(
  RESTORE,
  "restore",
  r#"<path d="M4.5 6.5h5v5h-5z"/><path d="M6.5 6.5v-2h5v5h-2"/>"#
);
glyph!(CLOSE, "close", r#"<path d="M4.5 4.5l7 7M11.5 4.5l-7 7"/>"#);
glyph!(
  RESET,
  "reset",
  r#"<path d="M3.5 8.5a5 5 0 1 0 1.5-3.5"/><path d="M4.5 2.5v3h3"/><circle cx="8.5" cy="8.5" r="1"/>"#
);
glyph!(
  GRIP,
  "grip",
  r#"<path d="M4 5.5h8"/><path d="M4 8.5h8"/><path d="M4 11.5h8"/>"#
);
glyph!(
  FILE,
  "file",
  r#"<path d="M3.5 1.5h6l4 4v9h-10z"/><path d="M9.5 1.5v4h4"/>"#
);
glyph!(
  WARNING,
  "warning",
  r#"<path d="M8.5 2.5l6 11h-12z"/><path d="M8.5 6.5v3.5"/><path d="M8.5 12v.01"/>"#
);
glyph!(
  TAKE_OURS,
  "take-ours",
  r#"<path d="M2.5 3.5v10"/><path d="M5.5 8.5h8"/><path d="M10.5 5.5l3 3-3 3"/>"#
);
glyph!(
  TAKE_THEIRS,
  "take-theirs",
  r#"<path d="M13.5 3.5v10"/><path d="M10.5 8.5h-8"/><path d="M5.5 5.5l-3 3 3 3"/>"#
);
glyph!(
  TAKE_BOTH,
  "take-both",
  r#"<path d="M2.5 5l4 3.5-4 3.5"/><path d="M14.5 5l-4 3.5 4 3.5"/>"#
);
glyph!(
  RESOLVED,
  "resolved",
  r#"<path d="M3 8.5l3.5 3.5 6.5-7.5"/>"#
);
glyph!(
  SKIP,
  "skip",
  r#"<path d="M3.5 3.5l6 5-6 5z"/><path d="M12.5 3.5v10"/>"#
);
glyph!(
  ABORT,
  "abort",
  r#"<circle cx="8.5" cy="8.5" r="5.5"/><path d="M6.5 6.5l4 4M10.5 6.5l-4 4"/>"#
);
glyph!(FOLDER, "folder", r#"<path d="M2.5 3.5h4l2 2h5v8h-11z"/>"#);
glyph!(
  CHECKOUT,
  "checkout",
  r#"<path d="M2.5 8.5h7"/><path d="M7 6l2.5 2.5L7 11"/><path d="M9.5 2.5h4v12h-4"/>"#
);
glyph!(
  CHERRY_PICK,
  "cherry-pick",
  r#"<circle cx="5.5" cy="11.5" r="2"/><circle cx="11.5" cy="11.5" r="2"/><path d="M5.5 9.5C5.5 6 7.5 3.5 10.5 2.5"/><path d="M11.5 9.5c0-2.5-.5-5-1-7"/>"#
);
glyph!(
  REVERT,
  "revert",
  r#"<path d="M5 6.5h5a3 3 0 0 1 0 6H6.5"/><path d="M7 3.5l-3 3 3 3"/>"#
);
glyph!(
  REBASE,
  "rebase",
  r#"<circle cx="4.5" cy="3.5" r="2"/><circle cx="4.5" cy="12.5" r="2"/><circle cx="11.5" cy="12.5" r="2"/><path d="M4.5 5.5v5"/><path d="M11.5 10.5V5.5a2 2 0 0 0-2-2H8.5"/><path d="M10 2l-1.5 1.5L10 5"/>"#
);
glyph!(
  MERGE,
  "merge",
  r#"<circle cx="4.5" cy="3.5" r="2"/><circle cx="4.5" cy="12.5" r="2"/><circle cx="11.5" cy="10.5" r="2"/><path d="M4.5 5.5v5"/><path d="M4.5 5.5c0 3 2 5 5 5"/>"#
);
glyph!(
  TRASH,
  "trash",
  r#"<path d="M2.5 4.5h11"/><path d="M6.5 4.5v-2h3v2"/><path d="M4 4.5l.7 9h6.6l.7-9"/>"#
);
glyph!(RENAME, "rename", r#"<path d="M10.5 2.5l3 3L6 13H3v-3z"/>"#);
glyph!(
  LINK,
  "link",
  r#"<path d="M7 9a2.5 2.5 0 0 0 3.5 0l2-2A2.5 2.5 0 0 0 9 3.5l-.7.7"/><path d="M9 7a2.5 2.5 0 0 0-3.5 0l-2 2A2.5 2.5 0 0 0 7 12.5l.7-.7"/>"#
);
glyph!(
  BLAME,
  "blame",
  r#"<path d="M2.5 4.5h2"/><path d="M6.5 4.5h7"/><path d="M2.5 8.5h2"/><path d="M6.5 8.5h7"/><path d="M2.5 12.5h2"/><path d="M6.5 12.5h5"/>"#
);
glyph!(
  LIST,
  "list",
  r#"<path d="M5.5 4.5h8"/><path d="M5.5 8.5h8"/><path d="M5.5 12.5h8"/><path d="M2.5 4.5h.01"/><path d="M2.5 8.5h.01"/><path d="M2.5 12.5h.01"/>"#
);
glyph!(
  TREE,
  "tree",
  r#"<path d="M2.5 3.5h5"/><path d="M4.5 3.5v9h3"/><path d="M4.5 8.5h3"/><path d="M9.5 8.5h4"/><path d="M9.5 12.5h4"/><path d="M9.5 3.5h4"/>"#
);
glyph!(
  PREV_CHANGE,
  "prev-change",
  r#"<path d="M8.5 13.5v-10"/><path d="M5 7l3.5-3.5L12 7"/>"#
);
glyph!(
  NEXT_CHANGE,
  "next-change",
  r#"<path d="M8.5 3.5v10"/><path d="M5 10l3.5 3.5L12 10"/>"#
);
glyph!(
  WRAP,
  "wrap",
  r#"<path d="M2.5 4.5h11"/><path d="M2.5 8.5h9a2 2 0 0 1 0 4H8.5"/><path d="M10 11l-1.5 1.5L10 14"/><path d="M2.5 12.5h3"/>"#
);
glyph!(WHITESPACE, "whitespace", r#"<path d="M2.5 10.5v3h11v-3"/>"#);
glyph!(
  COPY,
  "copy",
  r#"<path d="M5.5 5.5h8v8h-8z"/><path d="M10.5 5.5v-3h-8v8h3"/>"#
);
glyph!(
  OPEN,
  "open",
  r#"<path d="M9.5 2.5h4v4"/><path d="M13.5 2.5l-6 6"/><path d="M11.5 9.5v4h-9v-9h4"/>"#
);
glyph!(
  UNFOLD,
  "unfold",
  r#"<path d="M2.5 8.5h12"/><path d="M8.5 1.5v4"/><path d="M6.5 3.5l2-2 2 2"/><path d="M8.5 11.5v4"/><path d="M6.5 13.5l2 2 2-2"/>"#
);
glyph!(
  UNIFIED,
  "unified",
  r#"<path d="M2.5 2.5h12v12h-12z"/><path d="M4.5 5.5h8"/><path d="M4.5 8.5h8"/><path d="M4.5 11.5h6"/>"#
);
glyph!(
  SPLIT,
  "split",
  r#"<path d="M2.5 2.5h12v12h-12z"/><path d="M8.5 2.5v12"/><path d="M4.5 5.5h2"/><path d="M4.5 8.5h2"/><path d="M10.5 5.5h2"/><path d="M10.5 8.5h2"/><path d="M10.5 11.5h2"/>"#
);
glyph!(
  MORE,
  "more",
  r#"<circle cx="4.5" cy="8.5" r=".5"/><circle cx="8.5" cy="8.5" r=".5"/><circle cx="12.5" cy="8.5" r=".5"/>"#
);
glyph!(
  IGNORE,
  "ignore",
  r#"<circle cx="8.5" cy="8.5" r="6"/><path d="M4.5 12.5l8-8"/>"#
);
glyph!(
  SETTINGS,
  "settings",
  r#"<path d="M2.5 4.5h3"/><path d="M8.5 4.5h5"/><circle cx="7" cy="4.5" r="1.5"/><path d="M2.5 8.5h7"/><path d="M12.5 8.5h1"/><circle cx="11" cy="8.5" r="1.5"/><path d="M2.5 12.5h1"/><path d="M6.5 12.5h7"/><circle cx="5" cy="12.5" r="1.5"/>"#
);
glyph!(
  APPEARANCE,
  "appearance",
  r#"<circle cx="8.5" cy="8.5" r="6"/><path d="M8.5 2.5v12"/><path d="M8.5 4.5h3.5"/><path d="M8.5 6.5h5"/><path d="M8.5 8.5h6"/><path d="M8.5 10.5h5"/><path d="M8.5 12.5h3.5"/>"#
);
glyph!(
  COMMIT,
  "commit",
  r#"<circle cx="8.5" cy="8.5" r="2.5"/><path d="M1.5 8.5h4.5"/><path d="M11 8.5h4.5"/>"#
);
glyph!(
  KEYBOARD,
  "keyboard",
  r#"<rect x="1.5" y="4.5" width="14" height="8" rx="1"/><path d="M4.5 7.5h.01"/><path d="M6.5 7.5h.01"/><path d="M8.5 7.5h.01"/><path d="M10.5 7.5h.01"/><path d="M12.5 7.5h.01"/><path d="M5.5 10.5h6"/>"#
);
glyph!(
  TERMINAL,
  "terminal",
  r#"<path d="M1.5 2.5h14v12h-14z"/><path d="M4.5 6.5l2 2-2 2"/><path d="M8.5 10.5h3.5"/>"#
);
glyph!(
  ADVANCED,
  "advanced",
  r#"<path d="M5.5 4.5l-4 4 4 4"/><path d="M11.5 4.5l4 4-4 4"/><path d="M9.5 3.5l-2 10"/>"#
);
glyph!(
  SUBMODULE,
  "submodule",
  r#"<rect x="2.5" y="2.5" width="11" height="11" rx="1.5"/><rect x="5.5" y="5.5" width="5" height="5" rx="0.5"/>"#
);
glyph!(
  BISECT,
  "bisect",
  r#"<path d="M8.5 2.5v12"/><path d="M2.5 8.5h3"/><path d="M11.5 8.5h3"/><path d="M4 6.5l2 2-2 2"/><path d="M13 6.5l-2 2 2 2"/>"#
);
glyph!(
  PATCH,
  "patch",
  r#"<path d="M3.5 1.5h6l4 4v9h-10z"/><path d="M9.5 1.5v4h4"/><path d="M6 9.5h5"/><path d="M8.5 7v5"/><path d="M6 13.5h5"/>"#
);
glyph!(
  SIGNED,
  "signed",
  r#"<path d="M8.5 1.5l5 2v4.5c0 3-2.2 5-5 6.5-2.8-1.5-5-3.5-5-6.5V3.5z"/><path d="M6 8.5l2 2 3-3.5"/>"#
);
// Forge glyphs: a pull request (its branch's lane turning into the base's), CI
// outcomes, a review's speech bubble.
glyph!(
  PULL_REQUEST,
  "pull-request",
  r#"<circle cx="4.5" cy="3.5" r="2"/><circle cx="4.5" cy="12.5" r="2"/><circle cx="11.5" cy="12.5" r="2"/><path d="M4.5 5.5v5"/><path d="M11.5 10.5v-7h-4"/><path d="M9.5 1.5l-2 2 2 2"/>"#
);
glyph!(
  CI_PASS,
  "ci-pass",
  r#"<circle cx="8.5" cy="8.5" r="6"/><path d="M5.5 8.5l2 2 4-4"/>"#
);
glyph!(
  CI_FAIL,
  "ci-fail",
  r#"<circle cx="8.5" cy="8.5" r="6"/><path d="M6.5 6.5l4 4M10.5 6.5l-4 4"/>"#
);
glyph!(
  CI_PENDING,
  "ci-pending",
  r#"<circle cx="8.5" cy="8.5" r="6"/><circle cx="8.5" cy="8.5" r="1.5"/>"#
);
glyph!(
  REVIEW,
  "review",
  r#"<path d="M2.5 3.5h12v8h-7l-3 3v-3h-2z"/>"#
);
// The logo's mark: a commit ring and its lane drawn as a g, ending in a commit
// dot.
glyph!(
  LOGO,
  "logo",
  r#"<circle cx="7.5" cy="6.5" r="3"/><path d="M10.5 3.5v7a2 2 0 0 1-2 2h-2.25"/><circle cx="5" cy="12.5" r="1.25" fill="currentColor" stroke="none"/>"#
);
glyph!(PLAY, "play", r#"<path d="M5.5 3.5v10l8-5z"/>"#);
glyph!(PAUSE, "pause", r#"<path d="M5.5 3.5v10M11.5 3.5v10"/>"#);
glyph!(
  IMAGE,
  "image",
  r#"<rect x="2.5" y="3.5" width="12" height="10" rx="1.5"/><circle cx="6" cy="7" r="1.2"/><path d="M2.5 12l3.5-3.5 3 3 2-2 3.5 3.5"/>"#
);
