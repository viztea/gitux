//! Staging, unstaging and discarding some of a file's changed lines.
//!
//! The caller passes the diff it shows (its hunks, with each changed line marked to apply or
//! not) and the old text; [`apply`] builds the text with just the marked changes made. Staging
//! lines writes that text, built from the index and the working file, into the index;
//! unstaging builds it from HEAD and the index with the selected lines left out; discarding
//! builds it from the index and the working file with the selected lines left out, and writes
//! it to the working file.

use std::path::Path;

use crate::worktree::run_git;
use crate::{Error, Repo};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchKind {
    Context,
    Added,
    Removed,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PatchLine {
    pub kind: PatchKind,
    /// 1-based line number on the new side, unless removed.
    pub new: Option<u32>,
    pub text: String,
    /// Whether to make this change. Context lines ignore it.
    pub apply: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PatchHunk {
    /// As the hunk's `@@` header says: the line it starts at on the old side, or the line after
    /// which it inserts when it has no old lines.
    pub old_start: u32,
    pub old_count: u32,
    pub lines: Vec<PatchLine>,
}

/// `old` with the changes in `hunks` marked `apply` made and the rest left out. `new_lines` and
/// `new_final_newline` describe the new side, so a line added at its end keeps the new side's
/// final line break (or lack of one).
pub fn apply(old: &str, hunks: &[PatchHunk], new_lines: u32, new_final_newline: bool) -> String {
    let old_lines: Vec<&str> = old.lines().collect();
    let old_final_newline = old.is_empty() || old.ends_with('\n');
    // Each emitted line, and whether it must not end in a line break.
    let mut out: Vec<(&str, bool)> = Vec::new();
    let from_old = |i: usize| (old_lines[i], i + 1 == old_lines.len() && !old_final_newline);
    let mut cursor = 0usize;
    for h in hunks {
        let start = if h.old_count == 0 { h.old_start as usize } else { (h.old_start as usize).saturating_sub(1) };
        while cursor < start.min(old_lines.len()) {
            out.push(from_old(cursor));
            cursor += 1;
        }
        for l in &h.lines {
            match l.kind {
                PatchKind::Context => {
                    if cursor < old_lines.len() {
                        out.push(from_old(cursor));
                    }
                    cursor += 1;
                }
                PatchKind::Removed => {
                    if !l.apply && cursor < old_lines.len() {
                        out.push(from_old(cursor));
                    }
                    cursor += 1;
                }
                PatchKind::Added => {
                    if l.apply {
                        let last = l.new == Some(new_lines);
                        out.push((l.text.as_str(), last && !new_final_newline));
                    }
                }
            }
        }
    }
    while cursor < old_lines.len() {
        out.push(from_old(cursor));
        cursor += 1;
    }
    let mut s = String::new();
    for (i, (line, no_break)) in out.iter().enumerate() {
        s.push_str(line);
        if !(i + 1 == out.len() && *no_break) {
            s.push('\n');
        }
    }
    s
}

impl Repo {
    /// Puts `content` in the index as `path`'s staged version, keeping its mode. With
    /// `clean`, git's clean filters (line endings, LFS) run on it first, as `git add` would.
    pub fn stage_content(&self, path: &str, content: &[u8], clean: bool) -> Result<(), Error> {
        let root = self.root();
        let mut args = vec!["hash-object", "-w", "--stdin"];
        // An LFS file's sides are read as the content its pointers point at (see
        // `Repo::resolve_lfs`), so it goes back through the filter to become a pointer again.
        let lfs = !clean && self.index_blob(path)?.as_deref().and_then(crate::lfs::parse_pointer).is_some();
        if clean || lfs {
            args.extend(["--path", path]);
        } else {
            args.push("--no-filters");
        }
        let id = String::from_utf8_lossy(&run_git(root, &args, Some(content))?).trim().to_string();
        let staged = String::from_utf8_lossy(&run_git(root, &["ls-files", "-s", "--", path], None)?).to_string();
        let mode = match staged.split_whitespace().next() {
            Some(m) => m.to_string(),
            None if is_executable(&root.join(path)) => "100755".into(),
            None => "100644".into(),
        };
        run_git(root, &["update-index", "--add", "--cacheinfo", &format!("{mode},{id},{path}")], None).map(drop)
    }

    /// Overwrites the working file at `path` with `content`.
    pub fn write_working_file(&self, path: &str, content: &[u8]) -> Result<(), Error> {
        std::fs::write(self.root().join(path), content).map_err(|e| Error::Git(format!("writing {path}: {e}")))
    }
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata().is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(_: &Path) -> bool {
    false
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn line(kind: PatchKind, new: Option<u32>, text: &str, apply: bool) -> PatchLine {
        PatchLine { kind, new, text: text.into(), apply }
    }

    /// old: a b c d e; new: a B c d e f (b → B, f added at the end).
    fn hunks(take_b: bool, take_f: bool) -> Vec<PatchHunk> {
        use PatchKind::*;
        vec![
            PatchHunk {
                old_start: 1,
                old_count: 3,
                lines: vec![
                    line(Context, Some(1), "a", false),
                    line(Removed, None, "b", take_b),
                    line(Added, Some(2), "B", take_b),
                    line(Context, Some(3), "c", false),
                ],
            },
            PatchHunk { old_start: 5, old_count: 0, lines: vec![line(Added, Some(6), "f", take_f)] },
        ]
    }

    #[test]
    fn applies_only_the_picked_changes() {
        let old = "a\nb\nc\nd\ne\n";
        assert_eq!(apply(old, &hunks(true, true), 6, true), "a\nB\nc\nd\ne\nf\n");
        assert_eq!(apply(old, &hunks(true, false), 6, true), "a\nB\nc\nd\ne\n");
        assert_eq!(apply(old, &hunks(false, true), 6, true), "a\nb\nc\nd\ne\nf\n");
        assert_eq!(apply(old, &hunks(false, false), 6, true), old);
    }

    #[test]
    fn keeps_missing_final_newlines() {
        assert_eq!(apply("a\nb\nc\nd\ne", &hunks(true, false), 6, true), "a\nB\nc\nd\ne");
        assert_eq!(apply("a\nb\nc\nd\ne\n", &hunks(false, true), 6, false), "a\nb\nc\nd\ne\nf");
    }

    #[test]
    fn a_new_file_stages_only_the_picked_lines() {
        use PatchKind::*;
        let h = vec![PatchHunk {
            old_start: 0,
            old_count: 0,
            lines: vec![line(Added, Some(1), "one", true), line(Added, Some(2), "two", false)],
        }];
        assert_eq!(apply("", &h, 2, true), "one\n");
    }
}
