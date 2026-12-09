//! The merge view: a conflicted file in three aligned columns, ours | result | theirs. The
//! file's conflict markers split it into common text and conflict hunks; for each hunk the user
//! picks ours, theirs or both (ours then theirs), and Save and Stage writes the result over the
//! working file and stages it. Long runs of common text are folded to a few lines of context.

use gitux_git::{ConflictVersions, Repo, Take};
use rune::tok;
use rune::{Color, El, ScrollSpec, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

use crate::style::{self, EDGE, GUTTER, ICON_GAP, ROW_H};
use crate::{State, icons};

/// A code line's height, as the diff view draws them.
const LINE_H: f32 = 18.0;
/// Lines of common text kept on each side of a conflict when the rest is folded.
const CONTEXT: usize = 3;

/// Which side a conflict hunk resolves to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Ours,
    Theirs,
    /// Ours, then theirs.
    Both,
}

/// A stretch of the conflicted file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Chunk {
    /// Text both sides agree on (or git merged cleanly).
    Same(Vec<String>),
    /// A conflict hunk: each side's lines, and what the user picked.
    Conflict { ours: Vec<String>, theirs: Vec<String>, pick: Option<Pick> },
}

/// A conflicted file open in the merge view.
pub struct Merge {
    pub path: String,
    pub chunks: Vec<Chunk>,
    /// Whether the file ends with a newline.
    trailing_newline: bool,
    /// Why the file can't be shown as hunks (no markers left, binary, unreadable), when it
    /// can't; the header's whole-file actions still work.
    pub note: Option<String>,
}

/// Splits `text` at its conflict markers. `None` when it has none, or they don't pair up.
/// A diff3-style base section (`|||||||`) is dropped: the view shows only the two sides.
pub fn parse(text: &str) -> Option<(Vec<Chunk>, bool)> {
    enum At {
        Same,
        Ours,
        Base,
        Theirs,
    }
    let marker = |line: &str, m: &str| line.strip_prefix(m).is_some_and(|r| r.is_empty() || r.starts_with([' ', '\r']));
    let trailing = text.ends_with('\n');
    let body = text.strip_suffix('\n').unwrap_or(text);
    let mut chunks = Vec::new();
    let (mut same, mut ours, mut theirs) = (Vec::new(), Vec::new(), Vec::new());
    let mut at = At::Same;
    let mut any = false;
    for line in body.split('\n') {
        match at {
            At::Same if marker(line, "<<<<<<<") => {
                if !same.is_empty() {
                    chunks.push(Chunk::Same(std::mem::take(&mut same)));
                }
                at = At::Ours;
            }
            At::Same => same.push(line.to_string()),
            At::Ours if marker(line, "|||||||") => at = At::Base,
            At::Ours | At::Base if marker(line, "=======") => at = At::Theirs,
            At::Ours => ours.push(line.to_string()),
            At::Base => {}
            At::Theirs if marker(line, ">>>>>>>") => {
                chunks.push(Chunk::Conflict { ours: std::mem::take(&mut ours), theirs: std::mem::take(&mut theirs), pick: None });
                any = true;
                at = At::Same;
            }
            At::Theirs => theirs.push(line.to_string()),
        }
    }
    if !matches!(at, At::Same) || !any {
        return None;
    }
    if !same.is_empty() {
        chunks.push(Chunk::Same(same));
    }
    Some((chunks, trailing))
}

impl Merge {
    /// Reads conflicted `path` from the working tree and splits it into hunks.
    pub fn load(repo: &Repo, path: &str) -> Merge {
        let mut m = Merge { path: path.to_string(), chunks: Vec::new(), trailing_newline: true, note: None };
        let bytes = match std::fs::read(repo.root().join(path)) {
            Ok(b) => b,
            Err(_) => {
                let v = repo.conflict_versions(path).unwrap_or_default();
                m.note = Some(Self::missing_note(&v));
                return m;
            }
        };
        let Ok(text) = String::from_utf8(bytes) else {
            m.note = Some("This file isn't text. Take ours or theirs for the whole file.".into());
            return m;
        };
        match parse(&text) {
            Some((chunks, trailing)) => {
                m.chunks = chunks;
                m.trailing_newline = trailing;
            }
            None => {
                m.note = Some(
                    "No conflict markers are left in this file. Mark it resolved as it is, or take ours or theirs.".into(),
                )
            }
        }
        m
    }

