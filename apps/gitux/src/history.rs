//! The commit list: one row per commit, newest first, with the branch graph down its left
//! edge and branch and tag labels before each message. Click a row or use the arrow keys to
//! select a commit.

use gitux_git::graph::GraphRow;
use gitux_git::{CommitSummary, Label, LabelKind};
use rune::tok;
use rune::{Color, El, Key, text_input, LineCap, Path, ScrollSpec, Shape, canvas_with, col, el, oklch, row, text};

/// The table's columns, left to right.
#[derive(Clone, Copy, PartialEq)]
enum Column {
    Graph,
    Description,
    Author,
    Date,
    Commit,
}

impl Column {
    const ALL: [Column; 5] = [Column::Graph, Column::Description, Column::Author, Column::Date, Column::Commit];

    fn name(self) -> &'static str {
        match self {
            Column::Graph => "Graph",
            Column::Description => "Description",
            Column::Author => "Author",
            Column::Date => "Date",
            Column::Commit => "Commit",
        }
    }
}
use crate::style;
use crate::{State, icons};

/// Horizontal space per graph lane. Rows are all `ROW_H` tall, so the graph's slices meet edge
/// to edge.
const LANE_W: f32 = 14.0;
const DOT_R: f32 = 4.0;
const MERGE_R: f32 = 3.0;
const LINE_W: f32 = 2.0;

/// Lane colours, cycled by the graph's palette index.
pub(crate) fn lane_color(i: usize) -> Color {
    const HUES: [f32; 8] = [150.0, 30.0, 300.0, 75.0, 345.0, 110.0, 325.0, 55.0];
    oklch(0.72, 0.15, HUES[i % HUES.len()])
}

/// One row's slice of the graph: the halves of the edges through it and the commit's dot.
/// Where a commit is relative to the remotes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sync {
    /// On a remote already, or there are no remotes.
    Pushed,
    /// On a local branch but on no remote yet.
    Unpushed,
    /// On the current branch's upstream but not on the branch yet.
    Incoming,
}

impl Sync {
    pub(crate) fn of(s: &State, id: &str) -> Sync {
        if s.refs_info.unpushed.contains(id) {
            Sync::Unpushed
        } else if s.refs_info.incoming.contains(id) {
            Sync::Incoming
        } else {
            Sync::Pushed
        }
    }
}

fn graph_cell(g: &GraphRow, width: usize, head: bool, merge: bool, sync: Sync, row_h: f32) -> El {
    let g = g.clone();
    canvas_with(move |[_, h], _| {
        let x = |col: usize| col as f32 * LANE_W + LANE_W / 2.0;
        let mid = (h / 2.0).round();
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
        let disc = |s: Shape, r: f32, c: rune::Color| s.rounded_rect([cx - r, mid - r, 2.0 * r, 2.0 * r], r, c);
        // Merges are smaller, so the commits that did the work stand out.
        let r = if merge { MERGE_R } else { DOT_R };
        // Whole-point radii on a whole-point centre, so every ring lands on the pixel grid
        // the 2pt line does and stays centred on it at any scale.
        if head {
            // HEAD's commit wears a halo.
            s = disc(s, r + 3.0, c.alpha(0.35));
            s = disc(s, r + 2.0, style::bg());
        }
        match sync {
            // Not pushed yet: hollow, so a run of them reads at a glance.
            Sync::Unpushed => disc(disc(s, r + 1.0, c), r - 1.0, style::bg()),
            // On the upstream but not here yet: faded.
            Sync::Incoming => disc(disc(s, r, style::bg()), r, c.alpha(0.45)),
            Sync::Pushed => disc(s, r, c),
        }
    })
    .w(width.max(1) as f32 * LANE_W)
    .h(row_h)
}

/// One label before a message. A local branch whose remote twin points at the same commit
/// carries a cloud instead of a second chip, as Fork folds `main` and `origin/main`.
pub(crate) struct Chip<'a> {
    name: &'a str,
    kind: LabelKind,
    synced: bool,
}

