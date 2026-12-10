//! The power-user layer: the command palette (Ctrl+Shift+P), quick open for branches, tags
//! and commits (Ctrl+P), the window's keyboard shortcuts and the sheet that lists them (`?`).
//!
//! Every command lives in a table of [`Command`]s: an id, a title, an optional shortcut (a
//! Rune chord spec such as "mod+shift+f") and a function to run. The palette lists them, the
//! window's `on_key` runs the one whose shortcut was pressed, and the help sheet lists every
//! shortcut, all from the same tables. A feature adds its own commands by declaring a
//! `pub const COMMANDS: &[Command]` in its module and appending it to [`TABLES`]; commands
//! that depend on the repository (one per branch, say) go in [`SOURCES`] instead.

use std::rc::Rc;

use gitux_git::{RemoteOp, Side};
use rune::{Chord, El, Key, KeyEvent, Mods, TextEdit, Tx, col, el, row, text, text_input};
use rune_kit::{Dialog, Kit};

use crate::style::{self, GUTTER, ICON_GAP, ROW_H};
use crate::{Page, State, icons};

/// One command: what the palette lists, the shortcut that runs it from anywhere, and what it
/// does.
pub struct Command {
    /// Stable and unique, "area.action": the palette row's key is `palette:<id>`.
    pub id: &'static str,
    /// Sentence case, as the palette lists it.
    pub title: &'static str,
    /// A Rune chord spec ("mod+shift+f", "f5", "?"); `mod` is Ctrl off macOS.
    pub keys: Option<&'static str>,
    pub run: fn(&mut State, &mut Tx),
}

/// What a dynamic command or a palette row runs.
pub type Action = Rc<dyn Fn(&mut State, &mut Tx)>;

/// A command made from the repository's state, such as "Checkout: main".
#[derive(Clone)]
pub struct Dynamic {
    pub id: String,
    pub title: String,
    pub run: Action,
}

/// gitux's own commands.
pub const BUILTIN: &[Command] = &[
    Command { id: "remote.fetch", title: "Fetch", keys: Some("mod+shift+f"), run: |s, _| s.toggle_popover(crate::refs_menu::popover_for(RemoteOp::Fetch)) },
    Command { id: "remote.pull", title: "Pull", keys: Some("mod+shift+l"), run: |s, _| s.toggle_popover(crate::refs_menu::popover_for(RemoteOp::Pull)) },
    Command { id: "remote.push", title: "Push", keys: Some("mod+shift+k"), run: |s, _| s.toggle_popover(crate::refs_menu::popover_for(RemoteOp::Push)) },
    Command { id: "branch.new", title: "New branch…", keys: Some("mod+shift+b"), run: |s, _| open_new_branch(s) },
    Command { id: "stash.save", title: "Stash changes…", keys: Some("mod+shift+s"), run: |s, _| open_stash(s) },
    Command { id: "view.changes", title: "Show local changes", keys: Some("mod+1"), run: |s, _| s.set_page(Page::Changes) },
    Command { id: "view.history", title: "Show all commits", keys: Some("mod+2"), run: |s, _| s.set_page(Page::History) },
    Command { id: "view.search", title: "Search commits", keys: Some("mod+f"), run: focus_search },
    Command { id: "view.quick-open", title: "Go to branch, tag or commit…", keys: Some("mod+p"), run: |s, _| s.palette.open(Mode::Quick) },
    Command { id: "repo.open", title: "Open repository…", keys: Some("mod+o"), run: pick_repo },
    Command { id: "repo.open-web", title: "Open repository on GitHub/GitLab", keys: None, run: |s, _| s.open_repo_on_web() },
    Command { id: "repo.refresh", title: "Refresh", keys: Some("f5"), run: |s, _| s.refresh() },
    Command { id: "changes.stage-all", title: "Stage all changes", keys: None, run: |s, _| on_changes(s, |s| s.stage_all(Side::Unstaged)) },
    Command { id: "changes.unstage-all", title: "Unstage all changes", keys: None, run: |s, _| on_changes(s, |s| s.stage_all(Side::Staged)) },
    Command { id: "changes.commit", title: "Commit staged changes", keys: None, run: |s, _| on_changes(s, State::commit) },
    Command { id: "changes.amend", title: "Toggle amend last commit", keys: None, run: |s, _| on_changes(s, State::toggle_amend) },
    Command { id: "help.shortcuts", title: "Keyboard shortcuts", keys: Some("?"), run: |s, _| s.palette.open(Mode::Shortcuts) },
    Command { id: "view.zoom-in", title: "Zoom in", keys: Some("mod+="), run: |s, _| s.zoom_by(1) },
    Command { id: "view.zoom-out", title: "Zoom out", keys: Some("mod+minus"), run: |s, _| s.zoom_by(-1) },
    Command { id: "view.zoom-reset", title: "Actual size", keys: Some("mod+0"), run: |s, _| s.zoom_by(0) },
    Command { id: "app.settings", title: "Settings…", keys: Some("mod+comma"), run: |s, _| toggle_settings(s) },
    Command { id: "repo.terminal", title: "Open in terminal", keys: None, run: |s, _| s.open_terminal() },
];

