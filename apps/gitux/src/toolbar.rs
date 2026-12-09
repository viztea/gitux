//! The bar across the top of the main area: labelled buttons for Fetch, Pull and Push (each
//! opens its options, see `refs_menu`; Pull and Push show how many commits they would move),
//! then Branch and Stash, and what's running. New Branch opens a name field under it, Stash a
//! message field. It is `BAR_H` tall, as the sidebar's title is, so their rules meet.

use gitux_git::RemoteOp;
use rune::tok;
use rune::{El, Key, TextEdit, col, el, row, text, text_input};
use rune_kit::{Button, ButtonVariant, Kit};

use crate::State;
use crate::{icons, style};

/// A toolbar button: icon and label, with `count` in a pill after them. Pressed while its
/// popover or field is open; faded while a remote command runs.
fn tool(key: &str, icon: &'static rune::Icon, label: &str, help: &str, count: Option<(usize, &str)>, pressed: bool, faded: bool) -> El {
    let ink = if pressed { style::text() } else { style::dim() };
    let mut b = row()
        .key(key.to_string())
        .h(26.0)
        .px(8.0)
        .gap(6.0)
        .items_center()
        .radius(4.0)
        .help(help.to_string())
        .hover(style::raised())
        .press(style::line())
        // Buttons follow labels of fractional width; snapping each one whole keeps its icon on
        // the pixel grid instead of straddling two columns.
        .paint_contained_self()
        .child(rune::icon(icon, style::ICON).color(ink))
        .child(text(label.to_string()).font(style::BODY).color(ink));
    if pressed {
        b = b.fill(style::raised());
    }
    if let Some((n, key)) = count {
        b = b.child(
            row()
                .key(key.to_string())
                .h(16.0)
                .px(5.0)
                .radius(8.0)
                .items_center()
                .fill(style::accent())
                .child(text(n.to_string()).font(style::MONO_SMALL).color(style::bg())),
        );
    }
    b.opacity(if faded { 0.45 } else { 1.0 })
}

fn op_button(s: &State, op: RemoteOp, k: &Kit, layer: &mut Vec<El>) -> El {
    let (icon, label, help, key, badge) = match op {
        RemoteOp::Fetch => (&icons::FETCH, "Fetch", "Fetch from remotes…", "op:fetch", ""),
        RemoteOp::Pull => (&icons::PULL, "Pull", "Pull into the current branch…", "op:pull", "badge:pull"),
        RemoteOp::Push => (&icons::PUSH, "Push", "Push the current branch…", "op:push", "badge:push"),
    };
    let which = crate::refs_menu::popover_for(op);
    let count = crate::refs_menu::op_count(s, op).map(|n| (n, badge));
    let button = tool(key, icon, label, help, count, s.refs_ui.popover == Some(which), s.op.is_some())
        .on_press(move |s: &mut State| s.toggle_popover(which));
    crate::refs_menu::op_trigger(s, op, button, k, layer)
}

fn divider() -> El {
    el().w(1.0).h(16.0).mx(6.0).fill(style::line())
}

/// A field bar under the toolbar, laid out like the search strip: the action's icon on the
/// gutter, the field's text at the indent, then the action and a close button. The accent bar
/// on its left marks it as the mode the window is in.
fn field_bar(key: &str, icon: &'static rune::Icon, field: El, action: El, close: El) -> El {
    row()
        .key(key.to_string())
        .w_full()
        .h(style::STRIP_H + 4.0)
        .pl(style::GUTTER)
        .pr(style::EDGE)
        .gap(style::ICON_GAP)
        .items_center()
        .fill(style::accent().alpha(0.06))
        .border_sides([0.0, 0.0, 0.0, 2.0], style::accent())
        .child(style::glyph(icon, style::accent()))
        .child(field)
        .child(action)
        .child(close)
}

fn field(edit: El) -> El {
    edit.grow(1.0)
}

fn close(key: &str, k: &Kit, f: fn(&mut State)) -> El {
    style::icon_button(&rune_kit::glyphs::CLOSE, "Cancel").on_press(f).build(k).key(key.to_string())
}

