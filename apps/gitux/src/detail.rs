//! The pane under the history: the files the selected commit changed on the left; on the right
//! the commit's message and metadata, or the diff of the file picked on the left.

use gitux_git::{ChangeKind, CommitDetail, Side, Signature};
use rune::tok;
use rune::{Color, Cx, El, ScrollSpec, Tx, col, el, oklch, row, text};
use rune_kit::diff::{DiffMode, DiffView, LineKind};
use rune_kit::{Button, ButtonVariant, Kit};

use crate::lines::LineAction;
use crate::{icons, style};
use crate::State;


/// The letter and colour a change shows with, as Fork marks them.
pub(crate) fn badge(kind: ChangeKind) -> (&'static str, Color) {
    match kind {
        ChangeKind::Added => ("A", oklch(0.72, 0.16, 150.0)),
        ChangeKind::Modified => ("M", oklch(0.78, 0.15, 75.0)),
        ChangeKind::Deleted => ("D", oklch(0.66, 0.19, 25.0)),
        ChangeKind::Renamed => ("R", oklch(0.70, 0.14, 300.0)),
        ChangeKind::Copied => ("C", oklch(0.70, 0.14, 340.0)),
        ChangeKind::Conflicted => ("!", oklch(0.66, 0.22, 15.0)),
    }
}

/// A change's letter, coloured, in a fixed-width monospace cell.
pub(crate) fn badge_el(letter: &'static str, color: Color) -> El {
    el().size(style::ICON, style::ROW_H).center().child(text(letter).font(style::MONO_SMALL).color(color))
}

/// One metadata row: a dimmed label in a fixed column, then its value.
fn field(label: &str, value: El) -> El {
    row()
        .w_full()
        .h(style::ROW_H)
        .gap(style::GUTTER)
        .items_center()
        .child(col().w(72.0).child(style::label(label)))
        .child(row().grow(1.0).min_w(0.0).gap(style::ICON_GAP).items_center().child(value))
}

fn long_time(seconds: i64) -> String {
    jiff::Timestamp::from_second(seconds)
        .map(|t| t.to_zoned(jiff::tz::TimeZone::system()).strftime("%a %-d %b %Y, %H:%M").to_string())
        .unwrap_or_default()
}

/// The avatar, name, email and date of a commit's author.
fn byline(sig: &Signature, t: &tok::Theme) -> El {
    row()
        .w_full()
        .gap(10.0)
        .items_center()
        .child(crate::history::avatar(&sig.name, 32.0))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    row()
                        .gap(style::ICON_GAP)
                        .items_center()
                        .child(text(sig.name.clone()).font(style::STRONG).color(t.text).truncate())
                        .child(text(sig.email.clone()).font(style::BODY).color(style::faint()).truncate().min_w(0.0).shrink()),
                )
                .child(text(long_time(sig.time)).font(style::BODY).color(style::dim())),
        )
}

/// A commit id as a link: clicking selects that commit in the history when it is loaded.
fn commit_link(s: &State, id: &str) -> El {
    let short: String = id.chars().take(7).collect();
    let at = s.commits.iter().position(|c| c.id == id);
    let summary = at.map(|i| s.commits[i].summary.clone()).unwrap_or_default();
    let mut link = row()
        .key(format!("parent:{id}"))
        .gap(style::ICON_GAP)
        .items_center()
        .min_w(0.0)
        .child(text(short).font(style::MONO).color(if at.is_some() { style::accent() } else { style::dim() }))
        .child(text(summary).font(style::BODY).color(style::dim()).truncate().min_w(0.0).shrink());
    if let Some(i) = at {
        link = link.on_press(move |s: &mut State| s.select(i));
    }
    link
}

