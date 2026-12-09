//! The Interactive Rebase dialog, as Fork has it: the commits after a base, newest at the top
//! and the base's child at the bottom, each with an action. Rows reorder by dragging or with
//! Alt+Up and Alt+Down, a reworded commit's new message is written in the pane under the list,
//! and Start runs the plan with `git rebase -i`.

use gitux_git::rebase::{self, RebaseEnd, TodoAction, TodoItem};
use rune::{El, Key, ScrollSpec, TextEdit, auto_grow, col, el, row, text, text_input};
use rune_kit::{
    Button, ButtonVariant, ControlSize, Dialog, Kit, Placement, Select, SelectOption, SortableItem, SortableKeyboardMode,
    SortableList, SortableState,
};

use crate::{State, icons, style};

/// The dialog's state while it is open.
#[derive(Debug, Default)]
pub struct Rebase {
    /// The commit the plan rebases onto (it stays as it is), and its summary.
    pub base: String,
    pub base_summary: String,
    /// The plan, newest first as the dialog lists it: the reverse of a todo file.
    pub items: Vec<TodoItem>,
    /// The row the keyboard acts on, by commit id.
    pub selected: Option<String>,
    /// The row whose action picker is open, by commit id.
    pub picker: Option<String>,
    /// The reworded commit whose message is being written in `message`.
    pub editing: Option<String>,
    pub message: TextEdit,
    /// Why the last Start failed; the plan stays open to fix it.
    pub error: Option<String>,
    pub sortable: SortableState,
}

impl Rebase {
    /// The plan oldest first, as git runs it, with the message being written put in place.
    pub fn plan(&self) -> Vec<TodoItem> {
        let mut items = self.items.clone();
        if let Some(id) = &self.editing
            && let Some(item) = items.iter_mut().find(|i| &i.id == id)
        {
            item.message = self.message.text.trim_end().to_string();
            item.summary = item.message.lines().next().unwrap_or_default().to_string();
        }
        items.reverse();
        items
    }

    /// Why the plan can't run as it stands, if it can't.
    pub fn problem(&self) -> Option<String> {
        let plan = self.plan();
        if plan.is_empty() {
            return Some("There are no commits to rebase.".into());
        }
        if let Some(blank) = plan.iter().find(|i| i.action == TodoAction::Reword && i.message.trim().is_empty()) {
            return Some(format!("{} needs a message.", blank.short_id()));
        }
        rebase::validate(&plan).err()
    }

    fn index(&self, id: &str) -> Option<usize> {
        self.items.iter().position(|i| i.id == id)
    }

    /// Saves the message being written into its row and closes the field.
    fn finish_edit(&mut self) {
        let Some(id) = self.editing.take() else { return };
        let edit = std::mem::take(&mut self.message);
        if let Some(item) = self.items.iter_mut().find(|i| i.id == id) {
            item.message = edit.text.trim_end().to_string();
            item.summary = item.message.lines().next().unwrap_or_default().to_string();
        }
    }

    /// Opens the message field for `id`, a reworded row.
    fn edit(&mut self, id: &str) {
        if self.editing.as_deref() == Some(id) {
            return;
        }
        self.finish_edit();
        let Some(item) = self.items.iter().find(|i| i.id == id) else { return };
        let mut edit = TextEdit::default();
        edit.text = item.message.clone();
        edit.focused = true;
        self.editing = Some(id.to_string());
        self.message = edit;
    }

    /// Selects row `id`, opening its message field when it is reworded.
    pub fn select(&mut self, id: &str) {
        self.selected = Some(id.to_string());
        match self.items.iter().find(|i| i.id == id) {
            Some(item) if item.action == TodoAction::Reword => self.edit(id),
            _ => self.finish_edit(),
        }
    }

    /// Sets row `id`'s action.
    pub fn set_action(&mut self, id: &str, action: TodoAction) {
        let Some(i) = self.index(id) else { return };
        self.items[i].action = action;
        self.error = None;
        self.select(id);
    }

