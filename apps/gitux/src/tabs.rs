//! Repository tabs, as Fork has them: each open repository is a tab in the title bar, and
//! switching tabs swaps in that repository's whole state, as it was left. Only the active tab
//! is watched; a tab coming back rereads its repository. The open tabs and the active one are
//! saved to `$XDG_CONFIG_HOME/gitux/tabs` and reopened at the next start.

use std::path::{Path, PathBuf};

use rune::{El, el, row, text};
use rune_kit::{Kit, Popover};

use crate::{State, icons, repos, style};

/// The tab row's height: the window's title bar.
pub const TAB_H: f32 = 34.0;
const TAB_ROW_H: f32 = 24.0;

/// One open repository. The active tab's state is the app's `State` itself, so its `parked`
/// is empty; a background tab keeps its state here once it has been shown.
#[derive(Default)]
pub(crate) struct Tab {
    pub(crate) root: PathBuf,
    pub(crate) parked: Option<Box<State>>,
}

impl Tab {
    pub(crate) fn new(root: &Path) -> Tab {
        Tab { root: root.to_path_buf(), parked: None }
    }

    /// The folder's name, or `repo · worktree` for a linked worktree.
    fn name(&self) -> String {
        gitux_git::display_name(&self.root)
    }
}

/// `$XDG_CONFIG_HOME/gitux/tabs`, or `~/.config/gitux/tabs`.
pub fn path() -> Option<PathBuf> {
    repos::path().and_then(|p| p.parent().map(|d| d.join("tabs")))
}

/// The saved tabs and which was active: `active=N`, then one repository root per line.
pub fn load(path: &Path) -> (Vec<PathBuf>, usize) {
    let Ok(body) = std::fs::read_to_string(path) else { return (Vec::new(), 0) };
    let mut active = 0;
    let mut roots = Vec::new();
    for line in body.lines().filter(|l| !l.trim().is_empty()) {
        match line.strip_prefix("active=") {
            Some(n) => active = n.parse().unwrap_or(0),
            None => roots.push(PathBuf::from(line)),
        }
    }
    let active = active.min(roots.len().saturating_sub(1));
    (roots, active)
}

fn to_text(roots: &[PathBuf], active: usize) -> String {
    let mut out = format!("active={active}\n");
    for r in roots {
        out.push_str(&format!("{}\n", r.display()));
    }
    out
}

impl State {
    fn root(&self) -> Option<PathBuf> {
        self.repo.as_ref().map(|r| r.root().to_path_buf())
    }

    /// Moves what belongs to the window rather than to one repository from `from` to `self`.
    fn take_window(&mut self, from: &mut State) {
        self.tabs = std::mem::take(&mut from.tabs);
        self.active_tab = from.active_tab;
        self.tabs_path = from.tabs_path.take();
        self.recent = std::mem::take(&mut from.recent);
        self.recent_path = from.recent_path.take();
        self.waker = from.waker.take();
        self.widths = from.widths.clone();
        self.folded = from.folded.clone();
        self.revealed_tab = from.revealed_tab;
        self.settings = std::mem::take(&mut from.settings);
        self.settings_path = from.settings_path.take();
        self.prefs = from.prefs.take();
        self.prefs_section = from.prefs_section;
    }

    /// Makes `next` the visible repository, parking the current one in tab `park` (when it
    /// still exists), then watches and rereads `next`.
    fn show(&mut self, mut next: State, park: Option<usize>) {
        next.take_window(self);
        let mut old = std::mem::replace(self, next);
        // A parked tab isn't watched; its watcher and events go with it.
        old.watcher = None;
        old.watch_setup = None;
        old.events = None;
        old.branch_picker = None;
        old.tab_menu = false;
        old.refs_ui.popover = None;
        old.refs_ui.renaming = None;
        old.commit_form = None;
        old.new_branch = None;
        old.stash_message = None;
        old.diff_context_menu = false;
        old.actions_menu = false;
        old.ignore = None;
        old.file_view.menu = None;
        if let Some(t) = park.and_then(|i| self.tabs.get_mut(i)) {
            t.parked = Some(Box::new(old));
        }
        if let Some(w) = self.waker.clone() {
            self.watch(w);
        }
        self.refresh();
        self.save_tabs();
        // A repository opening (rather than a tab coming back) fetches when the settings say.
        if self.last_fetch.is_none() {
            self.seed_from_settings();
            if self.settings.git.fetch_on_open {
                self.fetch_in_background();
            } else {
                self.last_fetch = Some(std::time::Instant::now());
            }
        }
    }

