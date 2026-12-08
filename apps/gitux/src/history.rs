//! The commit list: one row per commit, newest first, with the branch graph down its left
//! edge and branch and tag labels before each message. Click a row or use the arrow keys to
//! select a commit.

use gitux_git::graph::GraphRow;
use gitux_git::{CommitSummary, Label, LabelKind};
use rune::tok;
use rune_kit::Kit;
use rune::{Color, El, Key, text_input, LineCap, Path, ScrollSpec, Shape, canvas_with, col, el, oklch, row, text};

use crate::layout::{self, Column, Layout};
use crate::style;
use crate::{State, format_time};

/// Horizontal space per graph lane. Rows are all `ROW_H` tall, so the graph's slices meet edge
/// to edge.
const LANE_W: f32 = 12.0;
const DOT_R: f32 = 3.5;
const LINE_W: f32 = 1.5;

/// Lane colours, cycled by the graph's palette index.
fn lane_color(i: usize) -> Color {
    const HUES: [f32; 8] = [256.0, 150.0, 30.0, 300.0, 75.0, 200.0, 345.0, 110.0];
    oklch(0.72, 0.15, HUES[i % HUES.len()])
}

/// One row's slice of the graph: the halves of the edges through it and the commit's dot.
fn graph_cell(g: &GraphRow, width: usize, head: bool, row_h: f32) -> El {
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
            let r = DOT_R + 1.0;
            s = s.rounded_rect([cx - r, mid - r, 2.0 * r, 2.0 * r], r, c);
            let r = DOT_R - 0.5;
            s.rounded_rect([cx - r, mid - r, 2.0 * r, 2.0 * r], r, style::bg())
        } else {
            s.rounded_rect([cx - DOT_R, mid - DOT_R, 2.0 * DOT_R, 2.0 * DOT_R], DOT_R, c)
        }
    })
    .w(width.max(1) as f32 * LANE_W)
    .h(row_h)
}

/// A branch or tag name in an outlined tag before the message; HEAD's branch is solid.
fn label_chip(l: &Label) -> El {
    let tag = oklch(0.80, 0.13, 80.0);
    let (fill, edge, fg) = match l.kind {
        LabelKind::Branch { head: true } => (style::accent(), style::accent(), oklch(0.14, 0.01, 260.0)),
        LabelKind::Branch { head: false } => (style::accent().alpha(0.12), style::accent().alpha(0.7), style::text()),
        LabelKind::Remote => (Color::TRANSPARENT, style::line(), style::dim()),
        LabelKind::Tag => (tag.alpha(0.10), tag.alpha(0.7), tag),
    };
    row()
        .px(5.0)
        .h(16.0)
        .radius(2.0)
        .fill(fill)
        .border(1.0, edge)
        .items_center()
        .child(text(l.name.clone()).font(style::SMALL).color(fg).truncate())
}

/// Column widths; the description column takes the rest.
const AUTHOR_W: f32 = 150.0;
const DATE_W: f32 = 118.0;
const ID_W: f32 = 64.0;

/// One table row: the layout's columns in order, each made by `cell`.
fn table_row(layout: &Layout, h: f32, mut cell: impl FnMut(Column) -> Option<El>) -> El {
    let mut r = row().w_full().h(h).px(style::GUTTER).gap(style::GUTTER).items_center();
    for c in layout.shown() {
        let Some(content) = cell(c) else { continue };
        r = r.child(match c {
            Column::Graph => content,
            Column::Description => col().grow(1.0).min_w(0.0).child(content),
            Column::Author => col().w(AUTHOR_W).child(content),
            Column::Date => col().w(DATE_W).child(content),
            Column::Commit => col().w(ID_W).child(content),
        });
    }
    r
}

impl State {
    /// Indices into `commits` of the rows the search leaves showing: those whose message,
    /// author, hash or ref names contain every word of the query, ignoring case.
    pub(crate) fn visible(&self) -> Vec<usize> {
        let query = self.search.text.to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        if words.is_empty() {
            return (0..self.commits.len()).collect();
        }
        let matches = |c: &CommitSummary| {
            let mut hay = format!("{}\n{}\n{}", c.summary, c.author, c.id).to_lowercase();
            for l in &c.labels {
                hay.push('\n');
                hay.push_str(&l.name.to_lowercase());
            }
            words.iter().all(|w| hay.contains(w))
        };
        self.commits.iter().enumerate().filter(|(_, c)| matches(c)).map(|(i, _)| i).collect()
    }
}