    /// Moves row `from` to `to`, both in the dialog's newest-first order.
    pub fn move_row(&mut self, from: usize, to: usize) {
        if from >= self.items.len() || to >= self.items.len() {
            return;
        }
        let item = self.items.remove(from);
        self.items.insert(to, item);
        self.error = None;
    }

    /// Moves the selected row `delta` places up (negative) or down the list.
    pub fn nudge(&mut self, delta: isize) {
        let Some(from) = self.selected.as_deref().and_then(|id| self.index(id)) else { return };
        let to = from.saturating_add_signed(delta).min(self.items.len().saturating_sub(1));
        self.move_row(from, to);
    }

    /// Selects the row `delta` places from the selected one.
    pub fn step(&mut self, delta: isize) {
        let Some(last) = self.items.len().checked_sub(1) else { return };
        let at = self.selected.as_deref().and_then(|id| self.index(id));
        let to = match at {
            Some(i) => i.saturating_add_signed(delta).min(last),
            None => 0,
        };
        let id = self.items[to].id.clone();
        self.select(&id);
    }
}

impl State {
    /// Opens the Interactive Rebase dialog for the commits after `commits[base_index]` up to
    /// HEAD. Says why in the notice bar when there are none or they can't be rebased.
    pub fn start_interactive_rebase(&mut self, base_index: usize) {
        let (Some(repo), Some(base)) = (&self.repo, self.commits.get(base_index)) else { return };
        if repo.rebase_in_progress() {
            self.notice = Some("A rebase is already in progress; continue or abort it first.".into());
            return;
        }
        match repo.rebase_todo(&base.id) {
            Ok(items) if items.is_empty() => {
                self.notice = Some(format!("Nothing to rebase: {} is HEAD.", base.short_id()));
            }
            Ok(mut items) => {
                items.reverse();
                self.rebase = Some(Rebase {
                    base: base.id.clone(),
                    base_summary: base.summary.clone(),
                    selected: items.first().map(|i| i.id.clone()),
                    items,
                    ..Rebase::default()
                });
            }
            Err(e) => self.notice = Some(e.to_string()),
        }
    }

    /// Opens the Interactive Rebase dialog from the commit `id`, as a history menu would.
    pub fn rebase_from(&mut self, id: &str) {
        if let Some(i) = self.commits.iter().position(|c| c.id == id) {
            self.start_interactive_rebase(i);
        }
    }

    /// Runs the dialog's plan. A failure that leaves nothing changed keeps the dialog open with
    /// the reason; a stop at an `edit` or a conflict closes it and says so in the notice bar.
    pub fn run_rebase(&mut self) {
        let Some(rb) = &mut self.rebase else { return };
        if let Some(problem) = rb.problem() {
            rb.error = Some(problem);
            return;
        }
        let (base, plan) = (rb.base.clone(), rb.plan());
        let Some(repo) = &self.repo else { return };
        match repo.run_interactive_rebase(&base, &plan) {
            Ok(end) => {
                self.rebase = None;
                self.refresh();
                if let RebaseEnd::Stopped(said) = end {
                    self.notice = Some(format!("The rebase stopped part way. {said}").trim().to_string());
                }
            }
            Err(e) => {
                if let Some(rb) = &mut self.rebase {
                    rb.error = Some(e.to_string());
                }
            }
        }
    }
}

fn action_label(a: TodoAction) -> &'static str {
    match a {
        TodoAction::Pick => "Pick",
        TodoAction::Reword => "Reword",
        TodoAction::Edit => "Edit",
        TodoAction::Squash => "Squash",
        TodoAction::Fixup => "Fixup",
        TodoAction::Drop => "Drop",
    }
}

/// The action picker's width, wide enough for its longest label.
const PICKER_W: f32 = 84.0;

