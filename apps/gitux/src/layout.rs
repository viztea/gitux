//! The history table's layout: row spacing and which columns show, in what order. The Layout
//! button over the history opens a popover to change it; changes are saved to
//! `$XDG_CONFIG_HOME/gitux/layout` (or `~/.config/gitux/layout`) and read back at startup.

use std::path::PathBuf;

use rune::{El, col, el, row, text};
use rune_kit::{SortableItem, SortableList, SortableMove};
use rune_kit::{Button, ButtonVariant, Checkbox, Kit, Popover, SegmentedControl};

use crate::State;
use crate::style::{self, ROW_H};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    Graph,
    Description,
    Author,
    Date,
    Commit,
}

impl Column {
    const ALL: [Column; 5] = [Column::Graph, Column::Description, Column::Author, Column::Date, Column::Commit];

    pub fn name(self) -> &'static str {
        match self {
            Column::Graph => "Graph",
            Column::Description => "Description",
            Column::Author => "Author",
            Column::Date => "Date",
            Column::Commit => "Commit",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Column::Graph => "graph",
            Column::Description => "description",
            Column::Author => "author",
            Column::Date => "date",
            Column::Commit => "commit",
        }
    }

    fn from_id(id: &str) -> Option<Column> {
        Column::ALL.into_iter().find(|c| c.id() == id)
    }

    /// The description can't be hidden: it is what a row is.
    pub fn locked(self) -> bool {
        self == Column::Description
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub compact: bool,
    /// Every column once, in display order, and whether it shows.
    pub columns: Vec<(Column, bool)>,
}

impl Default for Layout {
    fn default() -> Self {
        Layout { compact: true, columns: Column::ALL.into_iter().map(|c| (c, true)).collect() }
    }
}

impl Layout {
    /// How tall each history row is.
    pub fn row_h(&self) -> f32 {
        if self.compact { ROW_H } else { ROW_H + 8.0 }
    }

    /// The columns that show, in order.
    pub fn shown(&self) -> impl Iterator<Item = Column> + '_ {
        self.columns.iter().filter(|(c, on)| *on || c.locked()).map(|(c, _)| *c)
    }

    pub fn toggle(&mut self, column: Column) {
        if let Some((_, on)) = self.columns.iter_mut().find(|(c, _)| *c == column && !c.locked()) {
            *on = !*on;
        }
    }

    pub fn reorder(&mut self, from: usize, to: usize) {
        if from < self.columns.len() && to < self.columns.len() {
            let c = self.columns.remove(from);
            self.columns.insert(to, c);
        }
    }

    /// `spacing=compact` then `columns=graph,description,author:hidden,...`.
    fn to_text(&self) -> String {
        let cols: Vec<String> = self
            .columns
            .iter()
            .map(|(c, on)| if *on { c.id().to_string() } else { format!("{}:hidden", c.id()) })
            .collect();
        format!("spacing={}\ncolumns={}\n", if self.compact { "compact" } else { "comfortable" }, cols.join(","))
    }

    /// Reads `to_text`'s format; anything missing or unknown keeps its default, and a column
    /// the file doesn't list goes at the end, shown.
    fn from_text(s: &str) -> Layout {
        let mut layout = Layout::default();
        for line in s.lines() {
            match line.split_once('=') {
                Some(("spacing", v)) => layout.compact = v.trim() != "comfortable",
                Some(("columns", v)) => {
                    let mut cols: Vec<(Column, bool)> = Vec::new();
                    for item in v.split(',') {
                        let (id, on) = match item.trim().split_once(':') {
                            Some((id, "hidden")) => (id, false),
                            _ => (item.trim(), true),
                        };
                        if let Some(c) = Column::from_id(id).filter(|c| cols.iter().all(|(d, _)| d != c)) {
                            cols.push((c, on));
                        }
                    }
                    for c in Column::ALL {
                        if cols.iter().all(|(d, _)| *d != c) {
                            cols.push((c, true));
                        }
                    }
                    layout.columns = cols;
                }
                _ => {}
            }
        }
        layout
    }

    /// Where the layout is saved.
    pub fn path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(base.join("gitux").join("layout"))
    }

    pub fn load(path: &std::path::Path) -> Layout {
        std::fs::read_to_string(path).map(|s| Layout::from_text(&s)).unwrap_or_default()
    }

    pub fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, self.to_text())
    }
}