    /// Switches to tab `i`, restoring it as it was left, or loading it the first time.
    pub(crate) fn switch_tab(&mut self, i: usize) {
        if i == self.active_tab || i >= self.tabs.len() {
            return;
        }
        let next = match self.tabs[i].parked.take() {
            Some(s) => *s,
            None => match Self::try_load(&self.tabs[i].root) {
                Ok(s) => s,
                Err(e) => {
                    self.notice = Some(e.to_string());
                    return;
                }
            },
        };
        let park = self.active_tab;
        self.active_tab = i;
        self.show(next, Some(park));
    }

    /// Opens a worktree from the sidebar in its tab, on Local Changes: a worktree is opened to
    /// work in.
    pub(crate) fn open_worktree(&mut self, path: &Path) {
        let before = self.repo.as_ref().map(|r| r.root().to_path_buf());
        self.open_repo(path);
        if self.repo.as_ref().map(|r| r.root().to_path_buf()) != before {
            self.set_page(crate::Page::Changes);
        }
    }

    /// Opens the repository at `path`: switches to its tab if it has one, otherwise opens it
    /// in a new tab after the current one (or in place of an empty window). A path that isn't
    /// in a repository leaves everything as it is and says why.
    pub(crate) fn open_repo(&mut self, path: &Path) {
        self.tab_menu = false;
        let next = match Self::try_load(path) {
            Ok(s) => s,
            Err(e) => {
                self.notice = Some(e.to_string());
                return;
            }
        };
        let Some(root) = next.root() else { return };
        if let Some(i) = self.tabs.iter().position(|t| t.root == root) {
            self.switch_tab(i);
            return;
        }
        if self.repo.is_none() || self.tabs.is_empty() {
            // An empty window (or the first repository) takes the repository in place.
            if self.tabs.is_empty() {
                self.tabs.push(Tab::new(&root));
                self.active_tab = 0;
            } else {
                self.tabs[self.active_tab] = Tab::new(&root);
            }
            self.show(next, None);
        } else {
            let park = self.active_tab;
            self.active_tab += 1;
            self.tabs.insert(self.active_tab, Tab::new(&root));
            self.show(next, Some(park));
        }
        self.remember_repo();
    }

    /// Closes tab `i`. Closing the active tab shows its neighbour; closing the last one
    /// leaves an empty window that asks for a repository.
    pub(crate) fn close_tab(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        if i != self.active_tab {
            self.tabs.remove(i);
            if i < self.active_tab {
                self.active_tab -= 1;
            }
            self.save_tabs();
            return;
        }
        self.tabs.remove(i);
        if self.tabs.is_empty() {
            let empty = State {
                name: "No repository".into(),
                ..State::default()
            };
            self.active_tab = 0;
            self.show(empty, None);
            return;
        }
        let j = i.min(self.tabs.len() - 1);
        let next = match self.tabs[j].parked.take() {
            Some(s) => *s,
            None => Self::try_load(&self.tabs[j].root).unwrap_or_else(|e| State {
                name: self.tabs[j].name(),
                error: Some(e.to_string()),
                ..State::default()
            }),
        };
        self.active_tab = j;
        self.show(next, None);
    }

    /// Writes the open tabs and the active one to the tabs file (none in tests).
    pub(crate) fn save_tabs(&mut self) {
        let Some(file) = &self.tabs_path else { return };
        let roots: Vec<PathBuf> = self.tabs.iter().map(|t| t.root.clone()).collect();
        let saved = file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(file, to_text(&roots, self.active_tab)));
        if let Err(e) = saved {
            self.notice = Some(format!("Couldn't save the open tabs to {}: {e}", file.display()));
        }
    }

    /// Makes the repository this window shows a tab and the active one: its saved tab if it
    /// has one, otherwise a new tab after the active one.
    pub(crate) fn adopt_current_tab(&mut self) {
        let Some(root) = self.root() else { return };
        match self.tabs.iter().position(|t| t.root == root) {
            Some(i) => self.active_tab = i,
            None => {
                self.active_tab = if self.tabs.is_empty() { 0 } else { (self.active_tab + 1).min(self.tabs.len()) };
                self.tabs.insert(self.active_tab, Tab::new(&root));
            }
        }
        self.save_tabs();
    }
}

