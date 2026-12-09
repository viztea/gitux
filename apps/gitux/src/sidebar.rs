//! The left column: repository name and current branch, the Local Changes and All Commits
//! pages, then local branches, remote branches and tags.
//!
//! Click a ref to jump to its commit. Double-click a local branch to check it out, a remote
//! branch to check it out as a tracking branch. Right-click a local branch or a stash for its
//! menu; double-click a stash to pop it.

use crate::style::MenuGlyph;
use rune::tok;
use rune::{El, PointerPress, ScrollSpec, Tx, col, el, row, text};
use rune_kit::{Kit, MenuItem, context_menu};

use gitux_git::Stash;

use crate::confirm::Confirm;
use crate::style::{self, GUTTER, ICON, ICON_GAP, ROW_H};
use crate::icons;
use crate::{Page, State};

fn nav(s: &State, page: Page, label: &str, count: Option<usize>, t: &tok::Theme) -> El {
    let on = s.page == page;
    let key = match page {
        Page::Changes => "nav:changes",
        Page::History => "nav:history",
    };
    let icon = match page {
        Page::Changes => &icons::CHANGES,
        Page::History => &icons::HISTORY,
    };
    let mut item = row()
        .key(key)
        .w_full()
        .h(ROW_H)
        .pl(INSET)
        .pr(GUTTER)
        .gap(ICON_GAP)
        .items_center()
        .on_press(move |s: &mut State| s.set_page(page))
        .child(style::glyph(icon, if on { style::accent() } else { style::faint() }))
        .child(
            col().grow(1.0).min_w(0.0).child(
                text(label.to_string()).font(if on { style::STRONG } else { style::BODY }).color(if on { t.text } else { style::dim() }).truncate(),
            ),
        );
    if let Some(n) = count.filter(|n| *n > 0) {
        item = item.child(text(n.to_string()).font(style::MONO_SMALL).color(if on { style::dim() } else { style::faint() }));
    }
    if on {
        item = style::selected(item);
    }
    item
}

impl State {
    /// Folds or unfolds a sidebar section or branch folder.
    pub(crate) fn toggle_fold(&mut self, key: &str) {
        if !self.folded.remove(key) {
            self.folded.insert(key.to_string());
        }
    }
}

/// Where every icon and label in the sidebar starts, under the branch switcher's icon; a tree
/// row's fold chevron hangs to its left.
pub(crate) const INSET: f32 = 20.0;

/// The chevron column every tree row starts with, empty on a leaf.
const TWISTIE: f32 = 12.0;
/// How far each level of the tree steps in: a child's icon sits under its parent's name.
const STEP: f32 = style::ICON + 6.0;

fn twistie(open: Option<bool>) -> El {
    let cell = el().w(TWISTIE).h(ROW_H).center();
    match open {
        Some(open) => {
            let c = if open { &rune_kit::glyphs::CHEVRON_DOWN } else { &rune_kit::glyphs::CHEVRON_RIGHT };
            cell.child(rune::icon(c, 10.0).color(style::faint()))
        }
        None => cell,
    }
}

/// A sidebar tree row at `depth` (0 for a section's own rows): the chevron column (a chevron
/// when `open` says it folds), then `icon` in the icon column. Add the name with [`name`].
pub(crate) fn line(key: String, depth: usize, open: Option<bool>, icon: Option<El>) -> El {
    row()
        .key(key)
        .w_full()
        .h(ROW_H)
        .pl(INSET - TWISTIE - 4.0 + depth as f32 * STEP)
        .pr(GUTTER)
        .gap(4.0)
        .items_center()
        .hover(style::raised())
        .child(twistie(open))
        .child(slot(icon))
}

/// A tree row's name, filling the row and cut short at its end.
pub(crate) fn name(label: String, strong: bool) -> El {
    col().grow(1.0).min_w(0.0).ml(2.0).child(
        text(label).font(if strong { style::STRONG } else { style::BODY }).color(if strong { style::text() } else { style::dim() }).truncate(),
    )
}

/// A section's heading: a click folds it. `trailing` (an add button, say) ends the row.
/// Returns the heading and whether the section is open.
pub(crate) fn heading(s: &State, label: &str, n: usize, trailing: Option<El>) -> (El, bool) {
    let key = format!("section:{label}");
    let open = !s.folded.contains(&key);
    let k2 = key.clone();
    let mut r = row()
        .key(key)
        .w_full()
        .h(ROW_H)
        .mt(6.0)
        .pl(INSET)
        .pr(if trailing.is_some() { style::EDGE } else { GUTTER })
        .gap(ICON_GAP)
        .items_center()
        .hover_group()
        .on_press(move |s: &mut State| s.toggle_fold(&k2))
        .child(style::label(label))
        .child(style::count(n))
        // The chevron shows on hover, or while the section is folded.
        .child(if open { twistie(Some(true)).group_opacity(0.0, 1.0) } else { twistie(Some(false)) })
        .child(el().grow(1.0));
    if let Some(t) = trailing {
        r = r.child(t);
    }
    (r, open)
}