/// Every command table, in palette order. Append a feature's table here.
pub const TABLES: &[&[Command]] = &[BUILTIN, crate::tabs::COMMANDS, crate::operation::COMMANDS, crate::tools::COMMANDS, crate::bisect::COMMANDS, crate::publish::COMMANDS];

/// Commands read from the repository, after the tables. Append a feature's source here.
pub const SOURCES: &[fn(&State) -> Vec<Dynamic>] = &[checkouts];

/// The chord that opens the palette; it isn't a palette entry itself.
const PALETTE_KEYS: &str = "mod+shift+p";

/// Shortcuts that belong to a place rather than a command, for the help sheet.
const OTHER_KEYS: &[(&str, &[&str])] = &[
    ("Show all commands", &[PALETTE_KEYS]),
    ("Commit, in the commit message", &["mod+enter"]),
    ("Move through a list", &["up", "down"]),
    ("Close the topmost overlay", &["escape"]),
];

/// Every command in the tables.
pub fn commands() -> impl Iterator<Item = &'static Command> {
    TABLES.iter().flat_map(|t| t.iter())
}

/// "Checkout: <branch>" for every local branch but HEAD's.
fn checkouts(s: &State) -> Vec<Dynamic> {
    s.branches
        .iter()
        .filter(|b| !b.is_head)
        .map(|b| {
            let name = b.name.clone();
            Dynamic {
                id: format!("checkout:{name}"),
                title: format!("Checkout: {name}"),
                run: Rc::new(move |s: &mut State, _: &mut Tx| {
                    s.run(|r| r.checkout(&name));
                }),
            }
        })
        .collect()
}

fn open_new_branch(s: &mut State) {
    let mut e = TextEdit::default();
    e.focused = true;
    s.stash_message = None;
    s.commit_form = None;
    s.new_branch = Some(e);
}

fn open_stash(s: &mut State) {
    let mut e = TextEdit::default();
    e.focused = true;
    s.new_branch = None;
    s.commit_form = None;
    s.stash_message = Some(e);
}

fn focus_search(s: &mut State, tx: &mut Tx) {
    s.set_page(Page::History);
    s.search.focused = true;
    tx.focus("search", true);
}

/// Shows the Local Changes page, then runs `f` there.
fn on_changes(s: &mut State, f: fn(&mut State)) {
    s.set_page(Page::Changes);
    f(s);
}

/// Opens the Settings dialog, or closes it when it is open.
fn toggle_settings(s: &mut State) {
    if s.prefs.is_some() {
        s.close_settings();
    } else {
        s.open_settings(None);
    }
}

/// The system folder picker, starting in the settings' repositories folder; the folder picked
/// opens as the repository.
pub(crate) fn pick_repo(s: &mut State, tx: &mut Tx) {
    tx.open_folder(s.repo_picker_options(), |s: &mut State, picked, _| match picked {
        Ok(Some(dir)) => s.open_repo(&dir),
        Ok(None) => {}
        Err(e) => s.notice = Some(format!("Couldn't open the folder picker: {}", e.0)),
    });
}

/// What the overlay shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Every command, filtered by the query.
    Commands,
    /// Branches, tags and commits, filtered by the query.
    Quick,
    /// The keyboard shortcuts.
    Shortcuts,
}

