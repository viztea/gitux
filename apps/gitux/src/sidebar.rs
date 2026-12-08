//! The left column: repository name and current branch, the Local Changes and All Commits
//! pages, then local branches, remote branches and tags.
//!
//! Click a ref to jump to its commit. Double-click a local branch to check it out, a remote
//! branch to check it out as a tracking branch. Right-click a local branch or a stash for its
//! menu; double-click a stash to pop it.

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
        .px(GUTTER)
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
        item = item.child(text(n.to_string()).font(style::MONO_SMALL).color(style::accent()));
    }
    if on {
        item = style::selected(item);
    }
    item
}

fn heading(label: &str, n: usize) -> El {
    row()
        .w_full()
        .h(ROW_H)
        .mt(8.0)
        .px(GUTTER)
        .gap(ICON_GAP)
        .items_center()
        .child(style::label(label))
        .child(el().grow(1.0))
        .child(style::count(n))
}

/// The icon column at the start of a ref row, so names line up under the page labels.
fn slot(content: Option<El>) -> El {
    let cell = el().w(ICON).h(ROW_H).center();
    match content {
        Some(c) => cell.child(c),
        None => cell,
    }
}

/// A ref's row: its name, a click jumps to its commit. The checked-out branch is bold, with a
/// check in its icon column.
fn ref_row(key: String, name: &str, strong: bool, t: &tok::Theme) -> El {
    let target = name.to_string();
    let mark = strong.then(|| rune::icon(&rune_kit::glyphs::CHECK_SMALL, ICON).color(style::accent()));
    row()
        .key(key)
        .w_full()
        .h(ROW_H)
        .px(GUTTER)
        .gap(ICON_GAP)
        .items_center()
        .on_press_tx(move |s: &mut State, tx: &mut Tx| s.jump_to(&target, tx))
        .child(slot(mark))
        .child(
            col().grow(1.0).min_w(0.0).child(
                text(name.to_string())
                    .font(if strong { style::STRONG } else { style::BODY })
                    .color(if strong { t.text } else { style::dim() })
                    .truncate(),
            ),
        )
}

fn branch_row(s: &State, name: &str, is_head: bool, k: &Kit, t: &tok::Theme, layer: &mut Vec<El>) -> El {
    let mut item = ref_row(format!("branch:{name}"), name, is_head, t);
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
    let (n1, n2, n3) = (name.to_string(), name.to_string(), name.to_string());
    let current = s.head.clone().unwrap_or_else(|| "HEAD".into());
    context_menu(format!("branch-menu:{name}"), item, point)
        .item(MenuItem::new(format!("Check Out {name}")).key("menu:checkout").on_select(move |s: &mut State| {
            s.branch_menu = None;
            s.run(|r| r.checkout(&n1));
        }))
        .item(MenuItem::new(format!("Merge {name} into {current}")).key("menu:merge").on_select(move |s: &mut State| {
            s.branch_menu = None;
            s.run(|r| r.merge(&n2));
        }))
        .item(MenuItem::new(format!("Delete {name}")).key("menu:delete").danger(true).on_select(move |s: &mut State| {
            s.branch_menu = None;
            s.run(|r| r.delete_branch(&n3));
        }))
        .on_close(|s: &mut State| s.branch_menu = None)
        .build(k, layer)
}

