//! Repository tabs, as Fork has them: each open repository is a tab in the title bar, and
//! switching tabs swaps in that repository's whole state, as it was left. Only the active tab
//! is watched; a tab coming back rereads its repository. The open tabs and the active one are
//! saved to `$XDG_CONFIG_HOME/gitux/tabs` and reopened at the next start.

use std::path::{Path, PathBuf};

use rune::{El, col, el, oklch, row, text};
use rune_kit::{Kit, Popover};

use crate::{State, icons, repos, style};

/// The tab row's height: the window's title bar.
pub const TAB_H: f32 = 34.0;
const TAB_ROW_H: f32 = 26.0;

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

    fn name(&self) -> String {
        self.root.file_name().map_or_else(|| self.root.display().to_string(), |n| n.to_string_lossy().into_owned())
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
        old.file_view.menu = None;
        if let Some(t) = park.and_then(|i| self.tabs.get_mut(i)) {
            t.parked = Some(Box::new(old));
        }
        if let Some(w) = self.waker.clone() {
            self.watch(w);
        }
        self.refresh();
        self.save_tabs();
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

    /// Opens the repository at `path`: switches to its tab if it has one, otherwise opens it
    /// in a new tab after the current one (or in place of an empty window). A path that isn't
    /// in a repository leaves everything as it is and says why.
    pub(crate) fn open_repo(&mut self, path: &Path) {
        self.tab_menu = false;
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
                error: Some("Open a repository with the + in the tab bar".into()),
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

/// A tile with the repository's initial, in a colour picked from its name, so tabs are told
/// apart at a glance.
fn tile(name: &str, on: bool) -> El {
    let hue = style::hue(name);
    let initial = name.chars().find(|c| c.is_alphanumeric()).map_or('?', |c| c.to_ascii_uppercase());
    el().size(18.0, 18.0)
        .radius(4.0)
        .center()
        .fill(oklch(0.62, 0.13, hue).alpha(if on { 0.32 } else { 0.18 }))
        .child(text(initial.to_string()).font(rune::TextStyle::new(10.5, 700.0)).color(oklch(0.86, 0.10, hue)))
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

fn tab(s: &State, i: usize, t: &Tab) -> El {
    let on = i == s.active_tab;
    let name = if on { s.name.clone() } else { t.name() };
    let (branch, dirty) = summary(s, i, t);
    let close = el()
        .key(format!("tab-close:{i}"))
        .size(18.0, 18.0)
        .radius(4.0)
        .center()
        .hover(style::line())
        .label("Close tab")
        .help("Close tab (Ctrl+W)")
        .on_press(move |s: &mut State| s.close_tab(i))
        .child(rune::icon(&icons::CLOSE, 12.0).color(style::dim()));
    // The end of the tab: the close button on the active and hovered tab; otherwise a dot when
    // the repository has uncommitted changes.
    let end = if on {
        close
    } else {
        let dot = el().size(6.0, 6.0).radius(3.0).fill(if dirty { style::dim() } else { rune::Color::TRANSPARENT });
        el().size(18.0, 18.0)
            .child(el().absolute(0.0, 0.0).size(18.0, 18.0).center().child(dot).group_opacity(1.0, 0.0))
            .child(close.absolute(0.0, 0.0).group_opacity(0.0, 1.0))
    };
    let mut words = row()
        .grow(1.0)
        .min_w(0.0)
        .gap(6.0)
        .items_center()
        .child(text(name.clone()).font(if on { style::STRONG } else { style::BODY }).color(if on { style::text() } else { style::dim() }).truncate().shrink().min_w(0.0));
    if let Some(b) = branch {
        words = words.child(text(b).font(style::MONO_SMALL).color(style::faint()).truncate().shrink().min_w(0.0).max_w(90.0));
    }
    let mut tab = row()
        .key(format!("tab:{i}"))
        .h(TAB_ROW_H)
        .w(200.0)
        .min_w(110.0)
        .shrink()
        .pl(5.0)
        .pr(4.0)
        .gap(8.0)
        .radius(6.0)
        .items_center()
        .hover_group()
        .help(t.root.display().to_string())
        .on_middle_press(move |s: &mut State, _| s.close_tab(i))
        .child(tile(&t.name(), on))
        .child(words)
        .child(end);
    if on {
        tab = tab.fill(style::panel()).border(1.0, style::line());
    } else {
        tab = tab.hover(style::panel().alpha(0.6)).on_press(move |s: &mut State| s.switch_tab(i));
    }
    tab
}

/// The tab row: one tab per open repository and a + that opens another. The row moves the
/// window; `window_controls` sit at its right end.
pub fn strip(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let mut tabs = row().key("tabs").h(TAB_H).pl(style::GAP).gap(4.0).items_center().min_w(0.0).shrink();
    for (i, t) in s.tabs.iter().enumerate() {
        // A hairline between two inactive tabs; none touches the active one.
        if i > 0 && i != s.active_tab && i - 1 != s.active_tab {
            tabs = tabs.child(el().w(1.0).h(14.0).mx(-2.0).fill(style::line()));
        }
        tabs = tabs.child(tab(s, i, t));
    }
    let plus = style::icon_button(&rune_kit::glyphs::PLUS, "Open a repository in a new tab")
        .on_press(|s: &mut State| s.tab_menu = !s.tab_menu)
        .build(k)
        .key("tab-new");
    let mut pop = Popover::new("tab-popover")
        .trigger(plus)
        .open(s.tab_menu)
        .width(320.0)
        .padding(0.0)
        .arrow(false)
        .surface_fill(style::panel())
        .on_close(|s: &mut State| s.tab_menu = false);
    if s.tab_menu {
        pop = pop.child(repos::body(s));
    }
    tabs.child(col().child(pop.build(k, layer)))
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