/// The icon column at the start of a ref row, so names line up under the page labels.
pub(crate) fn slot(content: Option<El>) -> El {
    let cell = el().w(ICON).h(ROW_H).center();
    match content {
        Some(c) => cell.child(c),
        None => cell,
    }
}

/// A ref's row showing `display` (a folder's branch shows its last part) at `depth`, with
/// `icon` in the icon column, or a check when it is checked out; a click jumps to its commit.
pub(crate) fn ref_row_as(key: String, target: &str, display: &str, icon: Option<&'static rune::Icon>, depth: usize, strong: bool, t: &tok::Theme) -> El {
    let target = target.to_string();
    let mark = if strong {
        Some(rune::icon(&rune_kit::glyphs::CHECK_SMALL, ICON).color(t.text))
    } else {
        icon.map(|i| style::glyph(i, style::faint()))
    };
    line(key, depth, None, mark)
        .on_press_tx(move |s: &mut State, tx: &mut Tx| s.jump_to(&target, tx))
        .child(name(display.to_string(), strong))
}

fn branch_row(s: &State, b: &gitux_git::Branch, display: &str, depth: usize, k: &Kit, t: &tok::Theme, layer: &mut Vec<El>) -> El {
    let (name, is_head) = (b.name.as_str(), b.is_head);
    if let Some((_, edit)) = s.refs_ui.renaming.as_ref().filter(|(b, _)| b == name) {
        return crate::refs_menu::rename_row(edit, depth, t);
    }
    let mut item = ref_row_as(format!("branch:{name}"), name, display, Some(&icons::BRANCH), depth, is_head, t);
    if let Some(counts) = crate::refs_menu::tracking_counts(s, name) {
        item = item.child(counts);
    }
    if !is_head {
        let n = name.to_string();
        item = item.on_double_press(move |s: &mut State| {
            s.run(|r| r.checkout(&n));
        });
    }
    let n = name.to_string();
    item = item.on_secondary_press(move |s: &mut State, at: PointerPress, _: &mut Tx| s.branch_menu = Some((n.clone(), at)));

    let point = s.branch_menu.as_ref().filter(|(b, _)| b == name).map(|(_, at)| *at);
    if point.is_none() {
        return item;
    }
    crate::refs_menu::branch_menu(s, name, is_head, item, point, k, layer)
}

fn stash_row(s: &State, stash: &Stash, k: &Kit, layer: &mut Vec<El>) -> El {
    let i = stash.index;
    let mut item = line(format!("stash:{i}"), 0, None, Some(text(format!("{i}")).font(style::MONO_SMALL).color(style::faint())))
        .on_press(move |s: &mut State| s.toggle_stash(i))
        .on_double_press(move |s: &mut State| {
            s.run(|r| r.stash_pop(i));
        })
        .on_secondary_press(move |s: &mut State, at: PointerPress, _: &mut Tx| s.stash_menu = Some((i, at)))
        .child(name(stash.message.clone(), s.shown_stash == Some(i)));
    if s.shown_stash == Some(i) {
        item = style::selected(item);
    }
    let point = s.stash_menu.filter(|(n, _)| *n == i).map(|(_, at)| at);
    if point.is_none() {
        return item;
    }
    let dropped = stash.clone();
    context_menu(format!("stash-menu:{i}"), item, point)
        .item(MenuItem::new("Apply Stash").key("menu:stash-apply").glyph(&crate::icons::STASH).on_select(move |s: &mut State| {
            s.stash_menu = None;
            s.run(|r| r.stash_apply(i));
        }))
        .item(MenuItem::new("Pop Stash").key("menu:stash-pop").glyph(&crate::icons::UNSTAGE).on_select(move |s: &mut State| {
            s.stash_menu = None;
            s.run(|r| r.stash_pop(i));
        }))
        .item(MenuItem::new("Drop Stash…").key("menu:stash-drop").danger_glyph(&crate::icons::TRASH).on_select(move |s: &mut State| {
            s.stash_menu = None;
            s.confirm = Some(Confirm::DropStash(dropped.clone()));
        }))
        .on_close(|s: &mut State| s.stash_menu = None)
        .build(k, layer)
}