fn stash_row(s: &State, stash: &Stash, k: &Kit, layer: &mut Vec<El>) -> El {
    let i = stash.index;
    let item = row()
        .key(format!("stash:{i}"))
        .w_full()
        .h(ROW_H)
        .px(GUTTER)
        .gap(ICON_GAP)
        .items_center()
        .on_double_press(move |s: &mut State| {
            s.run(|r| r.stash_pop(i));
        })
        .on_secondary_press(move |s: &mut State, at: PointerPress, _: &mut Tx| s.stash_menu = Some((i, at)))
        .child(slot(Some(text(format!("{i}")).font(style::MONO_SMALL).color(style::faint()))))
        .child(col().grow(1.0).min_w(0.0).child(text(stash.message.clone()).font(style::BODY).color(style::dim()).truncate()));
    let point = s.stash_menu.filter(|(n, _)| *n == i).map(|(_, at)| at);
    if point.is_none() {
        return item;
    }
    let dropped = stash.clone();
    context_menu(format!("stash-menu:{i}"), item, point)
        .item(MenuItem::new("Apply Stash").key("menu:stash-apply").on_select(move |s: &mut State| {
            s.stash_menu = None;
            s.run(|r| r.stash_apply(i));
        }))
        .item(MenuItem::new("Pop Stash").key("menu:stash-pop").on_select(move |s: &mut State| {
            s.stash_menu = None;
            s.run(|r| r.stash_pop(i));
        }))
        .item(MenuItem::new("Drop Stash…").key("menu:stash-drop").danger(true).on_select(move |s: &mut State| {
            s.stash_menu = None;
            s.confirm = Some(Confirm::DropStash(dropped.clone()));
        }))
        .on_close(|s: &mut State| s.stash_menu = None)
        .build(k, layer)
}

/// The repository name and current branch above the sidebar: the repository switcher.
pub fn title(s: &State, k: &Kit, t: &tok::Theme, layer: &mut Vec<El>) -> El {
    let title = row()
        .key("sidebar-title")
        .w_full()
        .h(style::BAR_H)
        .px(GUTTER)
        .gap(ICON_GAP)
        .items_center()
        .child(col().grow(1.0).min_w(0.0).child(text(s.name.clone()).font(style::STRONG).color(t.text).truncate()));
    if s.error.is_some() {
        return crate::repos::switcher(s, title, k, layer);
    }
    let head_line = match &s.head {
        Some(b) => b.clone(),
        None => "detached HEAD".into(),
    };
    let branch = row()
        .gap(4.0)
        .items_center()
        .child(rune::icon(&icons::BRANCH, 12.0).color(style::faint()))
        .child(text(head_line).font(style::MONO_SMALL).color(style::dim()).truncate());
    crate::repos::switcher(s, title.child(branch), k, layer)
}

/// The sidebar island's width; the title above it matches.
pub const SIDEBAR_W: f32 = 220.0;

pub fn view(s: &State, k: &Kit, t: &tok::Theme, layer: &mut Vec<El>) -> El {
    let shell = col().key("sidebar").w(SIDEBAR_W).h_full().min_h(0.0);
    if s.error.is_some() {
        return shell;
    }
    let changed = s.status.staged.len() + s.status.unstaged.len();

    let mut refs = col().key("refs").w_full().pb(12.0).child(heading("Branches", s.branches.len()));
    for b in &s.branches {
        refs = refs.child(branch_row(s, &b.name, b.is_head, k, t, layer));
    }
    if !s.remotes.is_empty() {
        refs = refs.child(heading("Remotes", s.remotes.len()));
        for r in &s.remotes {
            let n = r.clone();
            refs = refs.child(ref_row(format!("remote:{r}"), r, false, t).on_double_press(move |s: &mut State| {
                s.run(|repo| repo.checkout_remote(&n));
            }));
        }
    }
    if !s.stashes.is_empty() {
        refs = refs.child(heading("Stashes", s.stashes.len()));
        for stash in &s.stashes {
            refs = refs.child(stash_row(s, stash, k, layer));
        }
    }
    if !s.tags.is_empty() {
        refs = refs.child(heading("Tags", s.tags.len()));
        for tag in &s.tags {
            refs = refs.child(ref_row(format!("tag:{tag}"), tag, false, t));
        }
    }

    shell
        .child(el().h(4.0))
        .child(nav(s, Page::Changes, "Local Changes", Some(changed), t))
        .child(nav(s, Page::History, "All Commits", None, t))
        .child(el().h(4.0))
        .child(style::hline())
        .child(col().grow(1.0).min_h(0.0).w_full().scroll(ScrollSpec { stick_bottom: false }).child(refs))
}