/// The palette's state in `State::palette`.
#[derive(Default)]
pub struct Palette {
    /// What's open, if anything.
    pub mode: Option<Mode>,
    pub query: TextEdit,
    /// The highlighted row, for the query it was moved under; a new query starts at the top.
    cursor: usize,
    cursor_query: String,
}

impl Palette {
    pub fn open(&mut self, mode: Mode) {
        *self = Palette { mode: Some(mode), ..Palette::default() };
        self.query.focused = true;
    }

    pub fn close(&mut self) {
        *self = Palette::default();
    }

    fn cursor(&self) -> usize {
        if self.cursor_query == self.query.text { self.cursor } else { 0 }
    }
}

/// A row the palette offers.
#[derive(Clone)]
struct Item {
    key: String,
    title: String,
    /// The shortcut, or a short hash, on the right.
    hint: Option<String>,
    icon: Option<&'static rune::Icon>,
    run: Action,
}

/// How well `query` matches `hay` as a subsequence, ignoring case and spaces in the query:
/// higher is better, `None` when it doesn't. Consecutive letters, word starts and an early
/// first match score higher; a longer title scores a little lower.
pub fn fuzzy(query: &str, hay: &str) -> Option<i32> {
    let q: Vec<char> = query.to_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
    if q.is_empty() {
        return Some(0);
    }
    let h: Vec<char> = hay.to_lowercase().chars().collect();
    let boundary = |i: usize| i == 0 || matches!(h[i - 1], ' ' | '/' | '-' | '_' | ':' | '.');
    let mut best = None;
    for start in (0..h.len()).filter(|&i| h[i] == q[0]) {
        let mut score = if start == 0 { 15 } else if boundary(start) { 8 } else { 0 };
        let mut at = start;
        let mut ok = true;
        for &c in &q[1..] {
            let Some(next) = (at + 1..h.len()).find(|&i| h[i] == c) else {
                ok = false;
                break;
            };
            score += if next == at + 1 { 6 } else if boundary(next) { 4 } else { -((next - at) as i32).min(5) };
            at = next;
        }
        if ok {
            score -= start as i32 / 4;
            best = Some(best.map_or(score, |b: i32| b.max(score)));
        }
    }
    best.map(|b| b - h.len() as i32 / 8)
}

/// Keeps the items that match `query`, best first; ties keep their order.
fn rank(query: &str, items: Vec<(Item, String)>) -> Vec<Item> {
    let mut scored: Vec<(i32, usize, Item)> =
        items.into_iter().enumerate().filter_map(|(n, (item, hay))| fuzzy(query, &hay).map(|sc| (sc, n, item))).collect();
    if !query.trim().is_empty() {
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    }
    scored.into_iter().map(|(_, _, i)| i).collect()
}

pub(crate) fn chord_label(spec: &str) -> String {
    Chord::parse(spec).map(|c| c.label()).unwrap_or_else(|_| spec.to_string())
}

fn command_items(s: &State) -> Vec<(Item, String)> {
    let mut out: Vec<(Item, String)> = commands()
        .map(|c| {
            let run = c.run;
            let item = Item {
                key: format!("palette:{}", c.id),
                title: c.title.to_string(),
                hint: s.settings.keys_for(c.id, c.keys).map(chord_label),
                icon: None,
                run: Rc::new(run),
            };
            (item, c.title.to_string())
        })
        .collect();
    for source in SOURCES {
        for d in source(s) {
            let item = Item { key: format!("palette:{}", d.id), title: d.title.clone(), hint: None, icon: None, run: d.run };
            out.push((item, d.title));
        }
    }
    out
}

/// How many commits quick open lists past the refs.
const QUICK_COMMITS: usize = 200;
/// The most rows either list shows.
const MAX_ROWS: usize = 60;