fn item_row(rb: &Rebase, item: &TodoItem, k: &Kit, pickers: &mut Vec<El>) -> El {
    let id = item.id.clone();
    let options = TodoAction::ALL.map(|a| SelectOption::new(a.name(), action_label(a)));
    let open = rb.picker.as_deref() == Some(item.id.as_str());
    let picker = {
        let toggle = id.clone();
        let choose = id.clone();
        Select::options(format!("rebase-action:{id}"), options)
            .current(Some(item.action.name()))
            .control_size(ControlSize::Small)
            .width(PICKER_W)
            .placement(Placement::BottomStart)
            .menu_width(120.0)
            .label("Action")
            .open(open)
            .on_toggle(move |s: &mut State| {
                if let Some(rb) = &mut s.rebase {
                    rb.picker = if rb.picker.as_deref() == Some(toggle.as_str()) { None } else { Some(toggle.clone()) };
                }
            })
            .on_close(|s: &mut State| {
                if let Some(rb) = &mut s.rebase {
                    rb.picker = None;
                }
            })
            .on_choose(move |s: &mut State, name, _| {
                if let (Some(rb), Some(a)) = (&mut s.rebase, TodoAction::from_name(name)) {
                    rb.picker = None;
                    rb.set_action(&choose, a);
                }
            })
            .build(k, pickers)
    };
    let dropped = item.action == TodoAction::Drop;
    let ink = if dropped { style::faint() } else { style::text() };
    // A squash or fixup melds into the row under it (the commit before), so it steps in.
    let indent = if item.action.melds() { style::GUTTER } else { 0.0 };
    let summary = match (&rb.editing, item.action) {
        (Some(e), TodoAction::Reword) if *e == item.id => rb.message.text.lines().next().unwrap_or_default().to_string(),
        _ => item.summary.clone(),
    };
    let len = summary.len();
    let mut subject = text(summary).font(style::BODY).color(ink).truncate();
    if dropped {
        subject = subject.strike(0, len, None);
    }
    let mut r = row()
        .w_full()
        .h(style::ROW_H)
        .pl(style::EDGE)
        .pr(style::EDGE)
        .gap(style::ICON_GAP)
        .items_center()
        .child(el().w(PICKER_W).child(picker))
        .child(text(item.short_id().to_string()).font(style::MONO).color(style::faint()).pl(indent))
        .child(col().grow(1.0).min_w(0.0).child(subject))
        .child(style::glyph(&icons::GRIP, style::faint()));
    if rb.selected.as_deref() == Some(item.id.as_str()) {
        r = style::selected(r);
    }
    r
}

/// The message field for the reworded row being edited.
fn message_pane(rb: &Rebase) -> El {
    let Some(id) = &rb.editing else { return el() };
    let short = &id[..id.len().min(7)];
    let field = text_input(&rb.message, style::BODY)
        .key("rebase-message")
        .label("New message")
        .placeholder("Summary, blank line, details", style::faint())
        .color(style::text())
        .w_full()
        .on_edit(|s: &mut State| &mut s.rebase.get_or_insert_with(Rebase::default).message);
    col()
        .key("rebase-message-pane")
        .w_full()
        .gap(style::GAP)
        .px(style::GUTTER)
        .py(8.0)
        .child(style::label(&format!("New message for {short}")))
        .child(col().w_full().px(8.0).py(6.0).fill(style::bg()).border(1.0, style::line()).child(auto_grow(field, 3, 8)))
}