fn info(s: &State, d: &CommitDetail, t: &tok::Theme) -> El {
    let (subject, body) = match d.message.split_once('\n') {
        Some((s, b)) => (s, b.trim()),
        None => (d.message.as_str(), ""),
    };
    let id = d.id.clone();
    let copy = style::icon_button(&rune_kit::glyphs::COPY, "Copy SHA")
        .control_size(rune_kit::ControlSize::Small)
        .on_press_tx(move |_: &mut State, tx: &mut Tx| tx.copy(id.clone()))
        .build(&style::kit(true))
        .key("copy-sha");
    let mut meta = col()
        .w_full()
        .child(field("SHA", text(d.id.clone()).font(style::MONO).color(t.text).truncate().min_w(0.0).shrink()).child(copy));
    for (i, p) in d.parents.iter().enumerate() {
        let label = match (i, d.parents.len()) {
            (0, 1) => "Parent",
            (0, _) => "Parents",
            _ => "",
        };
        meta = meta.child(field(label, commit_link(s, p)));
    }
    if d.committer.name != d.author.name || d.committer.email != d.author.email {
        meta = meta.child(field(
            "Committer",
            text(format!("{} · {}", d.committer.name, long_time(d.committer.time))).font(style::BODY).color(t.text).truncate(),
        ));
    }
    let summary = s.commits.iter().position(|c| c.id == d.id);
    if let Some(i) = summary.filter(|&i| !s.commits[i].labels.is_empty()) {
        let lane = s.graph.get(i).map_or(style::accent(), |g| crate::history::lane_color(g.color));
        let mut refs = row().gap(4.0).items_center();
        for chip in crate::history::chips(&s.commits[i].labels) {
            refs = refs.child(crate::history::label_chip(&chip, lane));
        }
        meta = meta.child(field("Refs", refs));
    }

    let mut c = col()
        .key("detail-info")
        .w_full()
        .min_w(0.0)
        .padding(style::GUTTER)
        .gap(style::GUTTER)
        .child(byline(&d.author, t))
        .child(meta)
        .child(style::hline())
        .child(text(subject.to_string()).font(rune::TextStyle::new(14.0, 600.0).lh(20.0)).color(t.text).w_full().wrap());
    if !body.is_empty() {
        c = c.child(text(body.to_string()).font(rune::TextStyle { line_height: 18.0, ..style::BODY }).color(style::dim()).w_full().wrap());
    }
    col()
        .grow(1.0)
        .min_w(0.0)
        .self_stretch()
        .min_h(0.0)
        .child(col().grow(1.0).min_h(0.0).w_full().scroll(ScrollSpec { stick_bottom: false }).child(c))
}

/// `+adds −dels` in the diff's colours; either side is left out at zero.
fn line_counts(adds: u32, dels: u32) -> El {
    let mut r = row().gap(4.0).items_center();
    if adds > 0 {
        r = r.child(text(format!("+{adds}")).font(style::MONO_SMALL).color(oklch(0.72, 0.16, 150.0)));
    }
    if dels > 0 {
        r = r.child(text(format!("−{dels}")).font(style::MONO_SMALL).color(oklch(0.66, 0.19, 25.0)));
    }
    r
}