/// Tab commands for the palette and their shortcuts.
pub const COMMANDS: &[crate::palette::Command] = &[
    crate::palette::Command { id: "tab.new", title: "Open repository in a new tab…", keys: Some("mod+t"), run: |s, _| s.tab_menu = true },
    crate::palette::Command { id: "tab.close", title: "Close tab", keys: Some("mod+w"), run: |s, _| s.close_tab(s.active_tab) },
    crate::palette::Command { id: "tab.next", title: "Next tab", keys: Some("ctrl+tab"), run: |s, _| s.cycle_tab(1) },
    crate::palette::Command { id: "tab.previous", title: "Previous tab", keys: Some("ctrl+shift+tab"), run: |s, _| s.cycle_tab(-1) },
];

impl State {
    /// Switches `delta` tabs along, wrapping around.
    pub(crate) fn cycle_tab(&mut self, delta: isize) {
        let n = self.tabs.len() as isize;
        if n > 1 {
            self.switch_tab((self.active_tab as isize + delta).rem_euclid(n) as usize);
        }
    }
}


/// What a tab shows of its repository: the branch and whether anything is uncommitted. The
/// active tab reads the window; a parked one its saved state; one never opened, nothing.
fn summary(s: &State, i: usize, t: &Tab) -> (Option<String>, bool) {
    let st = if i == s.active_tab { Some(s) } else { t.parked.as_deref() };
    match st {
        Some(st) if st.repo.is_some() => (st.head.clone(), !st.status.is_clean()),
        _ => (None, false),
    }
}

/// The narrowest a tab gets: tabs share the row equally down to this, then the row scrolls.
const TAB_MIN_W: f32 = 120.0;

fn tab(s: &State, i: usize, t: &Tab) -> El {
    let on = i == s.active_tab;
    let (_, dirty) = summary(s, i, t);
    let close = el()
        .key(format!("tab-close:{i}"))
        .size(16.0, 16.0)
        .radius(3.0)
        .center()
        .hover(style::line())
        .label("Close tab")
        .help("Close tab (Ctrl+W)")
        .on_press(move |s: &mut State| s.close_tab(i))
        .child(rune::icon(&icons::CLOSE, 12.0).color(style::dim()));
    // One fixed slot at the end, the same in every state so nothing moves: a dot when the
    // repository has uncommitted changes, the close button under the pointer.
    let dot = el().size(6.0, 6.0).radius(3.0).fill(if dirty { style::dim() } else { rune::Color::TRANSPARENT });
    let end = el()
        .size(16.0, 16.0)
        .child(el().absolute(0.0, 0.0).size(16.0, 16.0).center().child(dot).group_opacity(1.0, 0.0))
        .child(close.absolute(0.0, 0.0).group_opacity(0.0, 1.0));
    // A linked worktree shows its own name, which is what tells its tabs apart, marked with a
    // branch where a plain repository's tab has an empty slot; the repository is in the help.
    let full = t.name();
    let (repo, label) = match full.split_once(" · ") {
        Some((repo, leaf)) => (Some(repo.to_string()), leaf.to_string()),
        None => (None, full.clone()),
    };
    let lead = match &repo {
        Some(_) => el().size(16.0, 16.0).center().child(rune::icon(&icons::BRANCH, 12.0).color(style::faint())),
        None => el().size(16.0, 16.0),
    };
    let help = match &repo {
        Some(r) => format!("{label}, a worktree of {r}\n{}", t.root.display()),
        None => t.root.display().to_string(),
    };
    let words = text(label)
        .font(style::BODY)
        .color(if on { style::text() } else { style::dim() })
        // Cut in the middle: names that share a start still differ at the end.
        .truncate_middle()
        .align(rune::Align::Center)
        .grow(1.0)
        .min_w(0.0);
    // A tab's box: square, flush with the window's top, the same size whether or not it is
    // the active one. Only the fill, ink and top rule change.
    let rule = el().absolute(0.0, 0.0).w_full().h(1.5);
    let tab = row()
        .key(format!("tab:{i}"))
        .h(TAB_ROW_H)
        // Every tab starts from nothing and takes an equal share, never under the minimum.
        .w(0.0)
        .grow(1.0)
        .min_w(TAB_MIN_W)
        .px(4.0)
        .gap(4.0)
        .items_center()
        .hover_group()
        .help(help)
        .on_middle_press(move |s: &mut State, _| s.close_tab(i))
        .child(rule.fill(if on { style::dim().alpha(0.7) } else { rune::Color::TRANSPARENT }))
        // A slot as wide as the end one, so the name centres on the whole tab.
        .child(lead)
        .child(words)
        .child(end);
    if on {
        tab.fill(style::raised())
    } else {
        tab.fill(style::panel()).hover(style::raised().alpha(0.6)).on_press(move |s: &mut State| s.switch_tab(i))
    }
}