fn quick_items(s: &State, query: &str) -> Vec<Item> {
    let mut items: Vec<(Item, String)> = Vec::new();
    for b in &s.branches {
        let name = b.name.clone();
        let run: Action = if b.is_head {
            Rc::new(move |s: &mut State, tx: &mut Tx| s.jump_to(&name, tx))
        } else {
            Rc::new(move |s: &mut State, _: &mut Tx| {
                s.run(|r| r.checkout(&name));
            })
        };
        let hint = b.is_head.then(|| "HEAD".to_string());
        items.push((Item { key: format!("quick:branch:{}", b.name), title: b.name.clone(), hint, icon: Some(&icons::BRANCH), run }, b.name.clone()));
    }
    for (list, icon, kind) in [(&s.remotes, &icons::REMOTE, "remote"), (&s.tags, &icons::TAG, "tag")] {
        for r in list {
            let name = r.clone();
            let run = Rc::new(move |s: &mut State, tx: &mut Tx| s.jump_to(&name, tx));
            items.push((Item { key: format!("quick:{kind}:{r}"), title: r.clone(), hint: None, icon: Some(icon), run }, r.clone()));
        }
    }
    let q = query.trim().to_lowercase();
    let hex = q.len() >= 4 && q.chars().all(|c| c.is_ascii_hexdigit());
    let mut by_sha = Vec::new();
    for (i, c) in s.commits.iter().enumerate().take(QUICK_COMMITS.max(if hex { s.commits.len() } else { 0 })) {
        let run = Rc::new(move |s: &mut State, tx: &mut Tx| {
            s.set_page(Page::History);
            s.select(i);
            if let Some(c) = s.commits.get(i) {
                tx.scroll_into_view(format!("commit:{}", c.id));
            }
        });
        let short: String = c.id.chars().take(7).collect();
        let item = Item { key: format!("quick:commit:{}", c.id), title: c.summary.clone(), hint: Some(short), icon: Some(&icons::HISTORY), run };
        if hex && c.id.starts_with(&q) {
            by_sha.push(item);
        } else if i < QUICK_COMMITS {
            items.push((item, c.summary.clone()));
        }
    }
    by_sha.extend(rank(query, items));
    by_sha
}

/// The rows the open palette shows, best first.
fn items(s: &State) -> Vec<Item> {
    let query = s.palette.query.text.as_str();
    let mut out = match s.palette.mode {
        Some(Mode::Commands) => rank(query, command_items(s)),
        Some(Mode::Quick) => quick_items(s, query),
        _ => Vec::new(),
    };
    out.truncate(MAX_ROWS);
    out
}

impl State {
    /// Runs the highlighted row and closes the palette.
    fn run_highlighted(&mut self, tx: &mut Tx) {
        let all = items(self);
        let Some(item) = all.get(self.palette.cursor().min(all.len().saturating_sub(1))).cloned() else { return };
        self.palette.close();
        (item.run)(self, tx);
    }

    /// Moves the highlight `delta` rows, clamped to the list.
    fn move_cursor(&mut self, delta: isize, tx: &mut Tx) {
        let all = items(self);
        let Some(last) = all.len().checked_sub(1) else { return };
        let at = self.palette.cursor().saturating_add_signed(delta).min(last);
        self.palette.cursor = at;
        self.palette.cursor_query = self.palette.query.text.clone();
        tx.scroll_into_view(all[at].key.clone());
    }

    /// Closes the topmost overlay; whether there was one.
    pub(crate) fn close_top(&mut self) -> bool {
        if self.palette.mode.is_some() {
            self.palette.close();
        } else if self.confirm.is_some() {
            self.confirm = None;
        } else if self.prefs.is_some() {
            self.close_settings();
        } else if self.ignore.is_some() {
            self.ignore = None;
        } else if self.diff_context_menu {
            self.diff_context_menu = false;
        } else if self.actions_menu {
            self.actions_menu = false;
        } else if self.refs_ui.popover.is_some() {
            self.refs_ui.popover = None;
        } else if self.refs_ui.renaming.is_some() {
            self.refs_ui.renaming = None;
        } else if self.branch_menu.is_some() || self.stash_menu.is_some() {
            self.branch_menu = None;
            self.stash_menu = None;
        } else if self.commit_menu.is_some() || self.in_progress.menu.is_some() {
            self.commit_menu = None;
            self.in_progress.menu = None;
        } else if self.branch_picker.is_some() || self.tab_menu {
            self.branch_picker = None;
            self.tab_menu = false;
        } else if self.commit_form.is_some() {
            self.commit_form = None;
        } else if self.new_branch.is_some() || self.stash_message.is_some() {
            self.new_branch = None;
            self.stash_message = None;
        } else if self.forge.close_top() {
            // A pull request's menu, then its panel.
        } else if self.commit_shown() {
            // The commit panel closes before the file view does.
            self.close_commit();
        } else if self.page == Page::Changes && self.selected_change.is_some() && !self.file_view.is_open() {
            self.selected_change = None;
            self.clear_diff();
        } else {
            return false;
        }
        true
    }
}