    fn missing_note(v: &ConflictVersions) -> String {
        match (v.ours.is_some(), v.theirs.is_some()) {
            (true, false) => "Theirs deleted this file and ours changed it. Keep ours, or take theirs to delete it.".into(),
            (false, true) => "Ours deleted this file and theirs changed it. Take theirs to keep it, or ours to delete it.".into(),
            _ => "The file isn't in the working tree. Take ours or theirs.".into(),
        }
    }

    /// How many conflict hunks there are, and how many have a pick.
    pub fn progress(&self) -> (usize, usize) {
        let picks: Vec<bool> =
            self.chunks.iter().filter_map(|c| if let Chunk::Conflict { pick, .. } = c { Some(pick.is_some()) } else { None }).collect();
        (picks.iter().filter(|p| **p).count(), picks.len())
    }

    /// The resolved file, or `None` while a hunk has no pick.
    pub fn result(&self) -> Option<String> {
        let mut lines: Vec<&str> = Vec::new();
        for c in &self.chunks {
            match c {
                Chunk::Same(l) => lines.extend(l.iter().map(String::as_str)),
                Chunk::Conflict { ours, theirs, pick } => match (*pick)? {
                    Pick::Ours => lines.extend(ours.iter().map(String::as_str)),
                    Pick::Theirs => lines.extend(theirs.iter().map(String::as_str)),
                    Pick::Both => lines.extend(ours.iter().chain(theirs).map(String::as_str)),
                },
            }
        }
        let mut out = lines.join("\n");
        if self.trailing_newline && !lines.is_empty() {
            out.push('\n');
        }
        Some(out)
    }

    /// Sets (or, with `None`, clears) the pick of chunk `i`.
    pub fn pick(&mut self, i: usize, to: Option<Pick>) {
        if let Some(Chunk::Conflict { pick, .. }) = self.chunks.get_mut(i) {
            *pick = to;
        }
    }
}

impl State {
    pub(crate) fn pick_hunk(&mut self, i: usize, pick: Option<Pick>) {
        if let Some(m) = &mut self.in_progress.merge {
            m.pick(i, pick);
        }
    }

    /// Writes the merge view's result over the working file and stages it.
    pub(crate) fn save_merge(&mut self) {
        let Some(m) = &self.in_progress.merge else { return };
        let Some(result) = m.result() else {
            self.notice = Some("Pick ours, theirs or both for every conflict first.".into());
            return;
        };
        let path = m.path.clone();
        if self.run(|r| r.resolve_with(&path, result.as_bytes())) {
            self.in_progress.merge = None;
        }
    }
}

/// A run of code lines in one column, padded with blank lines to `rows`.
fn lines(lines: &[String], rows: usize, color: Color, fill: Option<Color>) -> El {
    let mut c = col().grow(1.0).min_w(0.0).self_stretch();
    if let Some(f) = fill {
        c = c.fill(f);
    }
    for l in lines {
        let shown = l.replace('\t', "    ").trim_end_matches('\r').to_string();
        c = c.child(row().w_full().h(LINE_H).pl(GUTTER).pr(EDGE).items_center().child(text(shown).font(style::MONO).color(color).truncate()));
    }
    for _ in lines.len()..rows {
        c = c.child(el().w_full().h(LINE_H));
    }
    c
}

fn vline() -> El {
    el().w(1.0).self_stretch().fill(style::line())
}

/// Three cells side by side, split by hairlines.
fn three(a: El, b: El, c: El) -> El {
    row().w_full().child(a).child(vline()).child(b).child(vline()).child(c)
}

/// A folded run of common lines.
fn fold(n: usize) -> El {
    let label = if n == 1 { "1 unchanged line".to_string() } else { format!("{n} unchanged lines") };
    let cell = || {
        row()
            .grow(1.0)
            .min_w(0.0)
            .h(LINE_H)
            .pl(GUTTER)
            .items_center()
            .fill(style::panel())
            .child(text(label.clone()).font(style::MONO_SMALL).color(style::faint()))
    };
    three(cell(), cell(), cell())
}

fn same(lines_in: &[String], first: bool, last: bool) -> Vec<El> {
    let n = lines_in.len();
    let head = if first { 0 } else { CONTEXT.min(n) };
    let tail = if last { 0 } else { CONTEXT.min(n - head) };
    let all = |l: &[String]| three(lines(l, l.len(), style::dim(), None), lines(l, l.len(), style::dim(), None), lines(l, l.len(), style::dim(), None));
    if n <= head + tail + 1 {
        return vec![all(lines_in)];
    }
    let mut out = Vec::new();
    if head > 0 {
        out.push(all(&lines_in[..head]));
    }
    out.push(fold(n - head - tail));
    if tail > 0 {
        out.push(all(&lines_in[n - tail..]));
    }
    out
}

