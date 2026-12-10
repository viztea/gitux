//! The history's commit menu: right-click a commit row to check it out detached, branch or tag
//! it, cherry-pick or revert it, reset the current branch to it, or copy its SHA or message.
//!
//! Branch, tag and reset open a bar over the history, laid out like the toolbar's New Branch
//! bar: a name field (and a message field for a tag, or a soft / mixed / hard chooser for a
//! reset), the action, and a close button. Checking out over local changes and hard resets ask
//! first.

use crate::style::MenuGlyph;
use gitux_git::{CommitSummary, ResetMode};
use rune::tok;
use rune::{El, Key, PointerPress, TextEdit, Tx, el, row, text, text_input};
use rune_kit::{Button, ButtonVariant, Checkbox, Kit, MenuItem, SegmentedControl, context_menu};

use crate::confirm::Confirm;
use crate::style::{self, GUTTER, ICON_GAP};
use crate::{State, icons};

/// The commit whose menu is open, and where it was opened.
pub type Open = (String, PointerPress);

/// What the bar over the history is doing to a commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FormKind {
    #[default]
    Branch,
    Tag,
    Reset,
}

/// The bar over the history while it is open: which commit it acts on and its fields.
#[derive(Debug, Clone, Default)]
pub struct Form {
    pub id: String,
    pub kind: FormKind,
    /// The new branch's or tag's name.
    pub name: TextEdit,
    /// The tag's message; with any text, the tag is annotated.
    pub message: TextEdit,
    /// Whether a new branch is checked out.
    pub checkout: bool,
    pub mode: ResetMode,
}

impl Form {
    fn new(id: &str, kind: FormKind) -> Form {
        let mut name = TextEdit::default();
        name.focused = kind != FormKind::Reset;
        Form { id: id.to_string(), kind, name, checkout: true, ..Form::default() }
    }
}

/// A commit-menu action waiting in the confirmation dialog.
#[derive(Debug, Clone)]
pub enum Pending {
    /// Check out this commit, detached, over local changes.
    Checkout(String),
    /// Hard-reset the current branch to this commit.
    ResetHard(String),
    /// Take these commits out of the current branch.
    Drop(Vec<String>),
}

fn short(id: &str) -> &str {
    &id[..id.len().min(7)]
}

impl Pending {
    pub fn title(&self, s: &State) -> String {
        match self {
            Pending::Checkout(id) => format!("Check out {} with local changes?", short(id)),
            Pending::ResetHard(id) => format!("Hard reset {} to {}?", s.head_name(), short(id)),
            Pending::Drop(ids) if ids.len() == 1 => format!("Drop {} from {}?", short(&ids[0]), s.head_name()),
            Pending::Drop(ids) => format!("Drop {} commits from {}?", ids.len(), s.head_name()),
        }
    }

    pub fn description(&self) -> String {
        match self {
            Pending::Checkout(_) => "HEAD will be detached. Local changes come along; git refuses, changing nothing, if the checkout would overwrite them.".into(),
            Pending::ResetHard(_) => "Commits after it leave the branch, and every staged and unstaged change is lost. This cannot be undone.".into(),
            Pending::Drop(_) => "Their changes leave the branch and later commits are rebased without them; a conflict stops the rebase for the merge view. The old commits stay in the reflog.".into(),
        }
    }

    pub fn button(&self) -> &'static str {
        match self {
            Pending::Checkout(_) => "Check Out",
            Pending::ResetHard(_) => "Reset",
            Pending::Drop(_) => "Drop",
        }
    }
}

impl State {
    /// The current branch's name, or `HEAD` when detached.
    pub(crate) fn head_name(&self) -> String {
        self.head.clone().unwrap_or_else(|| "HEAD".into())
    }

    /// Whether tracked files have changes, staged or not. Untracked files never block a checkout
    /// or get lost to a reset, so they don't count.
    fn has_local_changes(&self) -> bool {
        !self.status.staged.is_empty()
            || self.status.unstaged.iter().any(|f| f.kind != gitux_git::ChangeKind::Added)
    }

    /// Checks out commit `id` detached, asking first when there are local changes.
    pub(crate) fn checkout_commit(&mut self, id: &str) {
        self.commit_menu = None;
        if self.has_local_changes() {
            self.confirm = Some(Confirm::Commit(Pending::Checkout(id.to_string())));
            return;
        }
        self.run(|r| r.checkout_detached(id));
    }