impl State {
    /// Scrolls the tab strip to the active tab when it changed or tabs came or went, so a
    /// tab opened or switched to off the strip's end comes into view. True when it scrolled.
    pub(crate) fn reveal_tab(&mut self, tx: &mut rune::Tx) -> bool {
        let now = (self.active_tab, self.tabs.len());
        if self.tabs.is_empty() || self.revealed_tab == Some(now) {
            return false;
        }
        self.revealed_tab = Some(now);
        tx.scroll_into_view_in("tab-scroll", format!("tab:{}", self.active_tab));
        true
    }
}

/// The tab row: one tab per open repository, scrolling sideways when they don't fit, and a
/// + after them that opens another.
pub fn strip(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    // The tabs sit straight in the scroller: they share its width, and once they're at their
    // minimum they run on past its end and it scrolls.
    let tabs = s.tabs.iter().enumerate().map(|(i, t)| tab(s, i, t));
    // As wide as the tabs, down to nothing when the toolbar is short of room; the wheel turns
    // it, and its ends fade where tabs run on past them.
    let scroller = row()
        .key("tab-scroll")
        .h(TAB_ROW_H)
        .grow(1.0)
        .min_w(0.0)
        .gap(1.0)
        .items_end()
        .scroll_x()
        .scroll_x_wheel(true)
        .scroll_edge_fade(24.0)
        .scroll_margin(24.0);
    let scroller = tabs.fold(scroller, El::child);
    // The + is a tab-high cell of its own at the row's end, flush with the window: the whole
    // cell is the button and lights up like a tab, and the glyph is drawn in a solid colour
    // so its crossing strokes don't double up.
    let plus = row()
        .key("tab-new")
        .w(TAB_ROW_H + 8.0)
        .h(TAB_ROW_H)
        .center()
        .fill(if s.tab_menu { style::raised() } else { style::panel() })
        .hover(style::raised().alpha(0.6))
        .help("Open a repository in a new tab")
        .on_press(|s: &mut State| s.tab_menu = !s.tab_menu)
        .child(rune::icon(&rune_kit::glyphs::PLUS, 14.0).color(if s.tab_menu { style::text() } else { style::dim() }));
    let mut pop = Popover::new("tab-popover")
        .trigger(plus)
        .open(s.tab_menu)
        .width(320.0)
        .padding(0.0)
        .arrow(false)
        .surface_fill(style::surface())
        .on_close(|s: &mut State| s.tab_menu = false);
    if s.tab_menu {
        pop = pop.child(repos::body(s));
    }
    row()
        .key("tab-strip")
        .w_full()
        .h(TAB_ROW_H)
        .gap(1.0)
        .items_end()
        .min_w(0.0)
        .child(scroller)
        .child(pop.build(k, layer))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn saved_tabs_round_trip() {
        let dir = std::env::temp_dir().join(format!("gitux-tabs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("tabs");
        let roots = vec![PathBuf::from("/a/one"), PathBuf::from("/b/two")];
        std::fs::write(&file, to_text(&roots, 1)).unwrap();
        assert_eq!(load(&file), (roots, 1));
        std::fs::write(&file, "active=9\n/a/one\n").unwrap();
        assert_eq!(load(&file).1, 0, "an out-of-range active tab clamps");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