/// File `i` of commit `d`; in a tree, `depth` places it and its folder isn't repeated.
fn file_row(s: &State, d: &CommitDetail, i: usize, depth: Option<usize>, t: &tok::Theme, k: &Kit, layer: &mut Vec<El>) -> El {
    let f = &d.files[i];
    let (letter, color) = badge(f.kind);
    // The name reads first; its folder follows, dimmed, and gives way when space runs out.
    let (dir, name) = match f.path.rsplit_once('/') {
        Some((dir, name)) => (dir.to_owned(), name.to_owned()),
        None => (String::new(), f.path.clone()),
    };
    let dir = match (&f.from, depth) {
        (Some(from), _) => format!("from {from}"),
        (None, Some(_)) => String::new(),
        (None, None) => dir,
    };
    let indent = depth.map_or(0.0, |d| d as f32 * crate::filetree::STEP + 16.0);
    let (a, r) = d.stats.get(&f.path).copied().unwrap_or_default();
    let mut item = row()
        .key(format!("file:{}", f.path))
        .w_full()
        .h(style::ROW_H)
        .gap(style::ICON_GAP)
        .pl(style::GUTTER + indent)
        .pr(style::GUTTER)
        .items_center()
        .on_press(move |s: &mut State| s.toggle_file(i))
        .child(badge_el(letter, color))
        .child(text(name).font(style::BODY).color(t.text).truncate())
        .child(text(dir).font(style::BODY).color(style::faint()).truncate_head().min_w(0.0).shrink().grow(1.0))
        .child(line_counts(a, r));
    if s.selected_file == Some(i) {
        item = style::selected(item);
    } else {
        item = item.hover(style::raised());
    }
    crate::file_view::with_menu(s, item, &format!("file:{}", f.path), &f.path, k, layer)
}

fn files(s: &State, d: &CommitDetail, t: &tok::Theme, k: &Kit, layer: &mut Vec<El>) -> El {
    let count = match d.files.len() {
        1 => "1 file".to_string(),
        n => format!("{n} files"),
    };
    let (adds, dels) = d.stats.values().fold((0, 0), |(a, r), (x, y)| (a + x, r + y));
    let mut list = col().key("detail-files").w_full();
    if s.widths.tree {
        let rows = crate::filetree::rows(d.files.iter().map(|f| f.path.as_str()), |p| {
            s.folded.contains(&crate::filetree::fold_key("commit", p))
        });
        for r in rows {
            list = list.child(match r {
                crate::filetree::Row::Folder { path, name, depth, files } => {
                    crate::filetree::folder_row(s, "commit", &path, &name, depth, files, None)
                }
                crate::filetree::Row::File { index, depth } => file_row(s, d, index, Some(depth), t, k, layer),
            });
        }
    } else {
        for i in 0..d.files.len() {
            list = list.child(file_row(s, d, i, None, t, k, layer));
        }
    }
    let header = row()
        .w_full()
        .h(style::STRIP_H)
        .px(style::GUTTER)
        .gap(style::ICON_GAP)
        .items_center()
        .fill(style::panel())
        .child(style::label(&count))
        .child(el().grow(1.0))
        .child(line_counts(adds, dels))
        .child(crate::layout::mode_button(s, k, "commit-file-mode"));
    col()
        .w(s.widths.get(crate::layout::Pane::Files))
        .self_stretch()
        .min_h(0.0)
        .child(header)
        .child(style::hline())
        .child(col().grow(1.0).min_h(0.0).w_full().scroll(ScrollSpec { stick_bottom: false }).child(list))
}