    /// Opens the bar over the history to branch, tag or reset at commit `id`.
    pub(crate) fn open_form(&mut self, id: &str, kind: FormKind) {
        self.commit_menu = None;
        self.new_branch = None;
        self.stash_message = None;
        self.commit_form = Some(Form::new(id, kind));
    }

    /// Runs what the open bar asks for, closing it when that works.
    pub(crate) fn submit_form(&mut self) {
        let Some(f) = self.commit_form.clone() else { return };
        let name = f.name.text.trim().to_string();
        let ok = match f.kind {
            FormKind::Branch | FormKind::Tag if name.is_empty() => {
                let what = if f.kind == FormKind::Branch { "branch" } else { "tag" };
                self.notice = Some(format!("Name the {what} first."));
                return;
            }
            FormKind::Branch => self.run(|r| r.create_branch_at(&name, &f.id, f.checkout)),
            FormKind::Tag => self.run(|r| r.create_tag(&name, &f.id, &f.message.text)),
            FormKind::Reset if f.mode == ResetMode::Hard => {
                self.commit_form = None;
                self.confirm = Some(Confirm::Commit(Pending::ResetHard(f.id)));
                return;
            }
            FormKind::Reset => self.run(|r| r.reset_to(&f.id, f.mode)),
        };
        if ok {
            self.commit_form = None;
        }
    }

    /// Runs a commit-menu action the user confirmed.
    pub(crate) fn commit_confirmed(&mut self, p: Pending) {
        match p {
            Pending::Checkout(id) => self.run(|r| r.checkout_detached(&id)),
            Pending::ResetHard(id) => self.run(|r| r.reset_to(&id, ResetMode::Hard)),
            Pending::Drop(ids) => {
                self.drop_confirmed(&ids);
                true
            }
        };
    }

    fn copy_message(&mut self, id: &str, tx: &mut Tx) {
        self.commit_menu = None;
        let Some(repo) = &self.repo else { return };
        match repo.commit_message(id) {
            Ok(m) => tx.copy(m),
            Err(e) => self.notice = Some(e.to_string()),
        }
    }
}

/// `item`, made to open commit `id`'s menu on a right click.
pub fn trigger(id: &str, item: El) -> El {
    let id = id.to_string();
    item.on_secondary_press(move |s: &mut State, at: PointerPress, _: &mut Tx| {
        s.commit_menu = Some((id.clone(), at));
    })
}

