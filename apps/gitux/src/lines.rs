//! Staging, unstaging and discarding the lines selected in a Local Changes diff. Click or drag
//! on the diff's line numbers to select lines (a whole hunk is just a longer selection); the
//! diff bar then offers to stage or discard them, or to unstage them from a staged file.

use gitux_git::partial::{self, PatchHunk, PatchKind, PatchLine};
use gitux_git::{ChangeKind, FileChange, FileVersions, Side};
use rune_kit::diff::{DiffOptions, FileDiff, LineKind, LineRange, Side as DiffSide};

use crate::State;
use crate::confirm::Confirm;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineAction {
    Stage,
    Unstage,
    Discard,
}

fn text(b: &Option<Vec<u8>>) -> String {
    b.as_deref().map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default()
}

/// Whether `b` holds binary data: a NUL in its first 8000 bytes, as git decides.
pub(crate) fn is_binary(b: &Option<Vec<u8>>) -> bool {
    b.as_deref().is_some_and(|b| b.iter().take(8000).any(|&c| c == 0))
}

/// The diff gitux shows for `change`, built from `v` with `opts`. A binary file gets no lines,
/// so the diff shows a note for it instead of its bytes as text.
pub(crate) fn file_diff(change: &FileChange, v: &FileVersions, opts: DiffOptions) -> FileDiff {
    let (old_path, new_path) = match change.kind {
        ChangeKind::Added => (None, Some(change.path.clone())),
        ChangeKind::Deleted => (Some(change.path.clone()), None),
        _ => (Some(change.from.clone().unwrap_or_else(|| change.path.clone())), Some(change.path.clone())),
    };
    if is_binary(&v.old) || is_binary(&v.new) {
        let mut d = FileDiff::between(old_path, new_path, "", "");
        d.binary = true;
        d.hunks.clear();
        return d;
    }
    FileDiff::between_with(old_path, new_path, &text(&v.old), &text(&v.new), opts)
}

/// The positions, counted through every hunk's lines in order, that `sel` runs between.
fn selected_span(d: &FileDiff, sel: LineRange) -> Option<(usize, usize)> {
    let find = |side: DiffSide, n: u32| {
        d.hunks.iter().flat_map(|h| &h.lines).position(|l| match side {
            DiffSide::Old => l.old == Some(n),
            DiffSide::New => l.new == Some(n),
        })
    };
    let a = find(sel.start.side, sel.start.line)?;
    let b = find(sel.end.side, sel.end.line)?;
    Some((a.min(b), a.max(b)))
}

/// `d`'s hunks for `partial::apply`, each changed line applied when `take` says so for whether
/// it is selected.
fn patch(d: &FileDiff, span: (usize, usize), take: impl Fn(bool) -> bool) -> Vec<PatchHunk> {
    let mut at = 0;
    d.hunks
        .iter()
        .map(|h| PatchHunk {
            old_start: h.old_start,
            old_count: h.old_count,
            lines: h
                .lines
                .iter()
                .map(|l| {
                    let selected = (span.0..=span.1).contains(&at);
                    at += 1;
                    PatchLine {
                        kind: match l.kind {
                            LineKind::Context => PatchKind::Context,
                            LineKind::Added => PatchKind::Added,
                            LineKind::Removed => PatchKind::Removed,
                        },
                        new: l.new,
                        text: l.text.clone(),
                        apply: take(selected),
                    }
                })
                .collect(),
        })
        .collect()
}

impl State {
    /// How many added or removed lines the diff's selection covers.
    pub(crate) fn selected_changes(&self) -> usize {
        let (Some(sel), Some(d)) = (self.diff.selection(), self.diff.files().first()) else { return 0 };
        let Some((a, b)) = selected_span(d, sel) else { return 0 };
        d.hunks.iter().flat_map(|h| &h.lines).skip(a).take(b - a + 1).filter(|l| l.kind != LineKind::Context).count()
    }

    /// Asks before discarding the selected lines; stages or unstages them straight away.
    pub(crate) fn line_action(&mut self, action: LineAction) {
        match action {
            LineAction::Discard if self.settings.general.confirm_discard => {
                self.confirm = Some(Confirm::DiscardLines(self.selected_changes()));
            }
            _ => self.apply_lines(action),
        }
    }

    /// Stages, unstages or discards the selected lines of the shown change.
    pub(crate) fn apply_lines(&mut self, action: LineAction) {
        let Some((side, path)) = self.selected_change.clone() else { return };
        let Some(sel) = self.diff.selection() else { return };
        let Some(change) = self.status.side(side).iter().find(|f| f.path == path).cloned() else { return };
        if matches!(change.kind, ChangeKind::Renamed | ChangeKind::Copied | ChangeKind::Conflicted) {
            self.notice = Some("Lines of renamed, copied or conflicted files can't be staged on their own yet.".into());
            return;
        }
        let Some(repo) = &self.repo else { return };
        // Read both sides again, so the lines picked match the file as it is now.
        let versions = match repo.working_versions(side, &change) {
            Ok(v) => v,
            Err(e) => {
                self.notice = Some(e.to_string());
                return;
            }
        };
        // Patches are cut from the exact diff, whitespace and all, whatever the view shows.
        let d = file_diff(&change, &versions, DiffOptions::new());
        let Some(span) = selected_span(&d, sel) else {
            self.notice = Some("The file changed; select the lines again.".into());
            return;
        };
        let (old, new) = (text(&versions.old), text(&versions.new));
        let new_lines = new.lines().count() as u32;
        let new_nl = new.is_empty() || new.ends_with('\n');
        // Staging makes the selected changes on top of the index; unstaging and discarding make
        // every change but the selected ones, on top of HEAD and the index.
        let take_selected = action == LineAction::Stage;
        let hunks = patch(&d, span, |selected| selected == take_selected);
        let result = partial::apply(&old, &hunks, new_lines, new_nl);
        let ok = self.run(|r| match (action, side) {
            (LineAction::Stage, Side::Unstaged) => r.stage_content(&path, result.as_bytes(), true),
            (LineAction::Unstage, Side::Staged) => r.stage_content(&path, result.as_bytes(), false),
            (LineAction::Discard, Side::Unstaged) => r.write_working_file(&path, result.as_bytes()),
            _ => Ok(()),
        });
        if ok {
            self.diff.set_selection(None);
        }
    }
}
