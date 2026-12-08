//! The pane under the history: the files the selected commit changed on the left; on the right
//! the commit's message and metadata, or the diff of the file picked on the left.

use gitux_git::{ChangeKind, CommitDetail, Side, Signature};
use rune::tok;
use rune::{Color, Cx, El, ScrollSpec, Tx, col, el, oklch, row, text};
use rune_kit::diff::{DiffMode, DiffView, LineKind};
use rune_kit::{Button, ButtonVariant, Kit, SegmentedControl};

use crate::lines::LineAction;
use crate::{icons, style};
use crate::{State, format_time};

const FILES_W: f32 = 320.0;

/// The letter and colour a change shows with, as Fork marks them.
pub(crate) fn badge(kind: ChangeKind) -> (&'static str, Color) {
    match kind {
        ChangeKind::Added => ("A", oklch(0.72, 0.16, 150.0)),
        ChangeKind::Modified => ("M", oklch(0.78, 0.15, 75.0)),
        ChangeKind::Deleted => ("D", oklch(0.66, 0.19, 25.0)),
        ChangeKind::Renamed => ("R", oklch(0.68, 0.15, 256.0)),
        ChangeKind::Copied => ("C", oklch(0.68, 0.15, 300.0)),
        ChangeKind::Conflicted => ("!", oklch(0.66, 0.22, 15.0)),
    }
}

/// A change's letter, coloured, in a fixed-width monospace cell.
pub(crate) fn badge_el(letter: &'static str, color: Color) -> El {
    el().size(style::ICON, style::ROW_H).center().child(text(letter).font(style::MONO_SMALL).color(color))
}

fn field(label: &str, value: El) -> El {
    row()
        .w_full()
        .h(20.0)
        .gap(8.0)
        .items_center()
        .child(col().w(80.0).child(style::label(label)))
        .child(col().grow(1.0).min_w(0.0).child(value))
}

fn person(sig: &Signature, t: &tok::Theme) -> El {
    text(format!("{} <{}>  ·  {}", sig.name, sig.email, format_time(sig.time)))
        .font(style::BODY)
        .color(t.text)
        .truncate()
}

fn mono(s: &str, t: &tok::Theme) -> El {
    text(s.to_string()).font(style::MONO).color(t.text).truncate()
}

fn info(d: &CommitDetail, t: &tok::Theme) -> El {
    let (subject, body) = match d.message.split_once('\n') {
        Some((s, b)) => (s, b.trim()),
        None => (d.message.as_str(), ""),
    };
    let mut c = col()
        .key("detail-info")
        .w_full()
        .min_w(0.0)
        .gap(4.0)
        .px(style::GUTTER)
        .py(style::GUTTER)
        .child(text(subject.to_string()).font(style::STRONG).color(t.text).w_full().wrap_anywhere())
        .child(el().h(6.0))
        .child(field("Author", person(&d.author, t)));
    if d.committer != d.author {
        c = c.child(field("Committer", person(&d.committer, t)));
    }
    c = c.child(field("SHA", mono(&d.id, t)));
    for (i, p) in d.parents.iter().enumerate() {
        c = c.child(field(if i == 0 { "Parents" } else { "" }, mono(p, t)));
    }
    if !body.is_empty() {
        c = c.child(el().h(8.0)).child(style::hline()).child(el().h(8.0))
            .child(text(body.to_string()).font(style::MONO).color(t.text).w_full().wrap_anywhere());
    }
    let header = row()
        .w_full()
        .h(style::STRIP_H)
        .px(style::GUTTER)
        .gap(style::ICON_GAP)
        .items_center()
        .fill(style::panel())
        .child(style::label("Commit"))
        .child(text(d.id.chars().take(7).collect::<String>()).font(style::MONO_SMALL).color(style::faint()));
    col()
        .grow(1.0)
        .min_w(0.0)
        .self_stretch()
        .min_h(0.0)
        .child(header)
        .child(style::hline())
        .child(col().grow(1.0).min_h(0.0).w_full().scroll(ScrollSpec { stick_bottom: false }).child(c))
}

