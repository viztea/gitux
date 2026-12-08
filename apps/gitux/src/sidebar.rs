//! The left column: repository name, current branch and the local branch list.

use rune::tok::{self, type_};
use rune::{El, ScrollSpec, col, el, row, text};

use crate::State;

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
    let mut branches = col().key("branches").gap(2.0);
    for b in &s.branches {
        let label = text(b.name.clone())
            .font(if b.is_head { type_::TITLE } else { type_::BODY })
            .color(if b.is_head { t.text } else { t.text_secondary })
            .truncate();
        let mut item = row().key(format!("branch:{}", b.name)).w_full().px(8.0).py(4.0).radius(5.0).child(label);
        if b.is_head {
            item = item.fill(t.hover);
        }
        branches = branches.child(item);
    }

    shell
        .child(text(head_line).font(type_::LABEL).color(t.text_secondary).truncate())
        .child(el().h(12.0))
        .child(text("BRANCHES").font(type_::SECTION).color(t.text_secondary).truncate())
        .child(col().grow(1.0).min_h(0.0).w_full().scroll(ScrollSpec { stick_bottom: false }).child(branches))
}
