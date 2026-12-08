//! The commit list: one row per commit, newest first, with the branch graph down its left
//! edge and branch and tag labels before each message. Click a row or use the arrow keys to
//! select a commit.

use gitux_git::graph::GraphRow;
use gitux_git::{Label, LabelKind};
use rune::tok::{self, type_};
use rune::{Color, El, Key, LineCap, Path, ScrollSpec, Shape, canvas_with, col, el, oklch, row, text};

use crate::{State, format_time};

/// Every history row is this tall, so the graph's slices meet edge to edge.
const ROW_H: f32 = 26.0;
/// Horizontal space per graph lane.
const LANE_W: f32 = 14.0;
const DOT_R: f32 = 4.0;
const LINE_W: f32 = 2.0;

/// Lane colours, cycled by the graph's palette index.
fn lane_color(i: usize) -> Color {
    const HUES: [f32; 8] = [256.0, 150.0, 30.0, 300.0, 75.0, 200.0, 345.0, 110.0];
    oklch(0.72, 0.15, HUES[i % HUES.len()])
}

/// One row's slice of the graph: the halves of the edges through it and the commit's dot.
fn graph_cell(g: &GraphRow, width: usize, head: bool) -> El {
    let g = g.clone();
    canvas_with(move |[_, h], _| {
        let x = |col: usize| col as f32 * LANE_W + LANE_W / 2.0;
        let mid = h / 2.0;
        // An edge between two rows' centres is one cubic S-curve with its control points on the
        // row boundary; each row draws its half of it, split at the curve's midpoint.
        let mut s = Shape::new();
        for e in &g.up {
            let (xf, xt) = (x(e.from), x(e.to));
            let c = lane_color(e.color);
            s = if e.from == e.to {
                s.line([xt, 0.0], [xt, mid], LINE_W, LineCap::Butt, c)
            } else {
                let p = Path::new()
                    .move_to([(xf + xt) / 2.0, 0.0])
                    .cubic_to([(xf + 3.0 * xt) / 4.0, h / 8.0], [xt, h / 4.0], [xt, mid]);
                s.stroke_path(&p, LINE_W, LineCap::Butt, c)
            };
        }
        for e in &g.down {
            let (xf, xt) = (x(e.from), x(e.to));
            let c = lane_color(e.color);
            s = if e.from == e.to {
                s.line([xf, mid], [xf, h], LINE_W, LineCap::Butt, c)
            } else {
                let p = Path::new()
                    .move_to([xf, mid])
                    .cubic_to([xf, 3.0 * h / 4.0], [(3.0 * xf + xt) / 4.0, 7.0 * h / 8.0], [(xf + xt) / 2.0, h]);
                s.stroke_path(&p, LINE_W, LineCap::Butt, c)
            };
        }
        let (cx, c) = (x(g.node), lane_color(g.color));
        if head {
            // HEAD's commit is a ring, as Fork marks the checked-out commit.
            let r = DOT_R + 1.5;
            s = s.rounded_rect([cx - r, mid - r, 2.0 * r, 2.0 * r], r, c);
            let r = DOT_R - 1.0;
            s.rounded_rect([cx - r, mid - r, 2.0 * r, 2.0 * r], r, Color::WHITE)
        } else {
            s.rounded_rect([cx - DOT_R, mid - DOT_R, 2.0 * DOT_R, 2.0 * DOT_R], DOT_R, c)
        }
    })
    .w(width.max(1) as f32 * LANE_W)
    .h(ROW_H)
}

/// A branch or tag name in a pill before the message.
fn label_chip(l: &Label, t: &tok::Theme) -> El {
    let (fill, fg, font) = match l.kind {
        LabelKind::Branch { head: true } => (tok::accent(0, true).alpha(0.9), Color::WHITE, type_::SECTION),
        LabelKind::Branch { head: false } => (tok::accent(0, true).alpha(0.3), t.text, type_::LABEL),
        LabelKind::Remote => (t.control_off, t.text_secondary, type_::LABEL),
        LabelKind::Tag => (oklch(0.78, 0.15, 75.0).alpha(0.3), t.text, type_::LABEL),
    };
    row()
        .px(6.0)
        .h(18.0)
        .radius(4.0)
        .fill(fill)
        .items_center()
        .child(text(l.name.clone()).font(font).color(fg).truncate())
}

/// Column widths; the description column takes the rest.
const AUTHOR_W: f32 = 160.0;
const DATE_W: f32 = 150.0;
const ID_W: f32 = 80.0;

fn table_row(graph: El, cells: [El; 4]) -> El {
    let [desc, author, date, id] = cells;
    row()
        .w_full()
        .h(ROW_H)
        .px(12.0)
        .gap(12.0)
        .items_center()
        .child(graph)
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
    let graph_w = s.graph_width.max(1) as f32 * LANE_W;
    let header = table_row(el().w(graph_w), [head("DESCRIPTION"), head("AUTHOR"), head("DATE"), head("COMMIT")])
        .key("history-header");
    let head_id = s.commits.iter().find(|c| c.labels.iter().any(|l| l.kind == LabelKind::Branch { head: true }));
    let head_id = head_id.map(|c| c.id.as_str());

    let accent = tok::accent(0, true);
    let mut list = col().key("history-rows").w_full();
    for (i, c) in s.commits.iter().enumerate() {
        let selected = s.selected == Some(i);
        let (fg, dim) = if selected { (t.text, t.text) } else { (t.text, t.text_secondary) };
        let mut desc = row().w_full().gap(6.0).items_center();
        for l in &c.labels {
            desc = desc.child(label_chip(l, t));
        }
        desc = desc.child(col().grow(1.0).min_w(0.0).child(text(c.summary.clone()).font(type_::BODY).color(fg).truncate()));
        let graph = match s.graph.get(i) {
            Some(g) => graph_cell(g, s.graph_width, Some(c.id.as_str()) == head_id),
            None => el().w(graph_w),
        };
        let r = table_row(graph, [
            desc,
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