/// Commit `c`'s menu when it is open, around `item`: its row, or an empty stand-in for a row a
/// virtual list builds without the overlay layer.
pub fn menu(s: &State, c: &CommitSummary, item: El, k: &Kit, layer: &mut Vec<El>) -> El {
    let point = s.commit_menu.as_ref().filter(|(m, _)| *m == c.id).map(|(_, at)| *at);
    if point.is_none() {
        return item;
    }
    let sid = short(&c.id).to_string();
    let head = s.head_name();
    // Picking HEAD's own commit onto it does nothing.
    let is_head = c.labels.iter().any(|l| l.kind == gitux_git::LabelKind::Branch { head: true });
    let (a, b, d) = (c.id.clone(), c.id.clone(), c.id.clone());
    let (g, h, i, j) = (c.id.clone(), c.id.clone(), c.id.clone(), c.id.clone());
    let rebase_base = c.id.clone();
    let web = crate::forge::web_item(s, gitux_forge_github::WebTarget::Commit(&c.id), "menu:commit-open-web");
    let menu = context_menu(format!("commit-menu:{}", c.id), item, point)
        .item(
            MenuItem::new(format!("Check out {sid} (detached)"))
                .key("menu:commit-checkout").glyph(&crate::icons::CHECKOUT)
                .on_select(move |s: &mut State| s.checkout_commit(&a)),
        )
        .separator()
        .item(MenuItem::new("Create branch here…").key("menu:commit-branch").glyph(&crate::icons::BRANCH).on_select(move |s: &mut State| {
            s.open_form(&b, FormKind::Branch)
        }))
        .item(MenuItem::new("Create tag here…").key("menu:commit-tag").glyph(&crate::icons::TAG).on_select(move |s: &mut State| {
            s.open_form(&d, FormKind::Tag)
        }))
        .separator()
        .item(crate::picks::cherry_pick_item(s, c))
        .item(crate::picks::revert_item(s, c))
        .separator();
    let menu = crate::rewrite::menu_items(s, c).into_iter().fold(menu, |m, i| m.item(i));
    let menu = menu
        .separator()
        .item(
            MenuItem::new(format!("Interactive rebase {head} onto {sid}…"))
                .key("menu:commit-rebase").glyph(&crate::icons::REBASE)
                .disabled(is_head)
                .on_select(move |s: &mut State| {
                    s.commit_menu = None;
                    s.rebase_from(&rebase_base);
                }),
        )
        .item(
            MenuItem::new(format!("Reset {head} to here…"))
                .key("menu:commit-reset").danger_glyph(&crate::icons::RESET)
                .on_select(move |s: &mut State| s.open_form(&g, FormKind::Reset)),
        )
        .separator()
        .item(crate::bisect::menu_item(s, &c.id))
        .item(crate::patches::save_item(s, c))
        .separator()
        .item(MenuItem::new("Copy SHA").key("menu:commit-copy-sha").glyph(&crate::icons::COPY).on_select_tx(move |s: &mut State, tx: &mut Tx| {
            s.commit_menu = None;
            tx.copy(h.clone());
        }))
        .item(
            MenuItem::new("Copy message")
                .key("menu:commit-copy-message").glyph(&crate::icons::COPY)
                .on_select_tx(move |s: &mut State, tx: &mut Tx| s.copy_message(&i, tx)),
        );
    let menu = match web {
        Some(w) => menu.separator().item(w),
        None => menu,
    };
    let menu = match crate::gitlab_view::open_item(s.gitlab_commit_url(&c.id), |s| s.commit_menu = None) {
        Some(open) => menu.item(open),
        None => menu,
    };
    menu
        .on_close(move |s: &mut State| {
            if s.commit_menu.as_ref().is_some_and(|(m, _)| *m == j) {
                s.commit_menu = None;
            }
        })
        .build(k, layer)
}

/// The commit the menu scenes open on: the first one below HEAD's, so every item is enabled.
pub fn scene_commit(s: &State) -> Option<usize> {
    let head = s.commits.iter().position(|c| c.labels.iter().any(|l| l.kind == gitux_git::LabelKind::Branch { head: true }));
    let below = head.map_or(1, |h| h + 1);
    (below < s.commits.len()).then_some(below).or((!s.commits.is_empty()).then_some(0))
}

fn escape_closes(s: &mut State, k: &rune::KeyEvent, _: &mut Tx) -> bool {
    if k.key == Key::Escape {
        s.commit_form = None;
        return true;
    }
    false
}

fn name_field(f: &Form, placeholder: String, t: &tok::Theme) -> El {
    text_input(&f.name, style::BODY)
        .key("commit-form-name")
        .label(placeholder.clone())
        .placeholder(placeholder, style::faint())
        .color(t.text)
        .on_edit_opt(|s: &mut State| s.commit_form.as_mut().map(|f| &mut f.name))
        .on_submit(|s: &mut State, _| s.submit_form())
        .on_key(escape_closes)
}

