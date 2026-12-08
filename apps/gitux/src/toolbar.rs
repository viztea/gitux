//! The bar across the top of the main area: Fetch, Pull and Push, New Branch, and what's
//! running. New Branch opens a name field under it, Stash a message field.

use gitux_git::RemoteOp;
use rune::tok::{self, type_};
use rune::{El, Key, TextEdit, col, el, row, text, text_input};
use rune_kit::{Button, ButtonVariant, Kit};

use crate::State;

fn op_button(s: &State, op: RemoteOp, label: &str, key: &str, k: &Kit) -> El {
    let busy = s.op.is_some();
    Button::new(label)
        .variant(ButtonVariant::Ghost)
        .help(match op {
            RemoteOp::Fetch => "Fetch every remote",
            RemoteOp::Pull => "Pull the current branch",
            RemoteOp::Push => "Push the current branch",
        })
        .on_press(move |s: &mut State| s.start_op(op))
        .build(k)
        .key(key.to_string())
        .opacity(if busy { 0.5 } else { 1.0 })
}

fn new_branch_bar(edit: &TextEdit, k: &Kit, t: &tok::Theme) -> El {
    let field = text_input(edit, type_::BODY)
        .key("new-branch-name")
        .label("New branch name")
        .placeholder("New branch name", t.text_secondary)
        .color(t.text)
        .grow(1.0)
        .px(10.0)
        .py(6.0)
        .radius(6.0)
        .fill(t.card)
        .on_edit(|s: &mut State| s.new_branch.get_or_insert_with(TextEdit::default))
        .on_submit(|s: &mut State, _| s.create_branch())
        .on_key(|s: &mut State, k, _| {
            if k.key == Key::Escape {
                s.new_branch = None;
                return true;
            }
            false
        });
    row()
        .key("new-branch-bar")
        .w_full()
        .px(12.0)
        .py(8.0)
        .gap(8.0)
        .items_center()
        .child(text("Branch from HEAD:").font(type_::LABEL).color(t.text_secondary))
        .child(field)
        .child(
            Button::new("Create and Check Out")
                .variant(ButtonVariant::Submit)
                .on_press(|s: &mut State| s.create_branch())
                .build(k)
                .key("new-branch-create"),
        )
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut State| s.new_branch = None)
                .build(k)
                .key("new-branch-cancel"),
        )
}

fn stash_bar(edit: &TextEdit, k: &Kit, t: &tok::Theme) -> El {
    let field = text_input(edit, type_::BODY)
        .key("stash-message")
        .label("Stash message")
        .placeholder("Stash message (optional)", t.text_secondary)
        .color(t.text)
        .grow(1.0)
        .px(10.0)
        .py(6.0)
        .radius(6.0)
        .fill(t.card)
        .on_edit(|s: &mut State| s.stash_message.get_or_insert_with(TextEdit::default))
        .on_submit(|s: &mut State, _| s.stash())
        .on_key(|s: &mut State, k, _| {
            if k.key == Key::Escape {
                s.stash_message = None;
                return true;
            }
            false
        });
    row()
        .key("stash-bar")
        .w_full()
        .px(12.0)
        .py(8.0)
        .gap(8.0)
        .items_center()
        .child(text("Stash all changes:").font(type_::LABEL).color(t.text_secondary))
        .child(field)
        .child(
            Button::new("Stash")
                .variant(ButtonVariant::Submit)
                .on_press(|s: &mut State| s.stash())
                .build(k)
                .key("stash-save"),
        )
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut State| s.stash_message = None)
                .build(k)
                .key("stash-cancel"),
        )
}

pub fn view(s: &State, k: &Kit, t: &tok::Theme) -> El {
    let progress = match &s.op {
        Some((op, _)) => text(op.progress()).font(type_::LABEL).color(t.text_secondary),
        None => el(),
    };
    let bar = row()
        .key("toolbar")
        .w_full()
        .h(44.0)
        .px(8.0)
        .gap(4.0)
        .items_center()
        .child(op_button(s, RemoteOp::Fetch, "Fetch", "op:fetch", k))
        .child(op_button(s, RemoteOp::Pull, "Pull", "op:pull", k))
        .child(op_button(s, RemoteOp::Push, "Push", "op:push", k))
        .child(el().w(1.0).h(20.0).mx(6.0).fill(t.separator))
        .child(
            Button::new("New Branch")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut State| {
                    let mut e = TextEdit::default();
                    e.focused = true;
                    s.stash_message = None;
                    s.new_branch = Some(e);
                })
                .build(k)
                .key("new-branch"),
        )
        .child(
            Button::new("Stash")
                .variant(ButtonVariant::Ghost)
                .help("Stash every change, untracked files included")
                .on_press(|s: &mut State| {
                    let mut e = TextEdit::default();
                    e.focused = true;
                    s.new_branch = None;
                    s.stash_message = Some(e);
                })
                .build(k)
                .key("stash"),
        )
        .child(el().grow(1.0))
        .child(progress);
    if let Some(edit) = &s.new_branch {
        return col().w_full().child(bar).child(new_branch_bar(edit, k, t));
    }
    if let Some(edit) = &s.stash_message {
        return col().w_full().child(bar).child(stash_bar(edit, k, t));
    }
    bar
}
