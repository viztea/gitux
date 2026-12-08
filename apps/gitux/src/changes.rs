//! The Local Changes page: unstaged and staged files on the left with the commit box under
//! them, the selected file's diff on the right. Click a file to see its diff; double-click it,
//! or use its Stage/Unstage button, to move it across.

use gitux_git::{FileChange, Side};
use rune::tok::{self, type_};
use rune::{Cx, El, Key, ScrollSpec, auto_grow, col, el, row, text, text_input};
use rune_kit::{Button, ButtonVariant, Kit};

use crate::{State, detail};

const LIST_W: f32 = 380.0;

impl State {
    /// Shows the diff of the change at `path` on `side`.
    pub(crate) fn select_change(&mut self, side: Side, path: &str) {
        let Some(repo) = &self.repo else { return };
        let Some(change) = self.status.side(side).iter().find(|f| f.path == path).cloned() else { return };
        let versions = repo.working_versions(side, &change);
        self.selected_change = Some((side, path.to_string()));
        self.show_diff(versions, &change);
    }

    /// The paths a change covers in the index: a rename's old path too, so unstaging it puts
    /// both back.
    fn paths_of(change: &FileChange) -> Vec<String> {
        let mut paths = vec![change.path.clone()];
        paths.extend(change.from.clone());
        paths
    }

    /// Stages (from the unstaged list) or unstages (from the staged list) the change at `path`.
    pub(crate) fn toggle_stage(&mut self, side: Side, path: &str) {
        let Some(change) = self.status.side(side).iter().find(|f| f.path == path).cloned() else { return };
        let paths = Self::paths_of(&change);
        let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        let moved = self.run(|r| match side {
            Side::Unstaged => r.stage(&refs),
            Side::Staged => r.unstage(&refs),
        });
        // Follow the file to the other list when it now lives there.
        let other = match side {
            Side::Unstaged => Side::Staged,
            Side::Staged => Side::Unstaged,
        };
        if moved && self.status.side(other).iter().any(|f| f.path == path) {
            self.select_change(other, path);
        }
    }

    pub(crate) fn stage_all(&mut self, side: Side) {
        let paths: Vec<String> = self.status.side(side).iter().flat_map(Self::paths_of).collect();
        let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        self.run(|r| match side {
            Side::Unstaged => r.stage(&refs),
            Side::Staged => r.unstage(&refs),
        });
    }

    /// Commits what's staged with the message in the commit box, then clears it.
    pub(crate) fn commit(&mut self) {
        let message = self.commit_message.text.trim().to_string();
        if message.is_empty() {
            self.notice = Some("Write a commit message first.".into());
            return;
        }
        if self.status.staged.is_empty() {
            self.notice = Some("Nothing is staged. Stage the changes to commit first.".into());
            return;
        }
        if self.run(|r| r.create_commit(&message)) {
            self.commit_message = Default::default();
        }
    }
}

fn file_row(s: &State, side: Side, f: &FileChange, k: &Kit, t: &tok::Theme) -> El {
    let (letter, color) = detail::badge(f.kind);
    let path = match &f.from {
        Some(from) => format!("{from} → {}", f.path),
        None => f.path.clone(),
    };
    let selected = s.selected_change.as_ref().is_some_and(|(sd, p)| *sd == side && *p == f.path);
    let (p1, p2, p3) = (f.path.clone(), f.path.clone(), f.path.clone());
    let action = match side {
        Side::Unstaged => "Stage",
        Side::Staged => "Unstage",
    };
    let side_key = match side {
        Side::Unstaged => "unstaged",
        Side::Staged => "staged",
    };
    let mut item = row()
        .key(format!("{side_key}:{}", f.path))
        .w_full()
        .h(26.0)
        .gap(8.0)
        .pl(8.0)
        .pr(4.0)
        .radius(5.0)
        .items_center()
        .on_press(move |s: &mut State| s.select_change(side, &p1))
        .on_double_press(move |s: &mut State| s.toggle_stage(side, &p2))
        .child(detail::badge_el(letter, color))
        .child(col().grow(1.0).min_w(0.0).child(text(path).font(type_::BODY).color(t.text).truncate_middle()))
        .child(
            Button::new(action)
                .variant(ButtonVariant::GhostMuted)
                .on_press(move |s: &mut State| s.toggle_stage(side, &p3))
                .build(k)
                .key(format!("{side_key}-action:{}", f.path)),
        );
    if selected {
        item = item.fill(tok::accent(0, true).alpha(0.35));
    }
    item
}

