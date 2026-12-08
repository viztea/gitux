//! The left column: repository name and current branch, the Local Changes and All Commits
//! pages, and the local branch list. Double-click a branch to check it out.

use rune::tok::{self, type_};
use rune::{El, ScrollSpec, col, el, row, text};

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

pub fn view(s: &State, t: &tok::Theme) -> El {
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

    let mut branches = col().key("branches").gap(2.0);
    for b in &s.branches {
        let label = text(b.name.clone())
            .font(if b.is_head { type_::TITLE } else { type_::BODY })
            .color(if b.is_head { t.text } else { t.text_secondary })
            .truncate();
        let name = b.name.clone();
        let mut item = row()
            .key(format!("branch:{}", b.name))
            .w_full()
            .px(8.0)
            .py(4.0)
            .radius(5.0)
            .child(label);
        if b.is_head {
            item = item.fill(t.hover);
        } else {
            item = item.on_double_press(move |s: &mut State| {
                let name = name.clone();
                s.run(|r| r.checkout(&name));
            });
        }
        branches = branches.child(item);
    }

    shell
        .child(text(head_line).font(type_::LABEL).color(t.text_secondary).truncate())
        .child(el().h(12.0))
        .child(nav(s, Page::Changes, "Local Changes", Some(changed), t))
        .child(nav(s, Page::History, "All Commits", None, t))
        .child(el().h(12.0))
        .child(text("BRANCHES").font(type_::SECTION).color(t.text_secondary).truncate())
        .child(col().grow(1.0).min_h(0.0).w_full().scroll(ScrollSpec { stick_bottom: false }).child(branches))
}