/// Folds each remote branch into the local branch of the same name on the same commit.
pub(crate) fn chips(labels: &[Label]) -> Vec<Chip<'_>> {
    let local = |n: &str| labels.iter().any(|l| matches!(l.kind, LabelKind::Branch { .. }) && l.name == n);
    let tracked = |remote: &str| remote.split_once('/').is_some_and(|(_, b)| local(b));
    let mut out = Vec::new();
    for l in labels {
        match l.kind {
            LabelKind::Remote if tracked(&l.name) => {}
            LabelKind::Branch { .. } => {
                let synced = labels
                    .iter()
                    .any(|r| r.kind == LabelKind::Remote && r.name.split_once('/').is_some_and(|(_, b)| b == l.name));
                out.push(Chip { name: &l.name, kind: l.kind, synced });
            }
            kind => out.push(Chip { name: &l.name, kind, synced: false }),
        }
    }
    out
}

/// A branch or tag label in its lane's colour: HEAD's branch solid, other branches tinted,
/// remotes outlined, tags amber, each led by its kind's icon.
pub(crate) fn label_chip(c: &Chip, lane: Color) -> El {
    let tag = oklch(0.80, 0.13, 80.0);
    let ink = oklch(0.16, 0.0, 0.0);
    let (fill, edge, fg, icon, icon_c) = match c.kind {
        LabelKind::Branch { head: true } => (lane, lane, ink, &icons::BRANCH, ink),
        LabelKind::Branch { head: false } => (lane.alpha(0.16), lane.alpha(0.55), style::text(), &icons::BRANCH, lane),
        LabelKind::Remote => (Color::TRANSPARENT, style::line(), style::dim(), &icons::REMOTE, style::dim()),
        LabelKind::Tag => (tag.alpha(0.12), tag.alpha(0.55), tag, &icons::TAG, tag),
    };
    let mut chip = row()
        .pl(3.0)
        .pr(5.0)
        .h(16.0)
        .gap(3.0)
        .radius(2.0)
        .fill(fill)
        .border(1.0, edge)
        .items_center()
        .child(rune::icon(icon, 11.0).color(icon_c))
        .child(text(c.name.to_owned()).font(style::SMALL).color(fg).truncate());
    if c.synced {
        chip = chip.child(rune::icon(&icons::REMOTE, 11.0).color(icon_c));
    }
    chip
}

/// A round avatar with the author's initials on a colour picked from their name.
pub(crate) fn avatar(name: &str, size: f32) -> El {
    let initials: String = name
        .split_whitespace()
        .filter_map(|w| w.chars().find(|c| c.is_alphanumeric()))
        .take(2)
        .flat_map(char::to_uppercase)
        .collect();
    let hue = crate::style::hue(name);
    el()
        .size(size, size)
        .radius(size / 2.0)
        .fill(oklch(0.52, 0.11, hue))
        .center()
        .child(text(initials).font(rune::TextStyle::new(size / 2.0, 700.0)).color(oklch(0.97, 0.0, 0.0)))
}

/// When a commit was made, as the list shows it: the time for today and yesterday, the day
/// and month this year, the full date before.
pub(crate) fn short_time(seconds: i64, now: &jiff::Zoned) -> String {
    let Ok(t) = jiff::Timestamp::from_second(seconds) else { return String::new() };
    let t = t.to_zoned(now.time_zone().clone());
    let (day, today) = (t.date(), now.date());
    if day == today {
        t.strftime("Today %H:%M").to_string()
    } else if today.yesterday().is_ok_and(|y| y == day) {
        t.strftime("Yesterday %H:%M").to_string()
    } else if day.year() == today.year() {
        t.strftime("%-d %b %H:%M").to_string()
    } else {
        t.strftime("%-d %b %Y").to_string()
    }
}

