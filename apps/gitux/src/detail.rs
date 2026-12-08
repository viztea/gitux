//! The pane under the history: the files the selected commit changed on the left; on the right
//! the commit's message and metadata, or the diff of the file picked on the left.

use gitux_git::{ChangeKind, CommitDetail, Signature};
use rune::tok::{self, type_};
use rune::{Color, Cx, El, ScrollSpec, Tx, col, el, oklch, row, text};
use rune_kit::diff::{DiffMode, DiffView};
use rune_kit::{Kit, SegmentedControl};

use crate::{State, format_time};

const FILES_W: f32 = 340.0;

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

/// A change's letter in a tinted square.
pub(crate) fn badge_el(letter: &'static str, color: Color) -> El {
    el().size(16.0, 16.0).radius(4.0).fill(color.alpha(0.2)).center().child(text(letter).font(type_::SECTION).color(color))
}

fn field(label: &str, value: El, t: &tok::Theme) -> El {
    row()
        .w_full()
        .gap(8.0)
        .child(col().w(72.0).child(text(label.to_string()).font(type_::LABEL).color(t.text_secondary).truncate()))
        .child(col().grow(1.0).min_w(0.0).child(value))
}

fn person(sig: &Signature, t: &tok::Theme) -> El {
    text(format!("{} <{}>  ·  {}", sig.name, sig.email, format_time(sig.time)))
        .font(type_::BODY)
        .color(t.text)
        .truncate()
}

fn mono(s: &str, t: &tok::Theme) -> El {
    text(s.to_string()).font(type_::BODY.mono()).color(t.text).truncate()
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
        .gap(6.0)
        .padding(16.0)
        .child(text(subject.to_string()).font(type_::TITLE).color(t.text).w_full().wrap_anywhere())
        .child(el().h(4.0))
        .child(field("Author", person(&d.author, t), t));
    if d.committer != d.author {
        c = c.child(field("Committer", person(&d.committer, t), t));
    }
    c = c.child(field("SHA", mono(&d.id, t), t));
    for (i, p) in d.parents.iter().enumerate() {
        c = c.child(field(if i == 0 { "Parents" } else { "" }, mono(p, t), t));
    }
    if !body.is_empty() {
        c = c.child(el().h(8.0)).child(text(body.to_string()).font(type_::BODY).color(t.text).w_full().wrap_anywhere());
    }
    col().grow(1.0).min_w(0.0).self_stretch().min_h(0.0).scroll(ScrollSpec { stick_bottom: false }).child(c)
}

fn files(s: &State, d: &CommitDetail, t: &tok::Theme) -> El {
    let count = match d.files.len() {
        1 => "1 changed file".to_string(),
        n => format!("{n} changed files"),
    };
    let accent = tok::accent(0, true);
    let mut list = col().key("detail-files").w_full().gap(1.0).padding(8.0);
    for (i, f) in d.files.iter().enumerate() {
        let (letter, color) = badge(f.kind);
        let path = match &f.from {
            Some(from) => format!("{from} → {}", f.path),
            None => f.path.clone(),
        };
        let mut item = row()
            .key(format!("file:{}", f.path))
            .w_full()
            .gap(8.0)
            .px(8.0)
            .py(3.0)
            .radius(5.0)
            .items_center()
            .on_press(move |s: &mut State| s.toggle_file(i))
            .child(badge_el(letter, color))
            .child(col().grow(1.0).min_w(0.0).child(text(path).font(type_::BODY).color(t.text).truncate_middle()));
        if s.selected_file == Some(i) {
            item = item.fill(accent.alpha(0.35));
        }
        list = list.child(item);
    }
    col()
        .w(FILES_W)
        .self_stretch()
        .min_h(0.0)
        .fill(t.card)
        .child(row().w_full().px(16.0).py(8.0).child(text(count).font(type_::SECTION).color(t.text_secondary)))
        .child(el().w_full().h(1.0).fill(t.separator))
        .child(col().grow(1.0).min_h(0.0).w_full().scroll(ScrollSpec { stick_bottom: false }).child(list))
}

/// The selected file's diff under a bar with the unified/split switch. The diff draws its own
/// header with the path and line counts.
pub(crate) fn diff(s: &State, k: &Kit, t: &tok::Theme) -> El {
    if let Some(e) = &s.diff_error {
        return col().key("detail-diff").grow(1.0).self_stretch().center().padding(24.0)
            .child(text(e.clone()).font(type_::BODY).color(t.text_secondary));
    }
    let split = s.diff.mode() == DiffMode::Split;
    let modes = SegmentedControl::new(&["Unified", "Split"], Some(split as usize))
        .width(Some(150.0))
        .on_pick(|s: &mut State, i, tx: &mut Tx| {
            tx.motion(tok::motion::SNAPPY);
            s.diff.set_mode(if i == 1 { DiffMode::Split } else { DiffMode::Unified });
        });
    let bar = row()
        .key("diff-bar")
        .w_full()
        .h(40.0)
        .px(16.0)
        .gap(12.0)
        .items_center()
        .justify_end()
        .child(modes.build(k));
    let view = DiffView::new(|s: &State| &s.diff, |s: &mut State| &mut s.diff).build(s, k);
    col()
        .key("detail-diff")
        .grow(1.0)
        .min_w(0.0)
        .self_stretch()
        .min_h(0.0)
        .child(bar)
        .child(el().w_full().h(1.0).fill(t.separator))
        .child(col().grow(1.0).min_h(0.0).w_full().child(view))
}

pub fn view(s: &State, cx: &mut Cx<State>, t: &tok::Theme) -> El {
    let pane = row().key("detail").w_full().grow(1.3).min_h(0.0);
    let d = match &s.detail {
        Some(Ok(d)) => d,
        Some(Err(e)) => return pane.center().child(text(e.clone()).font(type_::BODY).color(t.text_secondary)),
        None => return pane,
    };
    let right = match s.selected_file {
        Some(_) => diff(s, &Kit::neutral(cx.system_dark()), t),
        None => info(d, t),
    };
    pane.child(files(s, d, t)).child(el().w(1.0).self_stretch().fill(t.separator)).child(right)
}
