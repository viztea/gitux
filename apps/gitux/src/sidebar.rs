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

/// The height of Local Changes and All Commits: roomier than the lists below.
const NAV_H: f32 = 30.0;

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
        .h(NAV_H)
        .pl(INSET - style::LIST_INSET)
        .pr(GUTTER - style::LIST_INSET)
        .radius(style::ROW_R)
        .hover(style::raised())
        .gap(ICON_GAP)
        .items_center()
        .on_press(move |s: &mut State| s.set_page(page))
        .child(style::glyph(icon, if on { style::accent() } else { style::faint() }))
        .child(
            col().grow(1.0).min_w(0.0).child(
                text(label.to_string()).font(style::BODY).color(if on { t.text } else { style::dim() }).truncate(),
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
        .pl(INSET - TWISTIE - 4.0 - style::LIST_INSET + depth as f32 * STEP)
        .pr(GUTTER)
        .gap(4.0)
        .items_center()
        .radius(style::ROW_R)
        .hover(style::raised())
        .child(twistie(open))
        .child(slot(icon))
}

/// A tree row's name, filling the row and cut short at its end.
pub(crate) fn name(label: String, strong: bool) -> El {
    col().grow(1.0).min_w(0.0).ml(2.0).child(
        text(label).font(style::BODY).color(if strong { style::text() } else { style::dim() }).truncate(),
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
        .pl(INSET - style::LIST_INSET).radius(style::ROW_R)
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
            if !s.settings.general.confirm_drop_stash {
                s.confirmed();
            }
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
    let filtering = filter(s).is_some();
    for folder in folders {
        let key = format!("folder:{folder}");
        let open = !s.folded.contains(&key) || filtering;
        let inside: Vec<_> =
            s.branches.iter().filter(|b| b.name.split_once('/').is_some_and(|(f, _)| f == folder) && shows(s, &b.name)).collect();
        if inside.is_empty() {
            continue;
        }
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
    for b in s.branches.iter().filter(|b| !b.name.contains('/') && shows(s, &b.name)) {
        out = out.child(branch_row(s, b, &b.name, 0, k, t, layer));
    }
    out
}

/// The sidebar's filter, lowercased, while something is typed in it.
pub(crate) fn filter(s: &State) -> Option<String> {
    let q = s.sidebar_filter.text.trim();
    (!q.is_empty()).then(|| q.to_lowercase())
}

/// Whether `name` passes the sidebar's filter.
pub(crate) fn shows(s: &State, name: &str) -> bool {
    filter(s).is_none_or(|q| name.to_lowercase().contains(&q))
}

/// The field over the sections that narrows them as it is typed in; Escape clears it.
fn filter_field(s: &State) -> El {
    let field = rune::text_input(&s.sidebar_filter, style::BODY)
        .key("sidebar-filter")
        .label("Filter branches, tags and more")
        .placeholder("Filter", style::faint())
        .color(style::text())
        .grow(1.0)
        .on_edit(|s: &mut State| &mut s.sidebar_filter)
        .on_key_preview(|s: &mut State, k, _| {
            if k.key == rune::Key::Escape && !s.sidebar_filter.text.is_empty() {
                s.sidebar_filter = Default::default();
                return true;
            }
            false
        });
    let mut r = style::field_box(row(), s.sidebar_filter.focused)
        .w_full()
        .h(24.0)
        .px(6.0)
        .gap(6.0)
        .items_center()
        .child(rune::icon(&icons::SEARCH, 12.0).color(style::faint()))
        .child(field);
    if !s.sidebar_filter.text.is_empty() {
        r = r.child(
            row()
                .key("sidebar-filter-clear")
                .size(16.0, 16.0)
                .center()
                .radius(3.0)
                .hover(style::raised())
                .on_press(|s: &mut State| s.sidebar_filter = Default::default())
                .child(rune::icon(&icons::CLOSE, 12.0).color(style::faint())),
        );
    }
    col().w_full().px(8.0).py(6.0).child(r)
}

/// Whether nothing at all passes the filter.
fn refs_empty(s: &State) -> bool {
    !s.branches.iter().any(|b| shows(s, &b.name))
        && !s.remotes.iter().any(|r| shows(s, r))
        && !s.stashes.iter().any(|st| shows(s, &st.message))
        && !s.tags.iter().any(|t| shows(s, t))
        && !s.submodules.iter().any(|m| shows(s, &m.path))
        && !(s.worktrees.len() > 1 && s.worktrees.iter().any(|w| shows(s, &w.path.to_string_lossy())))
}

/// A submodule: its path, and a note when it isn't at the commit the repository records. A
/// click opens it in its own tab once it is cloned.
fn submodule_row(s: &State, m: &gitux_git::Submodule) -> El {
    use gitux_git::SubmoduleState as St;
    let note = match m.state {
        St::Current => None,
        St::Moved => Some("moved"),
        St::Uninitialized => Some("not cloned"),
        St::Conflicted => Some("conflict"),
    };
    let mut r = line(format!("submodule:{}", m.path), 0, None, Some(style::glyph(&icons::SUBMODULE, style::faint())))
        .help(format!("{} at {}", m.path, &m.id[..m.id.len().min(9)]))
        .child(name(m.path.clone(), false));
    if let Some(n) = note {
        r = r.child(text(n).font(style::SMALL).color(style::faint()));
    }
    if m.state != St::Uninitialized
        && let Some(root) = s.repo.as_ref().map(|r| r.root().join(&m.path))
    {
        r = r.on_press(move |s: &mut State| s.open_repo(&root));
    }
    r
}

pub fn view(s: &State, k: &Kit, t: &tok::Theme, layer: &mut Vec<El>) -> El {
    let shell = col().key("sidebar").w(s.widths.get(crate::layout::Pane::Sidebar)).h_full().min_h(0.0);
    if s.error.is_some() {
        return shell;
    }
    let changed = s.status.staged.len() + s.status.unstaged.len();

    // While filtering, a section shows only when something in it matches, and shows open.
    let filtering = filter(s).is_some();
    let section = |label: &str, n: usize| -> Option<(El, bool)> {
        if filtering && n == 0 {
            return None;
        }
        let (head, open) = heading(s, label, n, None);
        Some((head, open || filtering))
    };
    let mut refs = col().key("refs").w_full().px(style::LIST_INSET).pb(12.0);
    let branch_hits = s.branches.iter().filter(|b| shows(s, &b.name)).count();
    if let Some((head, open)) = section("Branches", if filtering { branch_hits } else { s.branches.len() }) {
        refs = refs.child(head);
        if open {
            refs = branches(s, refs, k, t, layer);
        }
    }
    // Which sections show at all is a setting (Appearance › Sidebar).
    let shown = &s.settings.appearance.sidebar;
    if shown.remotes {
        refs = refs.child(crate::refs_menu::remotes_section(s, k, layer));
    }
    refs = refs.child(crate::forge::sidebar_section(s, k, layer));
    refs = refs.child(crate::gitlab_view::section(s, k));
    let stashes: Vec<_> = s.stashes.iter().filter(|st| shows(s, &st.message)).collect();
    if shown.stashes
        && !s.stashes.is_empty()
        && let Some((head, open)) = section("Stashes", stashes.len())
    {
        refs = refs.child(head);
        for stash in stashes.into_iter().filter(|_| open) {
            refs = refs.child(stash_row(s, stash, k, layer));
        }
    }
    // Linked worktrees, each opening in its own tab.
    let worktrees: Vec<_> = s
        .worktrees
        .iter()
        .filter(|w| shows(s, &w.path.to_string_lossy()) || w.branch.as_deref().is_some_and(|b| shows(s, b)))
        .collect();
    if shown.worktrees
        && s.worktrees.len() > 1
        && let Some((head, open)) = section("Worktrees", worktrees.len())
    {
        refs = refs.child(head);
        for w in worktrees.into_iter().filter(|_| open) {
            refs = refs.child(worktree_row(s, w));
        }
    }
    let submodules: Vec<_> = s.submodules.iter().filter(|m| shows(s, &m.path)).collect();
    if shown.submodules
        && !s.submodules.is_empty()
        && let Some((head, open)) = section("Submodules", submodules.len())
    {
        refs = refs.child(head);
        for m in submodules.into_iter().filter(|_| open) {
            refs = refs.child(crate::submodules::menu(s, m, submodule_row(s, m), k, layer));
        }
    }
    let tags: Vec<_> = s.tags.iter().filter(|t| shows(s, t)).collect();
    if shown.tags
        && !s.tags.is_empty()
        && let Some((head, open)) = section("Tags", tags.len())
    {
        refs = refs.child(head);
        for tag in tags.into_iter().filter(|_| open) {
            refs = refs.child(crate::refs_menu::tag_row(s, tag, k, t, layer));
        }
    }
    if filtering && refs_empty(s) {
        refs = refs.child(row().h(ROW_H).pl(INSET).items_center().child(text("Nothing matches").font(style::BODY).color(style::faint())));
    }

    crate::refs_menu::dialog(s, k, layer);
    shell
        .child(
            col()
                .w_full()
                .padding(style::LIST_INSET)
                .child(nav(s, Page::Changes, "Local Changes", Some(changed), t))
                .child(nav(s, Page::History, "All Commits", None, t)),
        )
        .child(style::hline())
        .child(filter_field(s))
        .child(style::scrolls(col().grow(1.0).min_h(0.0).w_full().scroll(ScrollSpec { stick_bottom: false }).child(refs)))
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
        self.open_first_change();
    }
}

/// A working tree: its folder, a dot when it has uncommitted changes, and its branch; the one
/// this tab shows is ticked, the others open in their own tab, on Local Changes, on a click.
fn worktree_row(s: &State, w: &gitux_git::Worktree) -> El {
    let here = s.repo.as_ref().is_some_and(|r| same_dir(r.root(), &w.path));
    let folder = w.path.file_name().map_or_else(|| w.path.display().to_string(), |n| n.to_string_lossy().into_owned());
    let icon = if here {
        rune::icon(&rune_kit::glyphs::CHECK_SMALL, style::ICON).color(style::text())
    } else {
        rune::icon(&crate::icons::FOLDER, style::ICON).color(style::faint())
    };
    let path = w.path.clone();
    let dirty = if here { !s.status.is_clean() } else { w.dirty };
    let help = if dirty { format!("{}\nUncommitted changes", w.path.display()) } else { w.path.display().to_string() };
    let mut r = line(format!("worktree:{folder}"), 0, None, Some(icon)).help(help).child(name(folder.clone(), here));
    if dirty {
        r = r.child(el().key(format!("worktree-dirty:{folder}")).size(6.0, 6.0).radius(3.0).fill(style::dim()));
    }
    if let Some(b) = &w.branch {
        r = r.child(text(b.clone()).font(style::MONO_SMALL).color(style::faint()).truncate().max_w(110.0));
    }
    if !here {
        r = r.on_press(move |s: &mut State| s.open_worktree(&path));
    }
    r
}

fn same_dir(a: &std::path::Path, b: &std::path::Path) -> bool {
    a == b || std::fs::canonicalize(a).ok().zip(std::fs::canonicalize(b).ok()).is_some_and(|(x, y)| x == y)
}
