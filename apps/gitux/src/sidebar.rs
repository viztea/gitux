//! The left column: repository name and current branch, the Local Changes and All Commits
//! pages, then local branches, remote branches and tags.
//!
//! Click a ref to jump to its commit. Double-click a local branch to check it out, a remote
//! branch to check it out as a tracking branch. Right-click a local branch or a stash for its
//! menu; double-click a stash to pop it.

use rune::tok::{self, type_};
use rune::{El, PointerPress, ScrollSpec, Tx, col, el, row, text};
use rune_kit::{Kit, MenuItem, context_menu};

use gitux_git::Stash;

use crate::confirm::Confirm;
use crate::{Page, State};

fn nav(s: &State, page: Page, label: &str, count: Option<usize>, t: &tok::Theme) -> El {
    let on = s.page == page;
    let key = match page {
        Page::Changes => "nav:changes",
        Page::History => "nav:history",
    };
    let mut item = row()
        .key(key)
        .w_full()
        .px(8.0)
        .py(5.0)
        .gap(8.0)
        .radius(5.0)
        .items_center()
        .on_press(move |s: &mut State| s.set_page(page))
        .child(
            col().grow(1.0).min_w(0.0).child(
                text(label.to_string()).font(if on { type_::TITLE } else { type_::BODY }).color(t.text).truncate(),
            ),
        );
    if let Some(n) = count.filter(|n| *n > 0) {
        item = item.child(
            row().px(6.0).h(18.0).radius(9.0).items_center().fill(tok::accent(0, true).alpha(0.35))
                .child(text(n.to_string()).font(type_::SECTION).color(t.text)),
        );
    }
    if on {
        item = item.fill(t.hover);
    }
    item
}

fn heading(label: &str, t: &tok::Theme) -> El {
    row().w_full().pt(14.0).pb(4.0).child(text(label.to_string()).font(type_::SECTION).color(t.text_secondary).truncate())
}

/// A ref's row: its name, a click jumps to its commit.
fn ref_row(key: String, name: &str, strong: bool, t: &tok::Theme) -> El {
    let target = name.to_string();
    row()
        .key(key)
        .w_full()
        .px(8.0)
        .py(4.0)
        .radius(5.0)
        .on_press_tx(move |s: &mut State, tx: &mut Tx| s.jump_to(&target, tx))
        .child(
            text(name.to_string())
                .font(if strong { type_::TITLE } else { type_::BODY })
                .color(if strong { t.text } else { t.text_secondary })
                .truncate(),
        )
}

fn branch_row(s: &State, name: &str, is_head: bool, k: &Kit, t: &tok::Theme, layer: &mut Vec<El>) -> El {
    let mut item = ref_row(format!("branch:{name}"), name, is_head, t);
    if is_head {
        item = item.fill(t.hover);
    } else {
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

fn stash_row(s: &State, stash: &Stash, k: &Kit, t: &tok::Theme, layer: &mut Vec<El>) -> El {
    let i = stash.index;
    let item = row()
        .key(format!("stash:{i}"))
        .w_full()
        .px(8.0)
        .py(4.0)
        .radius(5.0)
        .on_double_press(move |s: &mut State| {
            s.run(|r| r.stash_pop(i));
        })
        .on_secondary_press(move |s: &mut State, at: PointerPress, _: &mut Tx| s.stash_menu = Some((i, at)))
        .child(text(stash.message.clone()).font(type_::BODY).color(t.text_secondary).truncate());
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

pub fn view(s: &State, k: &Kit, t: &tok::Theme, layer: &mut Vec<El>) -> El {
    let shell = col().key("sidebar").w(240.0).h_full().min_h(0.0).gap(4.0).padding(12.0).fill(t.card)
        .child(text(s.name.clone()).font(type_::TITLE).color(t.text).truncate());
    if s.error.is_some() {
        return shell;
    }
    let head_line = match &s.head {
        Some(b) => b.clone(),
        None => "detached HEAD".into(),
    };
    let changed = s.status.staged.len() + s.status.unstaged.len();

    let mut refs = col().key("refs").w_full().gap(2.0).child(heading("BRANCHES", t));
    for b in &s.branches {
        refs = refs.child(branch_row(s, &b.name, b.is_head, k, t, layer));
    }
    if !s.remotes.is_empty() {
        refs = refs.child(heading("REMOTES", t));
        for r in &s.remotes {
            let n = r.clone();
            refs = refs.child(ref_row(format!("remote:{r}"), r, false, t).on_double_press(move |s: &mut State| {
                s.run(|repo| repo.checkout_remote(&n));
            }));
        }
    }
    if !s.stashes.is_empty() {
        refs = refs.child(heading("STASHES", t));
        for stash in &s.stashes {
            refs = refs.child(stash_row(s, stash, k, t, layer));
        }
    }
    if !s.tags.is_empty() {
        refs = refs.child(heading("TAGS", t));
        for tag in &s.tags {
            refs = refs.child(ref_row(format!("tag:{tag}"), tag, false, t));
        }
    }

    shell
        .child(text(head_line).font(type_::LABEL).color(t.text_secondary).truncate())
        .child(el().h(12.0))
        .child(nav(s, Page::Changes, "Local Changes", Some(changed), t))
        .child(nav(s, Page::History, "All Commits", None, t))
        .child(col().grow(1.0).min_h(0.0).w_full().scroll(ScrollSpec { stick_bottom: false }).child(refs))
}
