//! The Local Changes page: unstaged and staged files on the left with the commit box under
//! them, the selected file's diff on the right. Click a file to see its diff; double-click it,
//! or use its Stage/Unstage button, to move it across. Right-click an unstaged file to
//! discard it; Discard All throws away every unstaged change. Both ask first.

use gitux_git::{FileChange, Side};
use rune::tok;
use rune::{Cx, TextEdit, El, Key, PointerPress, ScrollSpec, Tx, auto_grow, col, el, row, text, text_input};
use rune_kit::{Button, ButtonVariant, Checkbox, Kit, MenuItem, context_menu};

use crate::confirm::Confirm;
use crate::style::{self, EDGE, GUTTER, ICON_GAP, ROW_H};
use crate::icons;
use crate::{State, detail};

impl State {
    /// Shows the diff of the change at `path` on `side`.
    pub(crate) fn select_change(&mut self, side: Side, path: &str) {
        let Some(repo) = &self.repo else { return };
        let Some(change) = self.status.side(side).iter().find(|f| f.path == path).cloned() else { return };
        let versions = repo.working_versions(side, &change);
        self.selected_change = Some((side, path.to_string()));
        self.in_progress.merge = None;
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

    /// Commits what's staged with the message in the commit box, then clears it. When amending,
    /// replaces HEAD instead, so nothing staged is fine: that just rewords it.
    pub(crate) fn commit(&mut self) {
        let message = self.commit_message.text.trim().to_string();
        if message.is_empty() {
            self.notice = Some("Write a commit message first.".into());
            return;
        }
        let amend = self.amend;
        if self.status.staged.is_empty() && !amend && !self.merging() {
            self.notice = Some("Nothing is staged. Stage the changes to commit first.".into());
            return;
        }
        if self.run(|r| r.create_commit(&message, amend)) {
            self.commit_message = Default::default();
            self.amend = false;
        }
    }

    /// Turns amending on, filling an empty commit box with HEAD's message, or off, emptying the
    /// box if it still holds that message untouched.
    pub(crate) fn toggle_amend(&mut self) {
        let head = self.repo.as_ref().and_then(|r| r.head_message());
        if !self.amend {
            let Some(head) = head else {
                self.notice = Some("There is no commit to amend yet.".into());
                return;
            };
            self.amend = true;
            if self.commit_message.text.trim().is_empty() {
                self.commit_message = TextEdit::default();
                self.commit_message.text = head;
            }
        } else {
            self.amend = false;
            if head.is_some_and(|h| h == self.commit_message.text) {
                self.commit_message = TextEdit::default();
            }
        }
    }

    /// Asks to discard the unstaged change at `path`, or all of them when `None`.
    pub(crate) fn ask_discard(&mut self, path: Option<&str>) {
        let files: Vec<FileChange> =
            self.status.unstaged.iter().filter(|f| path.is_none_or(|p| f.path == p)).cloned().collect();
        if !files.is_empty() {
            self.confirm = Some(Confirm::Discard(files));
        }
    }
}

fn file_row(s: &State, side: Side, f: &FileChange, k: &Kit, t: &tok::Theme, layer: &mut Vec<El>) -> El {
    let (letter, color) = detail::badge(f.kind);
    let path = match &f.from {
        Some(from) => format!("{from} → {}", f.path),
        None => f.path.clone(),
    };
    let selected = s.selected_change.as_ref().is_some_and(|(sd, p)| *sd == side && *p == f.path);
    let (p1, p2, p3) = (f.path.clone(), f.path.clone(), f.path.clone());
    let (action, icon) = match side {
        Side::Unstaged => ("Stage", &icons::STAGE),
        Side::Staged => ("Unstage", &icons::UNSTAGE),
    };
    let side_key = match side {
        Side::Unstaged => "unstaged",
        Side::Staged => "staged",
    };
    let mut item = row()
        .key(format!("{side_key}:{}", f.path))
        .w_full()
        .h(ROW_H)
        .gap(ICON_GAP)
        .pl(GUTTER)
        .pr(EDGE)
        .items_center()
        .on_press(move |s: &mut State| s.select_change(side, &p1))
        .on_double_press(move |s: &mut State| s.toggle_stage(side, &p2))
        .child(detail::badge_el(letter, color))
        .child(col().grow(1.0).min_w(0.0).child(text(path).font(style::BODY).color(t.text).truncate_middle()))
        .child(
            style::icon_button(icon, action)
                .on_press(move |s: &mut State| s.toggle_stage(side, &p3))
                .build(k)
                .key(format!("{side_key}-action:{}", f.path)),
        );
    if selected {
        item = style::selected(item);
    }
    if side == Side::Staged {
        return crate::file_view::with_menu(s, item, &format!("staged:{}", f.path), &f.path, k, layer);
    }
    let p = f.path.clone();
    item = item.on_secondary_press(move |s: &mut State, at: PointerPress, _: &mut Tx| s.change_menu = Some((p.clone(), at)));
    let point = s.change_menu.as_ref().filter(|(p, _)| *p == f.path).map(|(_, at)| *at);
    if point.is_none() {
        return item;
    }
    let (p1, p2) = (f.path.clone(), f.path.clone());
    let [file_history, blame] = crate::file_view::menu_items(&f.path);
    context_menu(format!("change-menu:{}", f.path), item, point)
        .item(MenuItem::new("Stage").key("menu:stage").on_select(move |s: &mut State| {
            s.change_menu = None;
            s.toggle_stage(Side::Unstaged, &p1);
        }))
        .item(MenuItem::new("Discard Changes…").key("menu:discard").danger(true).on_select(move |s: &mut State| {
            s.change_menu = None;
            s.ask_discard(Some(&p2));
        }))
        .separator()
        .item(file_history)
        .item(blame)
        .on_close(|s: &mut State| s.change_menu = None)
        .build(k, layer)
}

/// One list (unstaged or staged) under a header with its count and an all-files button.
fn section(s: &State, side: Side, k: &Kit, t: &tok::Theme, layer: &mut Vec<El>) -> El {
    let files = s.status.side(side);
    let (title, all, all_icon, key) = match side {
        Side::Unstaged => ("Unstaged", "Stage all", &icons::STAGE_ALL, "unstaged"),
        Side::Staged => ("Staged", "Unstage all", &icons::UNSTAGE_ALL, "staged"),
    };
    let mut header = row()
        .w_full()
        .h(style::STRIP_H)
        .pl(GUTTER)
        .pr(EDGE)
        .gap(ICON_GAP)
        .items_center()
        .fill(style::panel())
        .child(style::label(title))
        .child(style::count(files.len()))
        .child(el().grow(1.0));
    if !files.is_empty() && side == Side::Unstaged {
        header = header.child(
            style::icon_button(&icons::DISCARD, "Discard all unstaged changes…")
                .on_press(|s: &mut State| s.ask_discard(None))
                .build(k)
                .key("discard-all"),
        );
    }
    if !files.is_empty() {
        header = header.child(
            style::icon_button(all_icon, all)
                .on_press(move |s: &mut State| s.stage_all(side))
                .build(k)
                .key(format!("{key}-all")),
        );
    }
    let mut list = col().key(format!("{key}-list")).w_full().py(2.0);
    if files.is_empty() {
        let empty = match side {
            Side::Unstaged => "No unstaged changes",
            Side::Staged => "Nothing staged",
        };
        list = list.child(row().h(ROW_H).pl(style::INDENT).items_center().child(text(empty).font(style::BODY).color(style::faint())));
    }
    for f in files {
        list = list.child(file_row(s, side, f, k, t, layer));
    }
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(header)
        .child(style::hline())
        .child(col().w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec { stick_bottom: false }).child(list))
}

