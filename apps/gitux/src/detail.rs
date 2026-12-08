//! The pane under the history: the selected commit's message and metadata on the left, the
//! files it changed on the right.

use gitux_git::{ChangeKind, CommitDetail, Signature};
use rune::tok::{self, type_};
use rune::{Color, El, ScrollSpec, col, el, oklch, row, text};

use crate::format_time;

const HEIGHT: f32 = 280.0;
const FILES_W: f32 = 380.0;

/// The letter and colour a change shows with, as Fork marks them.
fn badge(kind: ChangeKind) -> (&'static str, Color) {
    match kind {
        ChangeKind::Added => ("A", oklch(0.72, 0.16, 150.0)),
        ChangeKind::Modified => ("M", oklch(0.78, 0.15, 75.0)),
        ChangeKind::Deleted => ("D", oklch(0.66, 0.19, 25.0)),
        ChangeKind::Renamed => ("R", oklch(0.68, 0.15, 256.0)),
        ChangeKind::Copied => ("C", oklch(0.68, 0.15, 300.0)),
    }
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
    col().grow(1.0).min_w(0.0).h_full().min_h(0.0).scroll(ScrollSpec { stick_bottom: false }).child(c)
}

fn files(d: &CommitDetail, t: &tok::Theme) -> El {
    let count = match d.files.len() {
        1 => "1 changed file".to_string(),
        n => format!("{n} changed files"),
    };
    let mut list = col().key("detail-files").w_full().gap(1.0).padding(8.0);
    for f in &d.files {
        let (letter, color) = badge(f.kind);
        let path = match &f.from {
            Some(from) => format!("{from} → {}", f.path),
            None => f.path.clone(),
        };
        list = list.child(
            row()
                .key(format!("file:{}", f.path))
                .w_full()
                .gap(8.0)
                .px(8.0)
                .py(3.0)
                .items_center()
                .child(
                    el().size(16.0, 16.0).radius(4.0).fill(color.alpha(0.2)).center()
                        .child(text(letter).font(type_::SECTION).color(color)),
                )
                .child(col().grow(1.0).min_w(0.0).child(text(path).font(type_::BODY).color(t.text).truncate_middle())),
        );
    }
    col()
        .w(FILES_W)
        .h_full()
        .min_h(0.0)
        .fill(t.card)
        .child(row().w_full().px(16.0).py(8.0).child(text(count).font(type_::SECTION).color(t.text_secondary)))
        .child(el().w_full().h(1.0).fill(t.separator))
        .child(col().grow(1.0).min_h(0.0).w_full().scroll(ScrollSpec { stick_bottom: false }).child(list))
}

pub fn view(d: &Result<CommitDetail, String>, t: &tok::Theme) -> El {
    let pane = row().key("detail").w_full().h(HEIGHT).min_h(0.0);
    match d {
        Ok(d) => pane.child(info(d, t)).child(el().w(1.0).h_full().fill(t.separator)).child(files(d, t)),
        Err(e) => pane.center().child(text(e.clone()).font(type_::BODY).color(t.text_secondary)),
    }
}
