//! Pane sizes the user drags: the widths of the sidebar, the Local Changes file lists and a
//! commit's file list, and the height of a commit's details under the history. Each sits beside a grip in the gap after it; the widths are the window's, shared by
//! every tab, and saved in the config directory between sessions.

use std::path::{Path, PathBuf};

use rune::{Cursor, Drag, El, Phase, Tx, el};

use crate::State;
use crate::style;

/// A pane whose width is dragged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pane {
    Sidebar,
    Changes,
    Files,
    /// The commit details' height under the history.
    Detail,
    /// The staged list's height under the unstaged one.
    Staged,
    /// The commit box's height under the staged list.
    Commit,
}

impl Pane {
    const ALL: [Pane; 6] = [Pane::Sidebar, Pane::Changes, Pane::Files, Pane::Detail, Pane::Staged, Pane::Commit];

    /// Whether the grip drags up and down: it sits above the pane, so up makes it taller.
    fn vertical(self) -> bool {
        matches!(self, Pane::Detail | Pane::Staged | Pane::Commit)
    }

    fn name(self) -> &'static str {
        match self {
            Pane::Sidebar => "sidebar",
            Pane::Changes => "changes",
            Pane::Files => "files",
            Pane::Detail => "detail",
            Pane::Staged => "staged",
            Pane::Commit => "commit",
        }
    }

    fn default_width(self) -> f32 {
        match self {
            Pane::Sidebar => 220.0,
            Pane::Changes => 360.0,
            Pane::Files => 320.0,
            Pane::Detail => 380.0,
            Pane::Staged => 220.0,
            Pane::Commit => 200.0,
        }
    }

    fn range(self) -> (f32, f32) {
        match self {
            Pane::Sidebar => (160.0, 480.0),
            Pane::Changes => (240.0, 900.0),
            Pane::Files => (200.0, 800.0),
            Pane::Detail => (140.0, 1400.0),
            Pane::Staged => (60.0, 1400.0),
            // Room for the summary, three lines of description and the buttons.
            Pane::Commit => (190.0, 1000.0),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Widths {
    sidebar: f32,
    changes: f32,
    files: f32,
    detail: f32,
    staged: f32,
    commit: f32,
    /// File lists show folders as a tree rather than a flat list.
    pub(crate) tree: bool,
    /// Diffs wrap long lines.
    pub(crate) wrap: bool,
    /// Diffs ignore changes in leading and trailing whitespace.
    pub(crate) ignore_ws: bool,
    /// Unchanged lines diffs keep around each change.
    pub(crate) context: u32,
    path: Option<PathBuf>,
}

impl Default for Widths {
    fn default() -> Self {
        Widths {
            sidebar: Pane::Sidebar.default_width(),
            changes: Pane::Changes.default_width(),
            files: Pane::Files.default_width(),
            detail: Pane::Detail.default_width(),
            staged: Pane::Staged.default_width(),
            commit: Pane::Commit.default_width(),
            tree: false,
            wrap: false,
            ignore_ws: false,
            context: 3,
            path: None,
        }
    }
}

impl Widths {
    pub(crate) fn get(&self, p: Pane) -> f32 {
        match p {
            Pane::Sidebar => self.sidebar,
            Pane::Changes => self.changes,
            Pane::Files => self.files,
            Pane::Detail => self.detail,
            Pane::Staged => self.staged,
            Pane::Commit => self.commit,
        }
    }

    pub(crate) fn set(&mut self, p: Pane, w: f32) {
        let (lo, hi) = p.range();
        let w = if w.is_finite() { w.clamp(lo, hi).round() } else { p.default_width() };
        match p {
            Pane::Sidebar => self.sidebar = w,
            Pane::Changes => self.changes = w,
            Pane::Files => self.files = w,
            Pane::Detail => self.detail = w,
            Pane::Staged => self.staged = w,
            Pane::Commit => self.commit = w,
        }
    }

    /// The saved widths at `path`, or the defaults; saving goes back there.
    pub(crate) fn load(path: Option<PathBuf>) -> Widths {
        let mut w = Widths { path, ..Widths::default() };
        if let Some(body) = w.path.as_deref().and_then(|p| std::fs::read_to_string(p).ok()) {
            w.parse(&body);
        }
        w
    }

    fn parse(&mut self, body: &str) {
        for line in body.lines() {
            let Some((name, value)) = line.split_once('=') else { continue };
            match name.trim() {
                "tree" => {
                    self.tree = value.trim() == "1";
                    continue;
                }
                "wrap" => {
                    self.wrap = value.trim() == "1";
                    continue;
                }
                "ws" => {
                    self.ignore_ws = value.trim() == "1";
                    continue;
                }
                "context" => {
                    if let Ok(n) = value.trim().parse::<u32>() {
                        self.context = n.min(1000);
                    }
                    continue;
                }
                _ => {}
            }
            let Some(p) = Pane::ALL.into_iter().find(|p| p.name() == name.trim()) else { continue };
            if let Ok(v) = value.trim().parse::<f32>() {
                self.set(p, v);
            }
        }
    }

    fn to_text(&self) -> String {
        let mut out: String = Pane::ALL.iter().map(|p| format!("{}={}\n", p.name(), self.get(*p))).collect();
        out.push_str(if self.tree { "tree=1\n" } else { "tree=0\n" });
        out.push_str(&format!("wrap={}\nws={}\ncontext={}\n", u8::from(self.wrap), u8::from(self.ignore_ws), self.context));
        out
    }

    pub(crate) fn save(&self) {
        // Losing the widths only means the defaults next time; nothing to tell the user.
        if let Some(p) = &self.path {
            p.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(p, self.to_text())).ok();
        }
    }
}

/// Where the widths are saved: beside the recent repositories.
pub(crate) fn path() -> Option<PathBuf> {
    crate::repos::path().and_then(|p| p.parent().map(|d: &Path| d.join("layout")))
}

impl State {
    /// Switches every file list between flat and tree.
    pub(crate) fn toggle_tree(&mut self) {
        self.widths.tree = !self.widths.tree;
        self.widths.save();
    }
}

/// The button that switches the file lists between flat and tree.
pub(crate) fn mode_button(s: &State, k: &rune_kit::Kit, key: &str) -> El {
    let (icon, help) = if s.widths.tree { (&crate::icons::LIST, "Show as a list") } else { (&crate::icons::TREE, "Show as a tree") };
    style::icon_button(icon, help).on_press(|s: &mut State| s.toggle_tree()).build(k).key(key.to_string())
}

/// The gap beside `pane` (after it, or above the details), which drags its size; a
/// double-click puts the default back.
pub(crate) fn grip(pane: Pane) -> El {
    let e = el().key(format!("grip:{}", pane.name())).hit();
    let inline = matches!(pane, Pane::Staged | Pane::Commit);
    let e = if inline {
        // Laid over the hairline between two parts of one island rather than taking room
        // beside it, so the line stays the only edge between them.
        e.pin(Some(0.0), Some(-3.0), Some(0.0), None).h(7.0).cursor(Cursor::ResizeNs)
    } else if pane.vertical() {
        e.h(style::GAP).w_full().cursor(Cursor::ResizeNs)
    } else {
        e.w(style::GAP).self_stretch().cursor(Cursor::ResizeEw)
    };
    let e = e
        .on_drag(move |s: &mut State, d: &mut Drag, _: &mut Tx| match d.phase {
            Phase::Down => d.data = s.widths.get(pane),
            Phase::Move => s.widths.set(pane, if pane.vertical() { d.data - d.dy } else { d.data + d.dx }),
            Phase::Up => s.widths.save(),
        })
        .on_double_press(move |s: &mut State| {
            s.widths.set(pane, pane.default_width());
            s.widths.save();
        });
    if inline { style::hline().child(e) } else { e }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths_round_trip_and_clamp() {
        let mut w = Widths::default();
        w.set(Pane::Sidebar, 300.4);
        w.set(Pane::Changes, 10.0);
        let mut back = Widths::default();
        back.parse(&w.to_text());
        assert_eq!(back.get(Pane::Sidebar), 300.0);
        assert_eq!(back.get(Pane::Changes), 240.0, "clamped to the narrowest");
        assert_eq!(back.get(Pane::Files), 320.0);
        assert!(!back.tree);
        w.tree = true;
        back.parse(&w.to_text());
        assert!(back.tree);
        back.parse("junk\nfiles=abc\nsidebar=NaN\n");
        assert_eq!(back.get(Pane::Files), 320.0);
        assert_eq!(back.get(Pane::Sidebar), 220.0, "a bad number falls back to the default");
    }
}