/// The selected file's diff under a bar with the unified/split switch. The diff draws its own
/// header with the path and line counts.
pub(crate) fn diff(s: &State, k: &Kit, t: &tok::Theme, layer: &mut Vec<El>) -> El {
    if let Some(e) = &s.diff_error {
        return col().key("detail-diff").grow(1.0).self_stretch().center().padding(24.0)
            .child(text(e.clone()).font(style::BODY).color(t.text_secondary));
    }
    let split = s.diff.mode() == DiffMode::Split;
    let modes = crate::diff_tools::mode_toggle(split, |s, m| s.diff.set_mode(m));
    let mut bar = row()
        .key("diff-bar")
        .w_full()
        .h(style::STRIP_H)
        .pl(style::GUTTER)
        .pr(style::EDGE)
        .fill(style::panel())
        .gap(style::ICON_GAP)
        .items_center();
    // On the Local Changes page, lines picked on the line numbers can be staged, unstaged or
    // discarded on their own.
    let picked = if s.page == crate::Page::Changes { s.selected_changes() } else { 0 };
    let side = s.selected_change.as_ref().map(|(side, _)| *side);
    if picked > 0 && s.widths.ignore_ws {
        bar = bar.child(text("Turn off Ignore whitespace to stage lines").font(style::SMALL).color(style::faint()).truncate().min_w(0.0).shrink());
    } else if picked > 0 {
        let lines = if picked == 1 { "1 line".to_string() } else { format!("{picked} lines") };
        bar = bar.child(text(lines).font(style::MONO_SMALL).color(style::dim()));
        let action = |label: &str, icon: &'static rune::Icon, act: LineAction, key: &str, variant: ButtonVariant| {
            Button::new(label.to_string())
                .icon(icon)
                .variant(variant)
                .on_press(move |s: &mut State| s.line_action(act))
                .build(k)
                .key(key.to_string())
        };
        match side {
            Some(Side::Unstaged) => {
                bar = bar
                    .child(action("Stage Lines", &icons::STAGE, LineAction::Stage, "stage-lines", ButtonVariant::Submit))
                    .child(action("Discard Lines…", &icons::DISCARD, LineAction::Discard, "discard-lines", ButtonVariant::Ghost));
            }
            Some(Side::Staged) => {
                bar = bar.child(action("Unstage Lines", &icons::UNSTAGE, LineAction::Unstage, "unstage-lines", ButtonVariant::Submit));
            }
            None => {}
        }
    } else if s.page == crate::Page::Changes {
        bar = bar.child(text("Click line numbers to stage lines").font(style::SMALL).color(style::faint()).truncate().min_w(0.0).shrink());
    }
    if s.diff.selection().is_some() {
        bar = bar.child(
            Button::new("Copy")
                .icon(&icons::COPY)
                .variant(ButtonVariant::Ghost)
                .on_press_tx(|s: &mut State, tx: &mut Tx| s.copy_selected_lines(tx))
                .build(k)
                .key("copy-lines"),
        );
    }
    let bar = bar
        .child(el().grow(1.0))
        .child(crate::diff_tools::controls(s, k, layer))
        .child(el().w(1.0).h(14.0).mx(2.0).fill(style::line()))
        .child(modes);
    // Under the history or a blame the bar ends in the commit panel's ×, kept in the bar so
    // it never sits on its controls.
    let bar = if s.page == crate::Page::History || s.file_view.is_open() {
        bar.child(el().w(1.0).h(14.0).mx(2.0).fill(style::line())).child(crate::diff_tools::close_commit())
    } else {
        bar
    };
    let view = match crate::diff_tools::image_card(s) {
        Some(card) => card,
        None => DiffView::new(|s: &State| &s.diff, |s: &mut State| &mut s.diff)
            .code_font(rune::TextStyle { line_height: 18.0, ..style::MONO })
            .header_height(style::STRIP_H)
            .file_header(file_header)
            .look(crate::diff_tools::look(k))
            .fold_row(crate::diff_tools::FOLD)
            .labels(crate::diff_tools::labels(s))
            .build(s, k),
    };
    col()
        .key("detail-diff")
        .grow(1.0)
        .min_w(0.0)
        .self_stretch()
        .min_h(0.0)
        .child(bar)
        .child(style::hline())
        .child(col().grow(1.0).min_h(0.0).w_full().child(view))
}