/// The local branches: a name with a slash goes in a folder named for its first part, as
/// `feature/login` under `feature`. Folders come first, then loose branches, each in order.
fn branches(s: &State, mut out: El, k: &Kit, t: &tok::Theme, layer: &mut Vec<El>) -> El {
    let mut folders: Vec<&str> = s.branches.iter().filter_map(|b| b.name.split_once('/').map(|(f, _)| f)).collect();
    folders.sort_unstable();
    folders.dedup();
    for folder in folders {
        let key = format!("folder:{folder}");
        let open = !s.folded.contains(&key);
        let inside: Vec<_> = s.branches.iter().filter(|b| b.name.split_once('/').is_some_and(|(f, _)| f == folder)).collect();
        let k2 = key.clone();
        out = out.child(
            line(key, 0, Some(open), Some(style::glyph(&icons::FOLDER, style::faint())))
                .on_press(move |s: &mut State| s.toggle_fold(&k2))
                .child(name(folder.to_string(), false))
                .child(style::count(inside.len())),
        );
        for b in inside.into_iter().filter(|_| open) {
            let leaf = b.name.split_once('/').map_or(b.name.as_str(), |(_, l)| l);
            out = out.child(branch_row(s, b, leaf, 1, k, t, layer));
        }
    }
    for b in s.branches.iter().filter(|b| !b.name.contains('/')) {
        out = out.child(branch_row(s, b, &b.name, 0, k, t, layer));
    }
    out
}

pub fn view(s: &State, k: &Kit, t: &tok::Theme, layer: &mut Vec<El>) -> El {
    let shell = col().key("sidebar").w(s.widths.get(crate::layout::Pane::Sidebar)).h_full().min_h(0.0);
    if s.error.is_some() {
        return shell;
    }
    let changed = s.status.staged.len() + s.status.unstaged.len();

    let (head, open) = heading(s, "Branches", s.branches.len(), None);
    let mut refs = col().key("refs").w_full().pb(12.0).child(head);
    if open {
        refs = branches(s, refs, k, t, layer);
    }
    refs = refs.child(crate::refs_menu::remotes_section(s, k, layer));
    if !s.stashes.is_empty() {
        let (head, open) = heading(s, "Stashes", s.stashes.len(), None);
        refs = refs.child(head);
        for stash in s.stashes.iter().filter(|_| open) {
            refs = refs.child(stash_row(s, stash, k, layer));
        }
    }
    // Linked worktrees, each opening in its own tab.
    if s.worktrees.len() > 1 {
        let (head, open) = heading(s, "Worktrees", s.worktrees.len(), None);
        refs = refs.child(head);
        for w in s.worktrees.iter().filter(|_| open) {
            refs = refs.child(worktree_row(s, w));
        }
    }
    if !s.tags.is_empty() {
        let (head, open) = heading(s, "Tags", s.tags.len(), None);
        refs = refs.child(head);
        for tag in s.tags.iter().filter(|_| open) {
            refs = refs.child(crate::refs_menu::tag_row(s, tag, k, t, layer));
        }
    }

    crate::refs_menu::dialog(s, k, layer);
    shell
        .child(el().h(4.0))
        .child(nav(s, Page::Changes, "Local Changes", Some(changed), t))
        .child(nav(s, Page::History, "All Commits", None, t))
        .child(el().h(4.0))
        .child(style::hline())
        .child(col().grow(1.0).min_h(0.0).w_full().scroll(ScrollSpec { stick_bottom: false }).child(refs))
}

impl State {
    /// Shows stash `i`'s changes in the commit panel under the history, as a commit's; a
    /// second click closes them.
    pub(crate) fn toggle_stash(&mut self, i: usize) {
        if self.shown_stash == Some(i) {
            self.close_commit();
            return;
        }
        let Some(repo) = &self.repo else { return };
        let detail = repo.resolve(&format!("stash@{{{i}}}")).and_then(|id| repo.commit(&id)).map_err(|e| e.to_string());
        self.set_page(crate::Page::History);
        self.selected = None;
        self.selected_file = None;
        self.clear_diff();
        self.detail = Some(detail);
        self.shown_stash = Some(i);
    }
}

/// A working tree: its folder and branch; the one this tab shows is ticked, the others open
/// in their own tab on a click.
fn worktree_row(s: &State, w: &gitux_git::Worktree) -> El {
    let here = s.repo.as_ref().is_some_and(|r| same_dir(r.root(), &w.path));
    let folder = w.path.file_name().map_or_else(|| w.path.display().to_string(), |n| n.to_string_lossy().into_owned());
    let icon = if here {
        rune::icon(&rune_kit::glyphs::CHECK_SMALL, style::ICON).color(style::text())
    } else {
        rune::icon(&crate::icons::FOLDER, style::ICON).color(style::faint())
    };
    let path = w.path.clone();
    let mut r = line(format!("worktree:{folder}"), 0, None, Some(icon))
        .help(w.path.display().to_string())
        .child(name(folder, here));
    if let Some(b) = &w.branch {
        r = r.child(text(b.clone()).font(style::MONO_SMALL).color(style::faint()).truncate().max_w(110.0));
    }
    if !here {
        r = r.on_press(move |s: &mut State| s.open_repo(&path));
    }
    r
}

fn same_dir(a: &std::path::Path, b: &std::path::Path) -> bool {
    a == b || std::fs::canonicalize(a).ok().zip(std::fs::canonicalize(b).ok()).is_some_and(|(x, y)| x == y)
}