/// A conflict hunk: a strip naming it with the pick buttons, then each side's lines and the
/// result's.
fn conflict(i: usize, number: usize, ours: &[String], theirs: &[String], pick: Option<Pick>, k: &Kit, t: &tok::Theme) -> El {
    let picked = |p: Pick| pick == Some(p) || (pick == Some(Pick::Both) && p != Pick::Both);
    let strip = || row().grow(1.0).min_w(0.0).h(ROW_H).pl(GUTTER).pr(EDGE).gap(ICON_GAP).items_center().fill(style::panel());
    let button = |icon: &'static rune::Icon, help: &str, key: &str, p: Pick| {
        let to = if pick == Some(p) { None } else { Some(p) };
        style::icon_button(icon, help).pressed(pick == Some(p)).on_press(move |s: &mut State| s.pick_hunk(i, to)).build(k).key(format!("{key}:{i}"))
    };
    let tag = |label: String, on: bool| text(label).font(style::SMALL).color(if on { style::accent() } else { style::dim() });
    let ours_strip = strip()
        .child(tag(format!("Conflict {number}"), false))
        .child(el().grow(1.0))
        .child(button(&icons::TAKE_OURS, "Take ours", "pick-ours", Pick::Ours));
    let status = match pick {
        None => "Unresolved",
        Some(Pick::Ours) => "Ours",
        Some(Pick::Theirs) => "Theirs",
        Some(Pick::Both) => "Ours, then theirs",
    };
    let result_strip = strip()
        .child(text(status).font(style::SMALL).color(if pick.is_some() { style::accent() } else { style::danger() }))
        .child(el().grow(1.0))
        .child(button(&icons::TAKE_BOTH, "Take both, ours first", "pick-both", Pick::Both));
    let theirs_strip = strip()
        .child(button(&icons::TAKE_THEIRS, "Take theirs", "pick-theirs", Pick::Theirs))
        .child(el().grow(1.0))
        .child(tag(format!("Conflict {number}"), false));

    let rows = ours.len().max(theirs.len()).max(1);
    let side_fill = |p: Pick| Some(if picked(p) { style::accent().alpha(0.12) } else { style::raised() });
    let result_lines: Vec<String> = match pick {
        None => Vec::new(),
        Some(Pick::Ours) => ours.to_vec(),
        Some(Pick::Theirs) => theirs.to_vec(),
        Some(Pick::Both) => ours.iter().chain(theirs).cloned().collect(),
    };
    let result = match pick {
        None => col()
            .grow(1.0)
            .min_w(0.0)
            .self_stretch()
            .fill(style::danger().alpha(0.10))
            .child(row().h(LINE_H).pl(GUTTER).items_center().child(text("Pick ours, theirs or both").font(style::SMALL).color(style::faint())))
            .child(lines(&[], rows.saturating_sub(1), t.text, None)),
        Some(_) => lines(&result_lines, rows.max(result_lines.len()), t.text, Some(style::accent().alpha(0.12))),
    };
    let rows = rows.max(result_lines.len());
    col()
        .key(format!("hunk:{i}"))
        .w_full()
        .child(style::hline())
        .child(three(ours_strip, result_strip, theirs_strip))
        .child(style::hline())
        .child(three(
            lines(ours, rows, t.text, side_fill(Pick::Ours)),
            result,
            lines(theirs, rows, t.text, side_fill(Pick::Theirs)),
        ))
        .child(style::hline())
}