/// The diff's file band: a STRIP_H row in the app's own type, clicking it folds the file.
fn file_header(s: &State, i: usize, collapsed: bool) -> El {
    let Some(f) = s.diff.files().get(i) else { return el() };
    let path = f.new_path.as_deref().or(f.old_path.as_deref()).unwrap_or_default();
    let actions = crate::diff_tools::header_actions(s, path);
    let path = match (&f.old_path, &f.new_path) {
        (Some(a), Some(b)) if a != b => format!("{a} → {b}"),
        _ => path.to_owned(),
    };
    let (mut adds, mut dels) = (0, 0);
    for l in f.hunks.iter().flat_map(|h| &h.lines) {
        match l.kind {
            LineKind::Added => adds += 1,
            LineKind::Removed => dels += 1,
            _ => {}
        }
    }
    let chevron = if collapsed { &rune_kit::glyphs::CHEVRON_RIGHT } else { &rune_kit::glyphs::CHEVRON_DOWN };
    row()
        .key("file-header")
        .w_full()
        .h(style::STRIP_H)
        .pl(style::GUTTER)
        .pr(style::GUTTER)
        .gap(style::ICON_GAP)
        .center_y()
        .fill(style::panel())
        .border_sides([0.0, 0.0, 1.0, 0.0], style::line())
        .child(rune::icon(chevron, 12.0).color(style::faint()).w(style::ICON))
        .child(text(path).font(style::STRONG).color(style::text()).truncate_head().min_w(0.0).shrink())
        .child(el().grow(1.0))
        .child(actions)
        .child(text(if f.binary { String::new() } else { format!("+{adds}") }).font(style::MONO_SMALL).color(oklch(0.72, 0.16, 150.0)))
        .child(text(if f.binary { String::new() } else { format!("−{dels}") }).font(style::MONO_SMALL).color(oklch(0.66, 0.19, 25.0)))
        .on_press(move |s: &mut State| s.diff.set_collapsed(i, !collapsed))
}

/// The commit panel under a list of commits (the history, a blame), added to `split`: a grip
/// that drags its height, the commit's details, and a × in the corner that closes it. Escape and
/// clicking the commit again close it too; see [`State::close_commit`].
pub fn panel(split: El, s: &State, cx: &mut Cx<State>, t: &tok::Theme, layer: &mut Vec<El>) -> El {
    let close = style::icon_button(&icons::CLOSE, "Close commit (Esc)")
        .control_size(rune_kit::ControlSize::Small)
        .on_press(|s: &mut State| s.close_commit())
        .build(&style::kit(cx.system_dark()))
        .key("commit-close")
        .pin(None, Some(6.0), Some(6.0), None);
    // A diff's bar carries its own ×.
    let close = if s.selected_file.is_some() { el() } else { close };
    split.child(crate::layout::grip(crate::layout::Pane::Detail)).child(
        col()
            .key("commit-panel")
            .w_full()
            .h(s.widths.get(crate::layout::Pane::Detail))
            .shrink()
            .child(view(s, cx, t, layer).grow(1.0).min_h(0.0))
            .child(close),
    )
}

impl State {
    /// Whether a commit panel is showing: the history's selected commit, or the commit picked
    /// in a blame.
    pub(crate) fn commit_shown(&self) -> bool {
        if self.file_view.is_open() {
            self.file_view.tab == crate::file_view::FileTab::Blame && self.file_view.picked.is_some()
        } else {
            self.page == crate::Page::History && self.detail.is_some()
        }
    }

    /// Closes the commit panel, giving the list above it the whole column.
    pub(crate) fn close_commit(&mut self) {
        if self.file_view.is_open() {
            // The commit stays selected in the history, so closing the file view lands on it.
            self.file_view.picked = None;
            return;
        }
        self.selected = None;
        self.detail = None;
        self.selected_file = None;
        self.clear_diff();
    }
}

pub fn view(s: &State, cx: &mut Cx<State>, t: &tok::Theme, layer: &mut Vec<El>) -> El {
    let pane = row().key("detail").w_full().min_h(0.0);
    let d = match &s.detail {
        Some(Ok(d)) => d,
        Some(Err(e)) => return style::island(pane.center().child(text(e.clone()).font(style::BODY).color(t.text_secondary))),
        None => return pane,
    };
    let k = style::kit(cx.system_dark());
    let right = match s.selected_file {
        Some(_) => diff(s, &k, t, layer),
        None => info(s, d, t),
    };
    pane.child(style::island(files(s, d, t, &k, layer))).child(crate::layout::grip(crate::layout::Pane::Files)).child(style::island(right.self_stretch()))
}