pub fn view(s: &State, k: &Kit, layer: &mut Vec<El>) {
    let Some(rb) = s.rebase.as_ref().filter(|rb| !rb.items.is_empty()) else { return };
    let mut pickers = Vec::new();
    let items: Vec<SortableItem> = rb
        .items
        .iter()
        .map(|item| {
            let id = item.id.clone();
            SortableItem::new(&item.id, &item.summary, item_row(rb, item, k, &mut pickers)).on_press(move |s: &mut State| {
                if let Some(rb) = &mut s.rebase {
                    rb.select(&id);
                }
            })
        })
        .collect();
    let list = SortableList::new("rebase-list")
        .label("Commits to rebase, newest first")
        .items(items)
        .gap(0.0)
        .keyboard_mode(SortableKeyboardMode::Disabled)
        .state(&rb.sortable, |s: &mut State| &mut s.rebase.get_or_insert_with(Rebase::default).sortable)
        .on_move(|s: &mut State, mv| {
            if let Some(rb) = &mut s.rebase {
                rb.move_row(mv.from_index, mv.to_index);
            }
        })
        .build(k);
    let base = &rb.base[..rb.base.len().min(7)];
    let onto = row()
        .w_full()
        .h(style::ROW_H)
        .pl(style::EDGE + PICKER_W + style::ICON_GAP)
        .pr(style::EDGE + style::ICON + style::ICON_GAP)
        .gap(style::ICON_GAP)
        .items_center()
        .child(text(base.to_string()).font(style::MONO).color(style::faint()))
        .child(col().grow(1.0).min_w(0.0).child(text(rb.base_summary.clone()).font(style::BODY).color(style::dim()).truncate()))
        .child(style::label("Base"));
    let rows = col()
        .key("rebase-rows")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .focusable(true)
        .on_key(|s: &mut State, k, _| {
            let Some(rb) = &mut s.rebase else { return false };
            let delta = match k.key {
                Key::Up => -1,
                Key::Down => 1,
                _ => return false,
            };
            if k.mods.alt {
                rb.nudge(delta);
            } else {
                rb.step(delta);
            }
            true
        })
        .child(list)
        .child(onto);
    let problem = rb.error.clone().or_else(|| rb.problem());
    let status = match &problem {
        Some(p) => text(p.clone()).font(style::SMALL).color(style::danger()).truncate(),
        None => {
            let n = rb.items.iter().filter(|i| i.action != TodoAction::Drop && !i.action.melds()).count();
            let words = if n == 1 { "commit" } else { "commits" };
            style::label(&format!("{n} {words} onto {base}. Drag rows or use Alt+Up and Alt+Down to reorder."))
        }
    };
    let footer = row()
        .key("rebase-footer")
        .w_full()
        .gap(8.0)
        .items_center()
        .child(col().grow(1.0).min_w(0.0).child(status))
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut State| s.rebase = None)
                .build(k)
                .key("rebase-cancel"),
        )
        .child(
            Button::new("Start Rebase")
                .variant(ButtonVariant::Submit)
                .disabled(problem.is_some() && rb.error.is_none())
                .on_press(|s: &mut State| s.run_rebase())
                .build(k)
                .key("rebase-start"),
        );
    let body = col()
        .key("rebase-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(style::hline())
        .child(rows);
    let body = if rb.editing.is_some() { body.child(style::hline()).child(message_pane(rb)) } else { body };
    Dialog::new("rebase", "Interactive rebase")
        .description(format!("Rewrite the commits after {base}, oldest at the bottom."))
        .width(720.0)
        .height(520.0)
        .modal(true)
        .open(true)
        .on_close(|s: &mut State| s.rebase = None)
        .child(body)
        .footer(footer)
        .footer_fill(crate::style::panel())
        .build(k, layer);
    layer.extend(pickers);
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use rune::{Env, KeyEvent, Mods, Runtime};
    use std::path::PathBuf;

    /// A scratch repository with `base` then `c1`..`c4`; removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gitux-ui-rebase-{name}-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            std::fs::create_dir_all(&dir).unwrap();
            let s = Scratch(dir);
            s.git(&["init", "-q", "-b", "main"]);
            for (k, v) in [("user.name", "Tester"), ("user.email", "t@example.com"), ("commit.gpgsign", "false")] {
                s.git(&["config", k, v]);
            }
            for m in ["base", "c1", "c2", "c3", "c4"] {
                std::fs::write(s.0.join(format!("{m}.txt")), m).unwrap();
                s.git(&["add", "-A"]);
                s.git(&["commit", "-q", "-m", m]);
            }
            s
        }

        fn git(&self, args: &[&str]) -> String {
            let out = std::process::Command::new("git").args(args).current_dir(&self.0).output().unwrap();
            assert!(out.status.success(), "git {args:?}");
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        }

        /// Subjects after the root commit, oldest first.
        fn subjects(&self) -> Vec<String> {
            self.git(&["log", "--reverse", "--format=%s"]).lines().skip(1).map(str::to_string).collect()
        }

        /// The window with the dialog open on every commit after the root.
        fn open(&self) -> Runtime<State> {
            let mut s = State::load(self.0.clone());
            let root = s.commits.len() - 1;
            s.start_interactive_rebase(root);
            let env = Env { system_dark: true, scale: 2.0 };
            let mut rt = Runtime::new(s, crate::view, (1100.0, 700.0), env);
            settle(&mut rt);
            rt
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    fn settle(rt: &mut Runtime<State>) {
        for _ in 0..20 {
            rt.frame(1.0 / 60.0);
        }
    }

    fn press(rt: &mut Runtime<State>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is on screen"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle(rt);
    }

    fn id_of(rt: &Runtime<State>, subject: &str) -> String {
        let rb = rt.state.rebase.as_ref().unwrap();
        rb.items.iter().find(|i| i.summary == subject).unwrap().id.clone()
    }

    fn row_key(rt: &Runtime<State>, subject: &str) -> String {
        rune_kit::sortable::item_key("rebase-list", &id_of(rt, subject))
    }

    fn choose(rt: &mut Runtime<State>, subject: &str, action: TodoAction) {
        let id = id_of(rt, subject);
        press(rt, &format!("rebase-action:{id}-trigger"));
        assert_eq!(rt.state.rebase.as_ref().unwrap().picker.as_deref(), Some(id.as_str()), "the picker opens");
        press(rt, &format!("rebase-action:{id}-option-{}", action.name()));
    }

    fn summaries(rt: &Runtime<State>) -> Vec<String> {
        rt.state.rebase.as_ref().unwrap().items.iter().map(|i| i.summary.clone()).collect()
    }

    fn alt(key: Key) -> KeyEvent {
        KeyEvent { key, mods: Mods { alt: true, ..Mods::default() } }
    }

    #[test]
    fn lists_newest_first_and_alt_arrows_reorder_then_start_rewrites_the_branch() {
        let repo = Scratch::new("reorder");
        let mut rt = repo.open();
        assert_eq!(summaries(&rt), ["c4", "c3", "c2", "c1"], "oldest at the bottom");
        let (_, top) = rt.find(&row_key(&rt, "c4")).unwrap();
        let (_, bottom) = rt.find(&row_key(&rt, "c1")).unwrap();
        assert!(top < bottom);

        let key = row_key(&rt, "c3");
        press(&mut rt, &key);
        rt.key(alt(Key::Down));
        rt.key(alt(Key::Down));
        settle(&mut rt);
        assert_eq!(summaries(&rt), ["c4", "c2", "c1", "c3"]);
        rt.key(KeyEvent::from(Key::Up));
        rt.key(alt(Key::Up));
        settle(&mut rt);
        assert_eq!(summaries(&rt), ["c4", "c1", "c2", "c3"], "Up selects c1, Alt+Up moves it");

        press(&mut rt, "rebase-start");
        assert!(rt.state.rebase.is_none(), "the dialog closes");
        assert_eq!(rt.state.notice, None);
        assert_eq!(repo.subjects(), ["c3", "c2", "c1", "c4"]);
        assert_eq!(rt.state.commits[0].summary, "c4", "the history is reread");
    }

    #[test]
    fn dragging_a_row_moves_it() {
        let repo = Scratch::new("drag");
        let mut rt = repo.open();
        let (x, y) = rt.find(&row_key(&rt, "c4")).unwrap();
        let (_, below) = rt.find(&row_key(&rt, "c2")).unwrap();
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.pointer_move(x, y + 8.0);
        rt.frame(1.0 / 60.0);
        rt.pointer_move(x, below + 6.0);
        rt.frame(1.0 / 60.0);
        rt.pointer_up(x, below + 6.0);
        settle(&mut rt);
        assert_eq!(summaries(&rt), ["c3", "c2", "c4", "c1"]);
    }

    #[test]
    fn picked_actions_squash_fixup_and_drop() {
        let repo = Scratch::new("actions");
        let mut rt = repo.open();
        choose(&mut rt, "c2", TodoAction::Squash);
        choose(&mut rt, "c3", TodoAction::Drop);
        choose(&mut rt, "c4", TodoAction::Fixup);
        let actions: Vec<_> = rt.state.rebase.as_ref().unwrap().items.iter().map(|i| i.action).collect();
        assert_eq!(actions, [TodoAction::Fixup, TodoAction::Drop, TodoAction::Squash, TodoAction::Pick]);
        press(&mut rt, "rebase-start");
        assert!(rt.state.rebase.is_none());
        assert_eq!(repo.subjects(), ["c1"]);
        let files = repo.git(&["ls-tree", "--name-only", "HEAD"]);
        assert_eq!(files.lines().collect::<Vec<_>>(), ["base.txt", "c1.txt", "c2.txt", "c4.txt"]);
    }

    #[test]
    fn melding_the_oldest_commit_into_nothing_is_refused() {
        let repo = Scratch::new("validate");
        let mut rt = repo.open();
        choose(&mut rt, "c1", TodoAction::Fixup);
        assert!(rt.state.rebase.as_ref().unwrap().problem().is_some());
        press(&mut rt, "rebase-start");
        assert!(rt.state.rebase.is_some(), "Start does nothing while the plan is invalid");
        assert_eq!(repo.subjects(), ["c1", "c2", "c3", "c4"]);
        // Moving a picked commit under it gives it something to meld into.
        let key = row_key(&rt, "c2");
        press(&mut rt, &key);
        rt.key(alt(Key::Down));
        settle(&mut rt);
        assert!(rt.state.rebase.as_ref().unwrap().problem().is_none());
    }

    #[test]
    fn reword_edits_the_message_inline() {
        let repo = Scratch::new("reword");
        let mut rt = repo.open();
        assert!(rt.find("rebase-message").is_none());
        choose(&mut rt, "c2", TodoAction::Reword);
        assert!(rt.find("rebase-message").is_some(), "the message field opens");
        press(&mut rt, "rebase-message");
        rt.key(KeyEvent::from(Key::Command('a')));
        rt.key(KeyEvent::from(Key::Text("Second, reworded".into())));
        settle(&mut rt);
        press(&mut rt, "rebase-start");
        assert!(rt.state.rebase.is_none(), "{:?}", rt.state.rebase.as_ref().and_then(|r| r.error.clone()));
        assert_eq!(repo.subjects(), ["c1", "Second, reworded", "c3", "c4"]);
    }

    #[test]
    fn cancel_closes_without_touching_the_branch() {
        let repo = Scratch::new("cancel");
        let mut rt = repo.open();
        let head = repo.git(&["rev-parse", "HEAD"]);
        press(&mut rt, "rebase-cancel");
        assert!(rt.state.rebase.is_none());
        assert!(rt.find("rebase-start").is_none());
        assert_eq!(repo.git(&["rev-parse", "HEAD"]), head);
    }

    #[test]
    fn rebasing_from_head_says_there_is_nothing_to_do() {
        let repo = Scratch::new("head");
        let mut s = State::load(repo.0.clone());
        let head = s.commits[0].id.clone();
        s.rebase_from(&head);
        assert!(s.rebase.is_none());
        assert!(s.notice.as_deref().is_some_and(|n| n.contains("Nothing to rebase")));
    }
}