/// The window's key handler: keys no focused control took.
pub fn on_key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let is = |spec: &str| Chord::parse(spec).is_ok_and(|c| c.matches_tx(ev, tx));
    if is(PALETTE_KEYS) {
        if s.palette.mode == Some(Mode::Commands) {
            s.palette.close();
        } else {
            s.palette.open(Mode::Commands);
        }
        return true;
    }
    if ev.key == Key::Escape && ev.mods == Mods::default() {
        return s.close_top();
    }
    if s.confirm.is_some() {
        return false;
    }
    let Some(c) = commands().find(|c| s.settings.keys_for(c.id, c.keys).is_some_and(is)) else { return false };
    // Behind the Settings dialog only its own shortcut works.
    if s.prefs.is_some() && c.id != "app.settings" {
        return false;
    }
    if s.palette.mode.is_some() && c.id != "help.shortcuts" {
        s.palette.close();
    }
    (c.run)(s, tx);
    true
}

fn item_row(item: &Item, highlighted: bool) -> El {
    let mut r = row().key(item.key.clone()).w_full().h(ROW_H).px(GUTTER).gap(ICON_GAP).items_center();
    // Rows without an icon keep its place, so every title starts under the query's text.
    r = r.child(match item.icon {
        Some(i) => style::glyph(i, if highlighted { style::accent() } else { style::faint() }),
        None => el().w(style::ICON),
    });
    r = r.child(text(item.title.clone()).font(style::BODY).color(style::text()).truncate().grow(1.0).min_w(0.0));
    if let Some(h) = &item.hint {
        r = r.child(text(h.clone()).font(style::MONO_SMALL).color(style::faint()));
    }
    let run = item.run.clone();
    let r = r.on_press_tx(move |s: &mut State, tx: &mut Tx| {
        s.palette.close();
        run(s, tx);
    });
    if highlighted { style::selected(r) } else { r }
}

fn search(s: &State) -> El {
    let placeholder = match s.palette.mode {
        Some(Mode::Quick) => "Go to a branch, tag, commit message or hash",
        _ => "Run a command",
    };
    let field = text_input(&s.palette.query, style::BODY)
        .key("palette-query")
        .label(placeholder)
        .placeholder(placeholder, style::faint())
        .color(style::text())
        .grow(1.0)
        .on_edit(|s: &mut State| &mut s.palette.query)
        .on_key_preview(|s: &mut State, k, tx| {
            match k.key {
                Key::Up => s.move_cursor(-1, tx),
                Key::Down => s.move_cursor(1, tx),
                Key::Enter => s.run_highlighted(tx),
                Key::Escape => s.palette.close(),
                _ => return false,
            }
            true
        });
    row()
        .w_full()
        .h(style::STRIP_H + 4.0)
        .pl(GUTTER)
        .pr(GUTTER)
        .gap(ICON_GAP)
        .items_center()
        .child(style::glyph(&icons::SEARCH, style::faint()))
        .child(field)
}

fn list_view(s: &State) -> El {
    let all = items(s);
    let at = s.palette.cursor().min(all.len().saturating_sub(1));
    let mut list = col().key("palette-list").w_full().py(style::GAP);
    if all.is_empty() {
        list = list.child(row().h(ROW_H).px(GUTTER).items_center().child(text("No matches").font(style::BODY).color(style::faint())));
    }
    for (n, item) in all.iter().enumerate() {
        list = list.child(item_row(item, n == at));
    }
    col()
        .key("palette")
        .w_full()
        .child(search(s))
        .child(style::hline())
        .child(style::scrolls(col().w_full().max_h(ROW_H * 14.0 + 2.0 * style::GAP).scroll(rune::ScrollSpec { stick_bottom: false }).child(list)))
}