pub fn view(s: &State, m: &Merge, k: &Kit, t: &tok::Theme) -> El {
    let (ours_name, theirs_name) = s.side_names();
    let (done, total) = m.progress();
    let path = m.path.clone();
    let (p1, p2) = (path.clone(), path.clone());
    let mut header = row()
        .key("merge-bar")
        .w_full()
        .h(style::STRIP_H)
        .pl(GUTTER)
        .pr(EDGE)
        .gap(ICON_GAP)
        .items_center()
        .fill(style::panel())
        .child(style::glyph(&icons::WARNING, style::danger()))
        .child(text(m.path.clone()).font(style::STRONG).color(t.text).truncate_middle().min_w(0.0).shrink());
    if total > 0 {
        header = header.child(text(format!("{done} of {total} resolved")).font(style::MONO_SMALL).color(style::dim()));
    }
    header = header
        .child(el().grow(1.0))
        .child(style::icon_button(&icons::TAKE_OURS, "Take ours for the whole file").on_press(move |s: &mut State| s.take_side(Take::Ours, &p1)).build(k).key("merge-ours"))
        .child(
            style::icon_button(&icons::TAKE_THEIRS, "Take theirs for the whole file")
                .on_press(move |s: &mut State| s.take_side(Take::Theirs, &p2))
                .build(k)
                .key("merge-theirs"),
        );
    if total > 0 {
        let ready = done == total;
        header = header.child(
            Button::new("Save and Stage")
                .icon(&icons::RESOLVED)
                .variant(if ready { ButtonVariant::Submit } else { ButtonVariant::Neutral })
                .on_press(|s: &mut State| s.save_merge())
                .build(k)
                .key("merge-save"),
        );
    } else {
        header = header.child(
            style::icon_button(&icons::RESOLVED, "Mark resolved")
                .on_press(move |s: &mut State| s.mark_resolved(&path))
                .build(k)
                .key("merge-resolve"),
        );
    }
    let mut pane = col().key("merge-view").grow(1.0).min_w(0.0).self_stretch().child(header).child(style::hline());
    if let Some(note) = &m.note {
        return pane.child(col().grow(1.0).w_full().center().padding(24.0).child(text(note.clone()).font(style::BODY).color(style::dim())));
    }
    let title = |icon: &'static rune::Icon, label: String| {
        row()
            .grow(1.0)
            .min_w(0.0)
            .h(ROW_H)
            .pl(GUTTER)
            .gap(ICON_GAP)
            .items_center()
            .child(style::glyph(icon, style::dim()))
            .child(style::label(&label))
    };
    pane = pane
        .child(
            three(
                title(&icons::TAKE_OURS, format!("Ours: {ours_name}")),
                title(&icons::RESOLVED, "Result".into()),
                title(&icons::TAKE_THEIRS, format!("Theirs: {theirs_name}")),
            )
            .key("merge-columns"),
        )
        .child(style::hline());
    let mut body = col().key("merge-body").w_full();
    let last = m.chunks.len().saturating_sub(1);
    let mut number = 0;
    for (i, c) in m.chunks.iter().enumerate() {
        match c {
            Chunk::Same(l) => {
                for e in same(l, i == 0, i == last) {
                    body = body.child(e);
                }
            }
            Chunk::Conflict { ours, theirs, pick } => {
                number += 1;
                body = body.child(conflict(i, number, ours, theirs, *pick, k, t));
            }
        }
    }
    pane.child(style::scrolls(col().w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec { stick_bottom: false }).child(body)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_at_markers_and_builds_each_pick() {
        let text = "a\n<<<<<<< HEAD\nours\n=======\ntheirs 1\ntheirs 2\n>>>>>>> feature\nb\n";
        let (chunks, trailing) = parse(text).unwrap_or_default();
        assert!(trailing);
        assert_eq!(chunks.len(), 3);
        let mut m = Merge { path: "x".into(), chunks, trailing_newline: trailing, note: None };
        assert_eq!(m.progress(), (0, 1));
        assert_eq!(m.result(), None);
        m.pick(1, Some(Pick::Ours));
        assert_eq!(m.result().as_deref(), Some("a\nours\nb\n"));
        m.pick(1, Some(Pick::Theirs));
        assert_eq!(m.result().as_deref(), Some("a\ntheirs 1\ntheirs 2\nb\n"));
        m.pick(1, Some(Pick::Both));
        assert_eq!(m.result().as_deref(), Some("a\nours\ntheirs 1\ntheirs 2\nb\n"));
        assert_eq!(m.progress(), (1, 1));
    }

    #[test]
    fn drops_a_diff3_base_and_rejects_text_without_or_with_broken_markers() {
        let text = "<<<<<<< ours\nx\n||||||| base\nold\n=======\ny\n>>>>>>> theirs";
        let (chunks, trailing) = parse(text).unwrap_or_default();
        assert!(!trailing);
        assert_eq!(chunks, [Chunk::Conflict { ours: vec!["x".into()], theirs: vec!["y".into()], pick: None }]);
        assert!(parse("plain\ntext\n").is_none());
        assert!(parse("<<<<<<< ours\nx\n=======\n").is_none(), "unterminated");
        assert!(parse("<<<<<<<< eight is not a marker\n").is_none());
    }
}