fn files(s: &State, d: &CommitDetail, t: &tok::Theme) -> El {
    let count = match d.files.len() {
        1 => "1 changed file".to_string(),
        n => format!("{n} changed files"),
    };
    let mut list = col().key("detail-files").w_full();
    for (i, f) in d.files.iter().enumerate() {
        let (letter, color) = badge(f.kind);
        let path = match &f.from {
            Some(from) => format!("{from} → {}", f.path),
            None => f.path.clone(),
        };
        let mut item = row()
            .key(format!("file:{}", f.path))
            .w_full()
            .h(style::ROW_H)
            .gap(style::ICON_GAP)
            .px(style::GUTTER)
            .items_center()
            .on_press(move |s: &mut State| s.toggle_file(i))
            .child(badge_el(letter, color))
            .child(col().grow(1.0).min_w(0.0).child(text(path).font(style::BODY).color(t.text).truncate_middle()));
        if s.selected_file == Some(i) {
            item = style::selected(item);
        }
        list = list.child(item);
    }
    col()
        .w(FILES_W)
        .self_stretch()
        .min_h(0.0)
        .fill(t.card)
        .child(row().w_full().h(style::STRIP_H).px(style::GUTTER).items_center().fill(style::panel()).child(style::label(&count)))
        .child(style::hline())
        .child(col().grow(1.0).min_h(0.0).w_full().scroll(ScrollSpec { stick_bottom: false }).child(list))
}

/// The selected file's diff under a bar with the unified/split switch. The diff draws its own
/// header with the path and line counts.
pub(crate) fn diff(s: &State, k: &Kit, t: &tok::Theme) -> El {
    if let Some(e) = &s.diff_error {
        return col().key("detail-diff").grow(1.0).self_stretch().center().padding(24.0)
            .child(text(e.clone()).font(style::BODY).color(t.text_secondary));
    }
    let split = s.diff.mode() == DiffMode::Split;
    let modes = SegmentedControl::new(&["Unified", "Split"], Some(split as usize))
        .width(Some(140.0))
        .on_pick(|s: &mut State, i, tx: &mut Tx| {
            tx.motion(tok::motion::SNAPPY);
            s.diff.set_mode(if i == 1 { DiffMode::Split } else { DiffMode::Unified });
        });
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
    if picked > 0 {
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
        bar = bar.child(text("Select lines on the numbers to stage just those").font(style::SMALL).color(style::faint()));
    }
    let bar = bar.child(el().grow(1.0)).child(modes.build(k));
    let view = DiffView::new(|s: &State| &s.diff, |s: &mut State| &mut s.diff)
        .code_font(rune::TextStyle { line_height: 18.0, ..style::MONO })
        .header_height(style::STRIP_H)
        .file_header(file_header)
        .build(s, k);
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
        .child(text(format!("+{adds}")).font(style::MONO_SMALL).color(oklch(0.72, 0.16, 150.0)))
        .child(text(format!("−{dels}")).font(style::MONO_SMALL).color(oklch(0.66, 0.19, 25.0)))
        .on_press(move |s: &mut State| s.diff.set_collapsed(i, !collapsed))
}

pub fn view(s: &State, cx: &mut Cx<State>, t: &tok::Theme) -> El {
    let pane = row().key("detail").w_full().grow(1.3).min_h(0.0).gap(style::GAP);
    let d = match &s.detail {
        Some(Ok(d)) => d,
        Some(Err(e)) => return style::island(pane.center().child(text(e.clone()).font(style::BODY).color(t.text_secondary))),
        None => return pane,
    };
    let right = match s.selected_file {
        Some(_) => diff(s, &style::kit(cx.system_dark()), t),
        None => info(d, t),
    };
    pane.child(style::island(files(s, d, t))).child(style::island(right.self_stretch()))
}