/// Every shortcut, from the tables and `OTHER_KEYS`.
fn shortcut_rows(s: &State) -> Vec<(String, String)> {
    let mut rows: Vec<(String, String)> = commands()
        .filter_map(|c| s.settings.keys_for(c.id, c.keys).map(|k| (c.title.trim_end_matches('…').to_string(), chord_label(k))))
        .collect();
    rows.extend(OTHER_KEYS.iter().map(|(t, keys)| (t.to_string(), keys.iter().map(|k| chord_label(k)).collect::<Vec<_>>().join(" "))));
    rows
}

fn shortcuts_view(s: &State, k: &Kit) -> El {
    let close = style::icon_button(&icons::CLOSE, "Close").on_press(|s: &mut State| s.palette.close()).build(k).key("shortcuts-close");
    let header = row()
        .w_full()
        .h(style::STRIP_H)
        .pl(GUTTER)
        .pr(style::EDGE)
        .items_center()
        .child(el().grow(1.0).child(style::label("Keyboard shortcuts")))
        .child(close);
    let mut list = col().key("shortcuts").w_full().py(style::GAP);
    for (title, keys) in shortcut_rows(s) {
        list = list.child(
            row()
                .w_full()
                .h(ROW_H)
                .px(GUTTER)
                .gap(ICON_GAP)
                .items_center()
                .child(text(title).font(style::BODY).color(style::text()).truncate().grow(1.0).min_w(0.0))
                .child(text(keys).font(style::MONO_SMALL).color(style::dim())),
        );
    }
    col().w_full().child(header).child(style::hline()).child(list)
}