fn new_branch_bar(edit: &TextEdit, k: &Kit, t: &tok::Theme) -> El {
    let input = text_input(edit, style::BODY)
        .key("new-branch-name")
        .label("New branch name")
        .placeholder("New branch name, from HEAD", style::faint())
        .color(t.text)
        .on_edit(|s: &mut State| s.new_branch.get_or_insert_with(TextEdit::default))
        .on_submit(|s: &mut State, _| s.create_branch())
        .on_key_preview(|s: &mut State, k, _| {
            if k.key == Key::Escape {
                s.new_branch = None;
                return true;
            }
            false
        });
    let create = Button::new("Create and Check Out")
        .variant(ButtonVariant::Submit)
        .on_press(|s: &mut State| s.create_branch())
        .build(k)
        .key("new-branch-create");
    field_bar("new-branch-bar", &icons::BRANCH, field(input), create, close("new-branch-cancel", k, |s| s.new_branch = None))
}

fn stash_bar(edit: &TextEdit, k: &Kit, t: &tok::Theme) -> El {
    let input = text_input(edit, style::BODY)
        .key("stash-message")
        .label("Stash message")
        .placeholder("Stash message (optional); untracked files are included", style::faint())
        .color(t.text)
        .on_edit(|s: &mut State| s.stash_message.get_or_insert_with(TextEdit::default))
        .on_submit(|s: &mut State, _| s.stash())
        .on_key_preview(|s: &mut State, k, _| {
            if k.key == Key::Escape {
                s.stash_message = None;
                return true;
            }
            false
        });
    let save = Button::new("Stash All")
        .variant(ButtonVariant::Submit)
        .on_press(|s: &mut State| s.stash())
        .build(k)
        .key("stash-save");
    field_bar("stash-bar", &icons::STASH, field(input), save, close("stash-cancel", k, |s| s.stash_message = None))
}

pub fn view(s: &State, k: &Kit, t: &tok::Theme, layer: &mut Vec<El>) -> El {
    let progress = match crate::refs_menu::progress(s) {
        Some(label) => row()
            .key("op-progress")
            .gap(6.0)
            .items_center()
            .child(el().size(6.0, 6.0).radius(3.0).fill(style::accent()))
            .child(text(label).font(style::SMALL).color(style::dim())),
        None => el(),
    };
    // Branch opens the branch list: switch, check out a remote branch, or start a new one.
    let branch = tool("branch-switcher", &icons::BRANCH, "Branch", "Switch or create a branch", None, s.branch_picker.is_some() || s.new_branch.is_some(), false)
        .child(rune::icon(&rune_kit::glyphs::CHEVRON_DOWN, 10.0).color(style::faint()))
        .on_press(|s: &mut State| s.toggle_branch_picker());
    let new_branch = crate::branch_picker::view(s, branch, k, layer);
    let stash = tool("stash", &icons::STASH, "Stash", "Stash every change", None, s.stash_message.is_some(), false)
        .on_press(|s: &mut State| {
            if s.stash_message.take().is_none() {
                let mut e = TextEdit::default();
                e.focused = true;
                s.new_branch = None;
                s.stash_message = Some(e);
            }
        });
    let bar = row()
        .key("toolbar")
        .w_full()
        .h(style::BAR_H)
        // The first button's box starts on the tab's and the sidebar island's left edge.
        .pl(0.0)
        .pr(style::GUTTER)
        .gap(2.0)
        .items_center()
        .child(op_button(s, RemoteOp::Fetch, k, layer))
        .child(op_button(s, RemoteOp::Pull, k, layer))
        .child(op_button(s, RemoteOp::Push, k, layer))
        .child(divider())
        .child(new_branch)
        .child(stash)
        .child(el().grow(1.0))
        .child(progress);
    if let Some(edit) = &s.new_branch {
        return col().w_full().gap(style::GAP).child(bar).child(style::island(new_branch_bar(edit, k, t)));
    }
    if let Some(edit) = &s.stash_message {
        return col().w_full().gap(style::GAP).child(bar).child(style::island(stash_bar(edit, k, t)));
    }
    bar
}