/// Column widths; the description column takes the rest.
const AUTHOR_W: f32 = 150.0;
const DATE_W: f32 = 104.0;
// Room for a seven-character id and the push or pull arrow before it.
const ID_W: f32 = 82.0;

/// One table row: every column in order, each made by `cell`.
fn table_row(h: f32, mut cell: impl FnMut(Column) -> Option<El>) -> El {
    let mut r = row().w_full().h(h).px(style::GUTTER).gap(style::GUTTER).items_center();
    for c in Column::ALL {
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
fn search_bar(s: &State, shown: usize, t: &tok::Theme) -> El {
    let field = text_input(&s.search, style::BODY)
        .key("search")
        .label("Search commits")
        .placeholder("Search message, author, hash or branch", style::faint())
        .color(t.text)
        .grow(1.0)
        .on_edit(|s: &mut State| &mut s.search)
        .on_key_preview(|s: &mut State, k, _| {
            if k.key == Key::Escape {
                // Clears the search; with nothing to clear, Escape goes on to close the panel.
                if s.search.text.is_empty() {
                    return false;
                }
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
    bar
}

fn row_key(id: &str) -> String {
    format!("commit:{id}")
}

/// Commit `i`'s row, the `n`th shown.
fn commit_row(s: &State, n: usize, i: usize, filtered: bool, head_id: Option<&str>, now: &jiff::Zoned, t: &tok::Theme) -> El {
    let row_h = style::ROW_H;
    let c = &s.commits[i];
    let selected = s.selected == Some(i);
    let (fg, dim) = if selected { (t.text, t.text) } else { (t.text, t.text_secondary) };
    let merge = c.parents.len() > 1;
    let is_head = Some(c.id.as_str()) == head_id;
    let sync = Sync::of(s, &c.id);
    let lane = s.graph.get(i).map_or(style::accent(), |g| lane_color(g.color));
    let mut desc = row().key(format!("desc:{}", c.id)).w_full().gap(4.0).items_center();
    for chip in chips(&c.labels) {
        desc = desc.child(label_chip(&chip, lane));
    }
    // Merges read quieter than the commits they bring in; HEAD's is bold.
    let summary_c = if merge && !selected { dim } else { fg };
    let summary_f = if is_head { style::STRONG } else { style::BODY };
    desc = desc.child(
        col().grow(1.0).min_w(0.0).pl(2.0).child(text(c.summary.clone()).font(summary_f).color(summary_c).truncate()),
    );
    let mut desc = Some(desc);
    let r = table_row(row_h, |col| match col {
        // The graph only joins up when every row shows.
        Column::Graph => {
            s.graph.get(i).filter(|_| !filtered).map(|g| graph_cell(g, s.graph_width, is_head, merge, sync, row_h))
        }
        Column::Description => desc.take(),
        Column::Author => Some(
            row()
                .gap(style::ICON_GAP)
                .items_center()
                .child(avatar(&c.author, 16.0))
                .child(text(c.author.clone()).font(style::BODY).color(dim).truncate().min_w(0.0).shrink()),
        ),
        Column::Date => Some(text(short_time(c.time, now)).font(style::BODY).color(dim).truncate()),
        Column::Commit => {
            let id = text(c.short_id().to_string()).font(style::MONO).color(if selected { t.text } else { style::faint() }).truncate();
            // An arrow before the id says which way the commit has yet to travel.
            let arrow = match sync {
                Sync::Unpushed => Some((&icons::PUSH, "Not pushed yet", style::text())),
                Sync::Incoming => Some((&icons::PULL, "On the upstream, not pulled yet", style::dim())),
                Sync::Pushed => None,
            };
            let mut cell = row().gap(4.0).items_center();
            if let Some((icon, help, ink)) = arrow {
                cell = cell.child(rune::icon(icon, 12.0).color(ink).key(format!("sync:{}", c.id)).help(help));
            }
            Some(cell.child(id))
        }
    })
    .key(row_key(&c.id))
    .on_press(move |s: &mut State| {
        // Clicking the selected commit again closes its details, as in a blame.
        if s.selected == Some(i) && s.detail.is_some() {
            s.close_commit();
        } else {
            s.select(i);
        }
    });
    let r = if selected {
        style::selected(r)
    } else if n % 2 == 1 {
        r.fill(t.hover)
    } else {
        r
    };
    crate::commit_menu::trigger(&c.id, r)
}

pub fn view(s: &State, k: &rune_kit::Kit, t: &tok::Theme, layer: &mut Vec<El>) -> El {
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
    let row_h = style::ROW_H;
    let header = table_row(style::STRIP_H, |c| match c {
        Column::Graph => (!filtered).then(|| el().w(graph_w)),
        c => Some(head(c.name())),
    })
        .key("history-header")
        .h(style::STRIP_H)
        .fill(style::panel());
    let head_id = s.commits.iter().find(|c| c.labels.iter().any(|l| l.kind == LabelKind::Branch { head: true }));
    let head_id = head_id.map(|c| c.id.clone());

    let mut list = col().key("history-rows").w_full();
    if shown.is_empty() {
        list = list.child(row().h(row_h).px(12.0).items_center().child(text("No matching commits").font(style::BODY).color(style::faint())));
    }
    // Only the rows on screen are built.
    let shown_count = shown.len();
    let shown = std::rc::Rc::new(shown);
    let keyed = shown.clone();
    let (theme, now) = (*t, jiff::Zoned::now());
    list = list.child(
        col()
            .key("history-list")
            .w_full()
            .growth(rune::GrowthSpec::default())
            .virtual_rows(
                shown.len(),
                row_h,
                move |s: &State, n| std::borrow::Cow::Owned(keyed.get(n).and_then(|&i| s.commits.get(i)).map_or_else(|| format!("commit:#{n}"), |c| row_key(&c.id))),
                move |s: &State, n| match shown.get(n) {
                    Some(&i) if i < s.commits.len() => commit_row(s, n, i, filtered, head_id.as_deref(), &now, &theme),
                    _ => el(),
                },
            ),
    );
    // The open commit menu, built here since the rows can't reach the layer.
    if let Some(c) = s.commit_menu.as_ref().and_then(|(id, _)| s.commits.iter().find(|c| c.id == *id)) {
        list = list.child(crate::commit_menu::menu(s, c, el(), k, layer));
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
        .child(search_bar(s, shown_count, t))
        .child(style::hline())
        .child(header)
        .child(style::hline())
        .child(rows)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn dates_read_relative_to_today() {
        let tz = jiff::tz::TimeZone::UTC;
        let now = jiff::civil::datetime(2026, 12, 8, 15, 0, 0, 0).to_zoned(tz.clone()).expect("valid date");
        let at = |y, m, d, h| jiff::civil::datetime(y, m, d, h, 30, 0, 0).to_zoned(tz.clone()).expect("valid date").timestamp().as_second();
        assert_eq!(short_time(at(2026, 12, 8, 9), &now), "Today 09:30");
        assert_eq!(short_time(at(2026, 12, 7, 22), &now), "Yesterday 22:30");
        assert_eq!(short_time(at(2026, 3, 4, 10), &now), "4 Mar 10:30");
        assert_eq!(short_time(at(2025, 3, 4, 10), &now), "4 Mar 2025");
    }

    #[test]
    fn remote_twins_fold_into_their_local_branch() {
        let l = |name: &str, kind| Label { name: name.into(), kind };
        let labels = [
            l("main", LabelKind::Branch { head: true }),
            l("origin/main", LabelKind::Remote),
            l("origin/old", LabelKind::Remote),
            l("v1", LabelKind::Tag),
        ];
        let got: Vec<_> = chips(&labels).iter().map(|c| (c.name.to_owned(), c.synced)).collect();
        assert_eq!(got, [("main".into(), true), ("origin/old".into(), false), ("v1".into(), false)]);
    }
}