fn commit_box(s: &State, k: &Kit, t: &tok::Theme) -> El {
    let field = text_input(&s.commit_message, style::BODY)
        .key("commit-message")
        .label("Commit message")
        .placeholder("Summary, blank line, details. Ctrl+Enter commits.", style::faint())
        .color(t.text)
        .w_full()
        .on_edit(|s: &mut State| &mut s.commit_message)
        .on_key_preview(|s: &mut State, k, _| {
            if k.key == Key::Enter && k.mods.cmd {
                s.commit();
                return true;
            }
            false
        });
    let staged = s.status.staged.len();
    let label = match (s.amend, staged) {
        (true, _) => "Amend Last Commit".to_string(),
        (false, _) if s.merging() => "Commit Merge".to_string(),
        (false, 0) => "Commit".to_string(),
        (false, 1) => "Commit 1 file".to_string(),
        (false, n) => format!("Commit {n} files"),
    };
    let ready = staged > 0 || s.amend || (s.merging() && s.in_progress.files.is_empty());
    col()
        .key("commit-box")
        .w_full()
        .gap(8.0)
        .px(GUTTER)
        .py(GUTTER)
        .child(style::label("Commit"))
        .child(col().w_full().px(8.0).py(6.0).fill(style::bg()).border(1.0, style::line()).child(auto_grow(field, 3, 10)))
        .child(
            row()
                .w_full()
                .h(24.0)
                .items_center()
                .child(
                    Checkbox::new(s.amend)
                        .label("Amend")
                        .on_toggle(|s: &mut State| s.toggle_amend())
                        .build(k)
                        .key("amend"),
                )
                .child(el().grow(1.0))
                .child(
                    Button::new(label)
                        .icon(&rune_kit::glyphs::CHECK)
                        .variant(if ready { ButtonVariant::Submit } else { ButtonVariant::Neutral })
                        .on_press(|s: &mut State| s.commit())
                        .build(k)
                        .key("commit"),
                ),
        )
}

pub fn view(s: &State, cx: &mut Cx<State>, t: &tok::Theme, layer: &mut Vec<El>) -> El {
    let k = style::kit(cx.system_dark());
    let mut left = col().key("changes-lists").w(s.widths.get(crate::layout::Pane::Changes)).self_stretch().min_h(0.0);
    if let Some(conflicts) = crate::operation::conflicts_section(s, &k, t, layer) {
        left = left.child(conflicts).child(style::hline());
    }
    let left = left
        .child(section(s, Side::Unstaged, &k, t, layer))
        .child(style::hline())
        .child(section(s, Side::Staged, &k, t, layer))
        .child(style::hline())
        .child(commit_box(s, &k, t).fill(style::panel()));
    let right = if let Some(m) = &s.in_progress.merge {
        crate::merge_view::view(s, m, &k, t)
    } else if s.selected_change.is_some() {
        detail::diff(s, &k, t)
    } else {
        let msg = if s.status.is_clean() && s.in_progress.files.is_empty() { "Nothing to commit, working tree clean" } else { "Select a file to see its changes" };
        col().key("changes-empty").grow(1.0).self_stretch().center().child(text(msg).font(style::BODY).color(style::faint()))
    };
    row()
        .key("changes")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(style::island(left))
        .child(crate::layout::grip(crate::layout::Pane::Changes))
        .child(style::island(right.self_stretch()))
}