/// One list (unstaged or staged) under a header with its count and an all-files button.
fn section(s: &State, side: Side, k: &Kit, t: &tok::Theme) -> El {
    let files = s.status.side(side);
    let (title, all, key) = match side {
        Side::Unstaged => ("UNSTAGED", "Stage All", "unstaged"),
        Side::Staged => ("STAGED", "Unstage All", "staged"),
    };
    let mut header = row()
        .w_full()
        .h(36.0)
        .px(12.0)
        .gap(8.0)
        .items_center()
        .child(text(format!("{title}  {}", files.len())).font(type_::SECTION).color(t.text_secondary))
        .child(el().grow(1.0));
    if !files.is_empty() {
        header = header.child(
            Button::new(all)
                .variant(ButtonVariant::GhostMuted)
                .on_press(move |s: &mut State| s.stage_all(side))
                .build(k)
                .key(format!("{key}-all")),
        );
    }
    let mut list = col().key(format!("{key}-list")).w_full().gap(1.0).px(8.0).pb(8.0);
    if files.is_empty() {
        let empty = match side {
            Side::Unstaged => "No unstaged changes",
            Side::Staged => "Nothing staged",
        };
        list = list.child(row().px(8.0).py(6.0).child(text(empty).font(type_::BODY).color(t.text_secondary)));
    }
    for f in files {
        list = list.child(file_row(s, side, f, k, t));
    }
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(header)
        .child(col().w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec { stick_bottom: false }).child(list))
}

fn commit_box(s: &State, k: &Kit, t: &tok::Theme) -> El {
    let field = text_input(&s.commit_message, type_::BODY)
        .key("commit-message")
        .label("Commit message")
        .placeholder("Commit message (Ctrl+Enter to commit)", t.text_secondary)
        .color(t.text)
        .w_full()
        .on_edit(|s: &mut State| &mut s.commit_message)
        .on_key(|s: &mut State, k, _| {
            if k.key == Key::Enter && k.mods.cmd {
                s.commit();
                return true;
            }
            false
        });
    let staged = s.status.staged.len();
    let label = match staged {
        0 => "Commit".to_string(),
        1 => "Commit 1 file".to_string(),
        n => format!("Commit {n} files"),
    };
    col()
        .key("commit-box")
        .w_full()
        .gap(8.0)
        .padding(12.0)
        .child(col().w_full().padding(10.0).radius(6.0).fill(t.bg).child(auto_grow(field, 3, 10)))
        .child(
            row().w_full().justify_end().child(
                Button::new(label)
                    .variant(if staged > 0 { ButtonVariant::Submit } else { ButtonVariant::Neutral })
                    .on_press(|s: &mut State| s.commit())
                    .build(k)
                    .key("commit"),
            ),
        )
}

pub fn view(s: &State, cx: &mut Cx<State>, t: &tok::Theme) -> El {
    let k = Kit::neutral(cx.system_dark());
    let left = col()
        .key("changes-lists")
        .w(LIST_W)
        .self_stretch()
        .min_h(0.0)
        .fill(t.card)
        .child(section(s, Side::Unstaged, &k, t))
        .child(el().w_full().h(1.0).fill(t.separator))
        .child(section(s, Side::Staged, &k, t))
        .child(el().w_full().h(1.0).fill(t.separator))
        .child(commit_box(s, &k, t));
    let right = if s.selected_change.is_some() {
        detail::diff(s, &k, t)
    } else {
        let msg = if s.status.is_clean() { "Nothing to commit, working tree clean" } else { "Select a file to see its changes" };
        col().key("changes-empty").grow(1.0).self_stretch().center().child(text(msg).font(type_::BODY).color(t.text_secondary))
    };
    row()
        .key("changes")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(left)
        .child(el().w(1.0).self_stretch().fill(t.separator))
        .child(right)
}