impl State {
    /// Changes the layout with `f`, then saves it if this window saves its layout.
    pub(crate) fn change_layout(&mut self, f: impl FnOnce(&mut Layout)) {
        f(&mut self.layout);
        if let Some(path) = &self.layout_path
            && let Err(e) = self.layout.save(path)
        {
            self.notice = Some(format!("Couldn't save the table layout to {}: {e}", path.display()));
        }
    }
}

fn label(s: &str) -> El {
    text(s.to_string()).font(style::SMALL).color(style::dim())
}

fn column_row(column: Column, on: bool, k: &Kit) -> El {
    let locked = column.locked();
    let state = match (locked, on) {
        (true, _) => "Always shown",
        (false, true) => "Shown",
        (false, false) => "Hidden",
    };
    let check = Checkbox::new(on || locked)
        .label(column.name())
        .on_toggle(move |s: &mut State| s.change_layout(|l| l.toggle(column)))
        .build(k)
        .key(format!("layout-col:{}", column.id()))
        .opacity(if locked { 0.55 } else { 1.0 });
    row()
        .w_full()
        .h(28.0)
        .pl(6.0)
        .pr(style::GUTTER)
        .gap(style::ICON_GAP)
        .items_center()
        .fill(style::bg())
        .border(1.0, style::line())
        .child(style::glyph(&crate::icons::DRAG, if locked { style::line() } else { style::faint() }))
        .child(check)
        .child(el().grow(1.0))
        .child(text(state).font(style::SMALL).color(style::faint()))
}

fn body(s: &State, k: &Kit) -> El {
    let spacing = SegmentedControl::new(&["Comfortable", "Compact"], Some(s.layout.compact as usize))
        .width(Some(200.0))
        .on_pick(|s: &mut State, i, _| s.change_layout(|l| l.compact = i == 1))
        .build(k)
        .key("layout-spacing");
    let left = col().w(200.0).gap(6.0).child(label("Row spacing")).child(spacing);

    let items = s.layout.columns.iter().map(|&(c, on)| {
        SortableItem::new(c.id(), c.name(), column_row(c, on, k))
    });
    let list = SortableList::new("layout-columns")
        .label("Columns")
        .gap(4.0)
        .scrollable(false)
        .items(items)
        .state(&s.layout_sort, |s: &mut State| &mut s.layout_sort)
        .on_move(|s: &mut State, m: SortableMove| s.change_layout(|l| l.reorder(m.from_index, m.to_index)))
        .build(k);
    let right = col().grow(1.0).min_w(0.0).gap(6.0).child(label("Columns")).child(list);

    let reset = Button::new("Reset")
        .variant(ButtonVariant::Ghost)
        .on_press(|s: &mut State| s.change_layout(|l| *l = Layout::default()))
        .build(k)
        .key("layout-reset");
    col()
        .key("layout-body")
        .w_full()
        .gap(style::GUTTER)
        .child(
            row()
                .w_full()
                .items_center()
                .child(
                    col()
                        .grow(1.0)
                        .gap(2.0)
                        .child(text("Table layout").font(style::STRONG).color(style::text()))
                        .child(text("Row spacing, and which columns show in what order.").font(style::SMALL).color(style::dim())),
                )
                .child(reset),
        )
        .child(style::hline())
        .child(row().w_full().gap(style::GUTTER * 2.0).child(left).child(right))
}

/// The Layout button, with its popover when open.
pub fn button(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let trigger = style::icon_button(&crate::icons::LAYOUT, "Table layout")
        .pressed(s.layout_open)
        .on_press(|s: &mut State| s.layout_open = !s.layout_open)
        .build(k)
        .key("layout");
    let mut pop = Popover::new("layout-popover")
        .trigger(trigger)
        .open(s.layout_open)
        .width(540.0)
        .padding(style::GUTTER)
        .arrow(false)
        .surface_fill(style::panel())
        .on_close(|s: &mut State| s.layout_open = false);
    if s.layout_open {
        pop = pop.child(body(s, k));
    }
    pop.build(k, layer)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn text_round_trips_and_fills_in_what_is_missing() {
        let mut l = Layout { compact: false, ..Layout::default() };
        l.toggle(Column::Author);
        l.toggle(Column::Description);
        l.reorder(4, 0);
        let back = Layout::from_text(&l.to_text());
        assert_eq!(back, l);
        assert_eq!(back.shown().collect::<Vec<_>>(), [Column::Commit, Column::Graph, Column::Description, Column::Date]);

        let partial = Layout::from_text("columns=date,bogus,date:hidden\n");
        assert!(partial.compact);
        assert_eq!(partial.columns[0], (Column::Date, true), "the first mention wins");
        assert_eq!(partial.columns.len(), 5, "missing columns are added");
    }
}