/// The open palette, quick open or shortcut sheet, as a modal in `layer`.
pub fn view(s: &State, k: &Kit, layer: &mut Vec<El>) {
    let Some(mode) = s.palette.mode else { return };
    let dialog = match mode {
        Mode::Commands | Mode::Quick => Dialog::new("palette-dialog", "Command palette").header(false).child(list_view(s)),
        Mode::Shortcuts => Dialog::new("shortcuts-dialog", "Keyboard shortcuts").header(false).child(shortcuts_view(s, k)),
    };
    dialog
        .width(560.0)
        .fit()
        .body_padded(false)
        .modal(true)
        .click_outside(true)
        .open(true)
        .on_close(|s: &mut State| s.palette.close())
        .build(k, layer);
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::view;
    use rune::{Env, Runtime};
    use std::path::PathBuf;

    #[test]
    fn fuzzy_prefers_word_starts_and_runs() {
        assert!(fuzzy("psh", "Push").is_some());
        assert!(fuzzy("xyz", "Push").is_none());
        assert!(fuzzy("pu", "Pull").unwrap() > fuzzy("pu", "Stage all changes and push").unwrap_or(i32::MIN));
        assert!(fuzzy("sac", "Stage all changes").unwrap() > fuzzy("sac", "Show local changes").unwrap_or(i32::MIN));
        assert_eq!(fuzzy("", "anything"), Some(0));
    }

    #[test]
    fn every_shortcut_parses_and_none_collide() {
        let mut seen: Vec<Chord> = vec![Chord::parse(PALETTE_KEYS).unwrap()];
        for c in commands() {
            let Some(k) = c.keys else { continue };
            let chord = Chord::parse(k).unwrap_or_else(|_| panic!("{} has a bad chord {k}", c.id));
            assert!(!seen.contains(&chord), "{k} is bound twice");
            seen.push(chord);
        }
        for (_, keys) in OTHER_KEYS {
            for k in *keys {
                Chord::parse(k).unwrap();
            }
        }
        let mut ids: Vec<_> = commands().map(|c| c.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), commands().count(), "ids are unique");
    }

    /// A repository with `main` and `other`, a tag, and an edit; removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gitux-palette-{name}-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            std::fs::create_dir_all(&dir).unwrap();
            let s = Scratch(dir);
            s.git(&["init", "-q", "-b", "main"]);
            for (k, v) in [("user.name", "Tester"), ("user.email", "t@example.com"), ("commit.gpgsign", "false")] {
                s.git(&["config", k, v]);
            }
            std::fs::write(s.0.join("a.txt"), "one\n").unwrap();
            s.git(&["add", "-A"]);
            s.git(&["commit", "-q", "-m", "first"]);
            s.git(&["tag", "v1"]);
            s.git(&["commit", "-q", "--allow-empty", "-m", "Parser speedup"]);
            s.git(&["branch", "other"]);
            std::fs::write(s.0.join("a.txt"), "two\n").unwrap();
            s
        }

        fn git(&self, args: &[&str]) {
            let ok = std::process::Command::new("git").args(args).current_dir(&self.0).status().unwrap().success();
            assert!(ok, "git {args:?}");
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    fn runtime(repo: &Scratch) -> Runtime<State> {
        let env = Env { system_dark: true, scale: 2.0 };
        let mut rt = Runtime::new(State::load(repo.0.clone()), view, (1100.0, 700.0), env);
        rt.on_key = Some(on_key);
        rt.frame(0.0);
        rt
    }

    fn settle(rt: &mut Runtime<State>) {
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
    }

    fn chord(rt: &mut Runtime<State>, key: Key, shift: bool) {
        rt.key(KeyEvent { key, mods: Mods { cmd: true, ctrl: true, shift, ..Mods::default() } });
        settle(rt);
    }

    fn key(rt: &mut Runtime<State>, key: Key) {
        rt.key(KeyEvent::from(key));
        settle(rt);
    }

    fn click(rt: &mut Runtime<State>, k: &str) {
        let (x, y) = rt.find(k).unwrap_or_else(|| panic!("{k} is shown"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle(rt);
    }

    #[test]
    fn the_palette_opens_filters_and_runs_a_command() {
        let repo = Scratch::new("run");
        let mut rt = runtime(&repo);
        assert_eq!(rt.state.page, Page::History);

        chord(&mut rt, Key::Command('p'), true);
        assert_eq!(rt.state.palette.mode, Some(Mode::Commands));
        assert!(rt.find("palette-query").is_some());
        assert!(rt.find("palette:remote.fetch").is_some());
        assert!(rt.find("palette:checkout:other").is_some(), "a checkout entry per branch");

        key(&mut rt, Key::Text("local ch".into()));
        assert_eq!(rt.state.palette.query.text, "local ch", "the field has focus");
        assert!(rt.find("palette:remote.fetch").is_none(), "non-matches are hidden");
        assert_eq!(items(&rt.state)[0].key, "palette:view.changes");
        key(&mut rt, Key::Enter);
        assert_eq!(rt.state.page, Page::Changes);
        assert_eq!(rt.state.palette.mode, None, "running closes it");
        assert!(rt.find("palette-query").is_none());

        // Arrows move the highlight, and Escape closes without running anything.
        chord(&mut rt, Key::Command('p'), true);
        key(&mut rt, Key::Text("show".into()));
        let second = items(&rt.state)[1].key.clone();
        key(&mut rt, Key::Down);
        assert_eq!(rt.state.palette.cursor(), 1);
        key(&mut rt, Key::Escape);
        assert_eq!(rt.state.palette.mode, None);
        assert_eq!(rt.state.page, Page::Changes);

        // A click runs a row: check out another branch.
        chord(&mut rt, Key::Command('p'), true);
        key(&mut rt, Key::Text("checkout".into()));
        assert!(rt.find(&second).is_none());
        click(&mut rt, "palette:checkout:other");
        assert_eq!(rt.state.notice, None);
        assert_eq!(rt.state.head.as_deref(), Some("other"));
    }

    #[test]
    fn quick_open_checks_out_branches_and_selects_commits() {
        let repo = Scratch::new("quick");
        let mut rt = runtime(&repo);
        chord(&mut rt, Key::Command('p'), false);
        assert_eq!(rt.state.palette.mode, Some(Mode::Quick));
        assert!(rt.find("quick:branch:other").is_some());
        assert!(rt.find("quick:tag:v1").is_some());

        key(&mut rt, Key::Text("speedup".into()));
        let first = items(&rt.state)[0].key.clone();
        assert!(first.starts_with("quick:commit:"), "{first}");
        key(&mut rt, Key::Enter);
        let selected = rt.state.selected.map(|i| rt.state.commits[i].summary.clone());
        assert_eq!(selected.as_deref(), Some("Parser speedup"));

        // A hash prefix finds its commit.
        let id = rt.state.commits.iter().find(|c| c.summary == "first").unwrap().id.clone();
        chord(&mut rt, Key::Command('p'), false);
        key(&mut rt, Key::Text(id[..7].into()));
        assert_eq!(items(&rt.state)[0].key, format!("quick:commit:{id}"));
        key(&mut rt, Key::Escape);

        chord(&mut rt, Key::Command('p'), false);
        key(&mut rt, Key::Text("other".into()));
        assert_eq!(items(&rt.state)[0].key, "quick:branch:other");
        key(&mut rt, Key::Enter);
        assert_eq!(rt.state.head.as_deref(), Some("other"));
    }

    #[test]
    fn global_shortcuts_switch_pages_and_open_bars_without_eating_text() {
        let repo = Scratch::new("keys");
        let mut rt = runtime(&repo);

        chord(&mut rt, Key::Command('1'), false);
        assert_eq!(rt.state.page, Page::Changes);
        chord(&mut rt, Key::Command('2'), false);
        assert_eq!(rt.state.page, Page::History);

        chord(&mut rt, Key::Command('b'), true);
        assert!(rt.state.new_branch.is_some(), "Ctrl+Shift+B opens the new branch bar");
        key(&mut rt, Key::Text("x?".into()));
        assert_eq!(rt.state.new_branch.as_ref().unwrap().text, "x?", "typing ? in a field types it");
        assert_eq!(rt.state.palette.mode, None);
        chord(&mut rt, Key::Command('s'), true);
        assert!(rt.state.new_branch.is_none() && rt.state.stash_message.is_some(), "Ctrl+Shift+S swaps in the stash bar");
        key(&mut rt, Key::Text("y".into()));
        assert_eq!(rt.state.stash_message.as_ref().unwrap().text, "y", "the stash field has focus");
        key(&mut rt, Key::Escape);
        assert!(rt.state.stash_message.is_none(), "Escape closes it");

        // Ctrl+F focuses the search from the other page; typing goes into it.
        chord(&mut rt, Key::Command('1'), false);
        chord(&mut rt, Key::Command('f'), false);
        assert_eq!(rt.state.page, Page::History);
        key(&mut rt, Key::Text("parser".into()));
        assert_eq!(rt.state.search.text, "parser");

        // Shortcuts still work with a field focused, and leave its text alone.
        chord(&mut rt, Key::Command('1'), false);
        assert_eq!(rt.state.page, Page::Changes);
        assert_eq!(rt.state.search.text, "parser");

        // F5 rereads the repository.
        std::fs::write(repo.0.join("new.txt"), "x\n").unwrap();
        key(&mut rt, Key::Function(5));
        assert_eq!(rt.state.status.unstaged.len(), 2);

        // Ctrl+Enter in the commit message commits; a newline doesn't sneak in.
        rt.update(|s, _| s.stage_all(Side::Unstaged));
        click(&mut rt, "commit-message");
        key(&mut rt, Key::Text("from the keyboard".into()));
        rt.key(KeyEvent { key: Key::Enter, mods: Mods { cmd: true, ctrl: true, ..Mods::default() } });
        settle(&mut rt);
        assert_eq!(rt.state.notice, None);
        assert_eq!(rt.state.commits[0].summary, "from the keyboard");
    }

    #[test]
    fn question_mark_opens_the_shortcut_sheet_and_escape_closes_it() {
        let repo = Scratch::new("help");
        let mut rt = runtime(&repo);
        key(&mut rt, Key::Text("?".into()));
        assert_eq!(rt.state.palette.mode, Some(Mode::Shortcuts));
        assert!(rt.find("shortcuts").is_some());
        assert!(shortcut_rows(&rt.state).iter().any(|(t, k)| t == "Fetch" && k.contains('F')));
        key(&mut rt, Key::Escape);
        assert_eq!(rt.state.palette.mode, None);
        assert!(rt.find("shortcuts").is_none());

        // And from the palette.
        chord(&mut rt, Key::Command('p'), true);
        key(&mut rt, Key::Text("keyboard".into()));
        key(&mut rt, Key::Enter);
        assert_eq!(rt.state.palette.mode, Some(Mode::Shortcuts));
    }
}