/// The bar over the history while branching, tagging or resetting at a commit.
pub fn bar(s: &State, k: &Kit, t: &tok::Theme) -> Option<El> {
    let f = s.commit_form.as_ref()?;
    let sid = short(&f.id);
    let (icon, action, body): (&'static rune::Icon, &str, Vec<El>) = match f.kind {
        FormKind::Branch => {
            let check = Checkbox::new(f.checkout)
                .label("Check out")
                .on_toggle(|s: &mut State| {
                    if let Some(f) = &mut s.commit_form {
                        f.checkout = !f.checkout;
                    }
                })
                .build(k)
                .key("commit-form-checkout");
            let field = name_field(f, format!("New branch name, at {sid}"), t).grow(1.0);
            (&icons::BRANCH, "Create Branch", vec![field, check])
        }
        FormKind::Tag => {
            let name = name_field(f, format!("Tag name, at {sid}"), t).w(200.0);
            let message = text_input(&f.message, style::BODY)
                .key("commit-form-message")
                .label("Tag message")
                .placeholder("Message (optional); with one the tag is annotated", style::faint())
                .color(t.text)
                .grow(1.0)
                .on_edit_opt(|s: &mut State| s.commit_form.as_mut().map(|f| &mut f.message))
                .on_submit(|s: &mut State, _| s.submit_form())
                .on_key(escape_closes);
            (&icons::TAG, "Create Tag", vec![name, el().w(1.0).h(16.0).fill(style::line()), message])
        }
        FormKind::Reset => {
            let at = ResetMode::ALL.iter().position(|m| *m == f.mode);
            let names: Vec<&str> = ResetMode::ALL.iter().map(|m| m.name()).collect();
            let chooser = SegmentedControl::new(&names, at)
                .label("Reset mode")
                .on_pick(|s: &mut State, i: usize, _: &mut Tx| {
                    if let (Some(f), Some(m)) = (&mut s.commit_form, ResetMode::ALL.get(i)) {
                        f.mode = *m;
                    }
                })
                .build(k)
                .key("commit-form-mode");
            let what = text(format!("Reset {} to {sid}", s.head_name())).font(style::BODY).color(t.text);
            let color = if f.mode == ResetMode::Hard { style::danger() } else { style::dim() };
            let note = rune::col()
                .grow(1.0)
                .min_w(0.0)
                .child(text(f.mode.describe()).font(style::SMALL).color(color).truncate());
            (&icons::RESET, "Reset", vec![what, chooser, note])
        }
    };
    let danger = f.kind == FormKind::Reset && f.mode == ResetMode::Hard;
    let go = Button::new(if danger { "Reset…" } else { action })
        .variant(if danger { ButtonVariant::Danger } else { ButtonVariant::Submit })
        .on_press(|s: &mut State| s.submit_form())
        .build(k)
        .key("commit-form-submit");
    let close = style::icon_button(&rune_kit::glyphs::CLOSE, "Cancel")
        .on_press(|s: &mut State| s.commit_form = None)
        .build(k)
        .key("commit-form-cancel");
    let mut bar = row()
        .key("commit-form")
        .w_full()
        .h(style::STRIP_H + 4.0)
        .pl(GUTTER)
        .pr(style::EDGE)
        .gap(ICON_GAP)
        .items_center()
        .fill(style::accent().alpha(0.06))
        .border_sides([0.0, 0.0, 0.0, 2.0], style::accent())
        .on_key(escape_closes)
        .child(style::glyph(icon, style::accent()));
    for e in body {
        bar = bar.child(e);
    }
    Some(bar.child(go).child(close))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::view;
    use rune::{Env, KeyEvent, Runtime};
    use std::path::PathBuf;

    /// A throwaway repository: `base` and `second` on `main`, and `topic` with one commit
    /// adding `t.txt`; removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gitux-commit-menu-{name}-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            std::fs::create_dir_all(&dir).unwrap();
            let s = Scratch(dir);
            s.git(&["init", "-q", "-b", "main"]);
            for (k, v) in [("user.name", "Tester"), ("user.email", "t@example.com"), ("commit.gpgsign", "false")] {
                s.git(&["config", k, v]);
            }
            s.commit("a.txt", "base\n", "base");
            s.git(&["switch", "-q", "-c", "topic"]);
            s.commit("t.txt", "topic\n", "add t");
            s.git(&["switch", "-q", "main"]);
            s.commit("a.txt", "second\n", "second");
            s
        }

        fn git(&self, args: &[&str]) -> String {
            let out = std::process::Command::new("git").args(args).current_dir(&self.0).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        }

        fn commit(&self, path: &str, contents: &str, msg: &str) {
            std::fs::write(self.0.join(path), contents).unwrap();
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "-m", msg]);
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    fn open(repo: &Scratch) -> Runtime<State> {
        let env = Env { system_dark: true, scale: 2.0 };
        let mut rt = Runtime::new(State::load(repo.0.clone()), view, (1100.0, 700.0), env);
        rt.frame(0.0);
        rt
    }

    fn settle(rt: &mut Runtime<State>) {
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
    }

    fn press(rt: &mut Runtime<State>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle(rt);
    }

    fn id_of(rt: &Runtime<State>, summary: &str) -> String {
        rt.state.commits.iter().find(|c| c.summary == summary).unwrap().id.clone()
    }

    /// The message of the commit `main` points at. (Commits made in the same second can list
    /// in either order.)
    fn head_summary(rt: &Runtime<State>) -> String {
        let main = rt.state.commits.iter().find(|c| c.labels.iter().any(|l| l.name == "main")).unwrap();
        main.summary.clone()
    }

    /// Right-clicks the row of the commit titled `summary`.
    fn menu(rt: &mut Runtime<State>, summary: &str) {
        let (x, y) = rt.find(&format!("commit:{}", id_of(rt, summary))).unwrap();
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        settle(rt);
    }

    #[test]
    fn right_clicking_a_commit_opens_its_menu_and_copies_its_sha_and_message() {
        let repo = Scratch::new("open");
        let mut rt = open(&repo);
        let board = rune::clipboard::memory();
        rt.use_clipboard(&board);
        let id = id_of(&rt, "add t");

        menu(&mut rt, "add t");
        assert_eq!(rt.state.commit_menu.as_ref().map(|(m, _)| m.as_str()), Some(id.as_str()));
        for key in [
            "menu:commit-checkout",
            "menu:commit-branch",
            "menu:commit-tag",
            "menu:commit-cherry-pick",
            "menu:commit-revert",
            "menu:commit-rebase",
            "menu:commit-reset",
            "menu:commit-copy-sha",
            "menu:commit-copy-message",
        ] {
            assert!(rt.find(key).is_some(), "{key} is in the menu");
        }
        press(&mut rt, "menu:commit-copy-sha");
        assert!(rt.state.commit_menu.is_none(), "picking closes the menu");
        assert_eq!(board.text().as_deref().map(String::as_str), Some(id.as_str()));

        menu(&mut rt, "add t");
        press(&mut rt, "menu:commit-copy-message");
        assert_eq!(board.text().as_deref().map(String::as_str), Some("add t"));

        menu(&mut rt, "add t");
        rt.key(KeyEvent::from(Key::Escape));
        settle(&mut rt);
        assert!(rt.state.commit_menu.is_none(), "escape closes it");
    }

    #[test]
    fn cherry_pick_and_revert_from_the_menu() {
        let repo = Scratch::new("pick");
        let mut rt = open(&repo);
        menu(&mut rt, "add t");
        press(&mut rt, "menu:commit-cherry-pick");
        assert_eq!(rt.state.notice, None);
        assert_eq!(head_summary(&rt), "add t", "a new commit on main");
        assert_eq!(rt.state.head.as_deref(), Some("main"));
        assert!(repo.0.join("t.txt").exists());

        menu(&mut rt, "second");
        press(&mut rt, "menu:commit-revert");
        assert_eq!(rt.state.notice, None);
        assert_eq!(head_summary(&rt), "Revert \"second\"");
        assert_eq!(std::fs::read_to_string(repo.0.join("a.txt")).unwrap(), "base\n");
    }

    #[test]
    fn a_conflicting_cherry_pick_leaves_a_notice_and_the_repo_mid_pick() {
        let repo = Scratch::new("conflict");
        repo.git(&["switch", "-q", "topic"]);
        repo.commit("a.txt", "topic\n", "topic edits a");
        repo.git(&["switch", "-q", "main"]);
        let mut rt = open(&repo);
        menu(&mut rt, "topic edits a");
        press(&mut rt, "menu:commit-cherry-pick");
        let notice = rt.state.notice.clone().expect("a notice");
        assert!(notice.contains("stopped on conflicts in a.txt"), "{notice}");
        assert!(repo.0.join(".git/CHERRY_PICK_HEAD").exists());
    }

    #[test]
    fn reset_soft_from_the_chooser_and_hard_after_confirming() {
        let repo = Scratch::new("reset");
        let mut rt = open(&repo);
        menu(&mut rt, "base");
        press(&mut rt, "menu:commit-reset");
        assert!(rt.find("commit-form").is_some(), "the reset bar opens");
        assert_eq!(rt.state.commit_form.as_ref().map(|f| f.mode), Some(ResetMode::Mixed), "mixed by default");
        press(&mut rt, "commit-form-mode/segment0");
        assert_eq!(rt.state.commit_form.as_ref().map(|f| f.mode), Some(ResetMode::Soft));
        press(&mut rt, "commit-form-submit");
        assert_eq!(rt.state.notice, None);
        assert!(rt.state.commit_form.is_none(), "the bar closes");
        let main = rt.state.commits.iter().find(|c| c.labels.iter().any(|l| l.name == "main")).unwrap();
        assert_eq!(main.summary, "base");
        assert_eq!(rt.state.status.staged.len(), 1, "soft keeps the change staged");

        // Hard asks first; cancelling changes nothing.
        menu(&mut rt, "base");
        press(&mut rt, "menu:commit-reset");
        press(&mut rt, "commit-form-mode/segment2");
        press(&mut rt, "commit-form-submit");
        assert!(matches!(rt.state.confirm, Some(Confirm::Commit(Pending::ResetHard(_)))));
        press(&mut rt, "confirm-cancel");
        assert_eq!(rt.state.status.staged.len(), 1, "cancel changes nothing");

        menu(&mut rt, "base");
        press(&mut rt, "menu:commit-reset");
        press(&mut rt, "commit-form-mode/segment2");
        press(&mut rt, "commit-form-submit");
        press(&mut rt, "confirm-ok");
        assert_eq!(rt.state.notice, None);
        assert!(rt.state.status.is_clean(), "hard throws the change away");
        assert_eq!(std::fs::read_to_string(repo.0.join("a.txt")).unwrap(), "base\n");
    }

    #[test]
    fn checking_out_a_commit_detaches_and_asks_first_over_local_changes() {
        let repo = Scratch::new("checkout");
        let mut rt = open(&repo);
        menu(&mut rt, "base");
        press(&mut rt, "menu:commit-checkout");
        assert_eq!(rt.state.notice, None);
        assert_eq!(rt.state.head, None, "detached");
        assert_eq!(repo.git(&["rev-parse", "HEAD"]), id_of(&rt, "base"));

        repo.git(&["switch", "-q", "main"]);
        std::fs::write(repo.0.join("a.txt"), "edited\n").unwrap();
        rt.update(|s, _| s.refresh());
        settle(&mut rt);
        menu(&mut rt, "base");
        press(&mut rt, "menu:commit-checkout");
        assert!(matches!(rt.state.confirm, Some(Confirm::Commit(Pending::Checkout(_)))), "dirty, so it asks");
        press(&mut rt, "confirm-ok");
        assert!(rt.state.notice.is_some(), "git refuses to overwrite a.txt and says so");
        assert_eq!(rt.state.head.as_deref(), Some("main"));
    }

    #[test]
    fn branch_and_tag_bars_create_refs_at_the_commit() {
        let repo = Scratch::new("refs");
        let mut rt = open(&repo);
        let base = id_of(&rt, "base");

        menu(&mut rt, "base");
        press(&mut rt, "menu:commit-branch");
        assert!(rt.find("commit-form-name").is_some());
        rt.key(KeyEvent::from(Key::Text("fix".into())));
        settle(&mut rt);
        press(&mut rt, "commit-form-checkout");
        assert_eq!(rt.state.commit_form.as_ref().map(|f| f.checkout), Some(false));
        press(&mut rt, "commit-form-submit");
        assert_eq!(rt.state.notice, None);
        assert_eq!(repo.git(&["rev-parse", "fix"]), base);
        assert_eq!(rt.state.head.as_deref(), Some("main"), "not checked out");

        menu(&mut rt, "base");
        press(&mut rt, "menu:commit-tag");
        rt.key(KeyEvent::from(Key::Text("v1".into())));
        settle(&mut rt);
        press(&mut rt, "commit-form-message");
        rt.key(KeyEvent::from(Key::Text("First release".into())));
        settle(&mut rt);
        assert_eq!(rt.state.commit_form.as_ref().map(|f| f.message.text.as_str()), Some("First release"));
        press(&mut rt, "commit-form-submit");
        assert_eq!(rt.state.notice, None);
        assert_eq!(repo.git(&["cat-file", "-t", "v1"]), "tag", "annotated");
        assert!(rt.state.tags.iter().any(|t| t == "v1"));

        menu(&mut rt, "second");
        press(&mut rt, "menu:commit-tag");
        press(&mut rt, "commit-form-submit");
        assert!(rt.state.notice.is_some(), "a tag needs a name");
        rt.key(KeyEvent::from(Key::Escape));
        settle(&mut rt);
        assert!(rt.state.commit_form.is_none(), "escape closes the bar");
    }
}