/// The search field over the history, with how many commits match.
fn search_bar(s: &State, shown: usize, t: &tok::Theme, k: &Kit, layer: &mut Vec<El>) -> El {
    let field = text_input(&s.search, style::BODY)
        .key("search")
        .label("Search commits")
        .placeholder("Search message, author, hash or branch", style::faint())
        .color(t.text)
        .grow(1.0)
        .on_edit(|s: &mut State| &mut s.search)
        .on_key_preview(|s: &mut State, k, _| {
            if k.key == Key::Escape {
                s.search = Default::default();
                return true;
            }
            if k.key == Key::Enter || k.key == Key::Down {
                s.step(if s.selected.is_some() { 1 } else { 0 });
                return true;
            }
            false
        });
    let mut bar = row()
        .key("search-bar")
        .w_full()
        .h(style::STRIP_H)
        .pl(style::GUTTER)
        .pr(style::EDGE)
        .gap(style::ICON_GAP)
        .items_center()
        .fill(style::bg())
        .child(style::glyph(&crate::icons::SEARCH, style::faint()))
        .child(field);
    if !s.search.text.trim().is_empty() {
        bar = bar.child(text(format!("{shown} of {}", s.commits.len())).font(style::MONO_SMALL).color(style::faint()));
    }
    bar.child(layout::button(s, k, layer))
}

fn row_key(id: &str) -> String {
    format!("commit:{id}")
}

pub fn view(s: &State, t: &tok::Theme, k: &Kit, layer: &mut Vec<El>) -> El {
    if let Some(err) = &s.error {
        return col().key("history").grow(1.0).w_full().center().padding(24.0)
            .child(text(err.clone()).font(style::BODY).color(t.text_secondary));
    }
    if s.commits.is_empty() {
        return col().key("history").grow(1.0).w_full().center()
            .child(text("No commits yet").font(style::BODY).color(t.text_secondary));
    }

    let head = style::label;
    let shown = s.visible();
    let filtered = shown.len() != s.commits.len();
    // A filtered list has no graph, so its column shrinks to a sliver.
    let graph_w = if filtered { 0.0 } else { s.graph_width.max(1) as f32 * LANE_W };
    let row_h = s.layout.row_h();
    let header = table_row(&s.layout, style::STRIP_H, |c| match c {
        Column::Graph => (!filtered).then(|| el().w(graph_w)),
        c => Some(head(c.name())),
    })
        .key("history-header")
        .h(style::STRIP_H)
        .fill(style::panel());
    let head_id = s.commits.iter().find(|c| c.labels.iter().any(|l| l.kind == LabelKind::Branch { head: true }));
    let head_id = head_id.map(|c| c.id.as_str());

    let mut list = col().key("history-rows").w_full();
    if shown.is_empty() {
        list = list.child(row().h(row_h).px(12.0).items_center().child(text("No matching commits").font(style::BODY).color(style::faint())));
    }
    for (n, &i) in shown.iter().enumerate() {
        let c = &s.commits[i];
        let selected = s.selected == Some(i);
        let (fg, dim) = if selected { (t.text, t.text) } else { (t.text, t.text_secondary) };
        let mut desc = row().key(format!("desc:{}", c.id)).w_full().gap(4.0).items_center();
        for l in &c.labels {
            desc = desc.child(label_chip(l));
        }
        desc = desc.child(
            col().grow(1.0).min_w(0.0).pl(2.0).child(text(c.summary.clone()).font(style::BODY).color(fg).truncate()),
        );
        let mut desc = Some(desc);
        let r = table_row(&s.layout, row_h, |col| match col {
            // The graph only joins up when every row shows.
            Column::Graph => {
                s.graph.get(i).filter(|_| !filtered).map(|g| graph_cell(g, s.graph_width, Some(c.id.as_str()) == head_id, row_h))
            }
            Column::Description => desc.take(),
            Column::Author => Some(text(c.author.clone()).font(style::BODY).color(dim).truncate()),
            Column::Date => Some(text(format_time(c.time)).font(style::MONO).color(dim).truncate()),
            Column::Commit => Some(
                text(c.short_id().to_string()).font(style::MONO).color(if selected { t.text } else { style::faint() }).truncate(),
            ),
        })
        .key(row_key(&c.id))
        .on_press(move |s: &mut State| s.select(i));
        let r = if selected {
            style::selected(r)
        } else if n % 2 == 1 {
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
        .child(search_bar(s, shown.len(), t, k, layer))
        .child(style::hline())
        .child(header)
        .child(style::hline())
        .child(rows)
}
