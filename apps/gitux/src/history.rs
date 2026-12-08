//! The commit list: one row per commit, newest first. Click a row or use the arrow keys to
//! select a commit.

use rune::tok::{self, type_};
use rune::{El, Key, ScrollSpec, col, el, row, text};

use crate::{State, format_time};

/// Column widths; the description column takes the rest.
const AUTHOR_W: f32 = 160.0;
const DATE_W: f32 = 150.0;
const ID_W: f32 = 80.0;

fn table_row(cells: [El; 4]) -> El {
    let [desc, author, date, id] = cells;
    row()
        .w_full()
        .px(12.0)
        .py(5.0)
        .gap(12.0)
        .items_center()
        .child(col().grow(1.0).min_w(0.0).child(desc))
        .child(col().w(AUTHOR_W).child(author))
        .child(col().w(DATE_W).child(date))
        .child(col().w(ID_W).child(id))
}

fn row_key(id: &str) -> String {
    format!("commit:{id}")
}

pub fn view(s: &State, t: &tok::Theme) -> El {
    if let Some(err) = &s.error {
        return col().key("history").grow(1.0).w_full().center().padding(24.0)
            .child(text(err.clone()).font(type_::BODY).color(t.text_secondary));
    }
    if s.commits.is_empty() {
        return col().key("history").grow(1.0).w_full().center()
            .child(text("No commits yet").font(type_::BODY).color(t.text_secondary));
    }

    let head = |label: &str| text(label.to_string()).font(type_::SECTION).color(t.text_secondary).truncate();
    let header = table_row([head("DESCRIPTION"), head("AUTHOR"), head("DATE"), head("COMMIT")]).key("history-header");

    let accent = tok::accent(0, true);
    let mut list = col().key("history-rows").w_full();
    for (i, c) in s.commits.iter().enumerate() {
        let selected = s.selected == Some(i);
        let (fg, dim) = if selected { (t.text, t.text) } else { (t.text, t.text_secondary) };
        let r = table_row([
            text(c.summary.clone()).font(type_::BODY).color(fg).truncate(),
            text(c.author.clone()).font(type_::BODY).color(dim).truncate(),
            text(format_time(c.time)).font(type_::BODY).color(dim).truncate(),
            text(c.short_id().to_string()).font(type_::BODY.mono()).color(dim).truncate(),
        ])
        .key(row_key(&c.id))
        .on_press(move |s: &mut State| s.select(i));
        let r = if selected {
            r.fill(accent.alpha(0.35))
        } else if i % 2 == 1 {
            r.fill(t.hover)
        } else {
            r
        };
        list = list.child(r);
    }

    let rows = col()
        .key("history-scroll")
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .scroll(ScrollSpec { stick_bottom: false })
        .focusable(true)
        .on_key(|s: &mut State, k, tx| {
            let delta = match k.key {
                Key::Up => -1,
                Key::Down => 1,
                _ => return false,
            };
            s.step(delta);
            if let Some(c) = s.selected.and_then(|i| s.commits.get(i)) {
                tx.scroll_into_view(row_key(&c.id));
            }
            true
        })
        .child(list);

    col()
        .key("history")
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .child(header)
        .child(el().w_full().h(1.0).fill(t.separator))
        .child(rows)
}
