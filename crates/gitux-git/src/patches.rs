//! Patches: saving commits as `.patch` files to mail or attach, and applying a
//! patch someone sent.
//!
//! [`Repo::save_patches`] writes one mailbox-format file per commit (`git
//! format-patch`). [`Repo::apply_patch`] looks at the file: a mailbox (from
//! `format-patch`) is applied as commits with `git am -3`, which stops on
//! conflicts as [`crate::OperationKind::Am`]; a plain diff is applied to the
//! working tree and index with `git apply --3way`, leaving any conflicts in the
//! files for the merge view.

use std::path::{Path, PathBuf};

use crate::worktree::run_git;
use crate::{Error, Repo};

/// What applying a patch did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applied {
  /// A mailbox was applied as this many commits.
  Commits(usize),
  /// A plain diff was applied to the working tree and staged.
  Changes
}

/// Whether `text` is a mailbox, as `git format-patch` writes them: it opens
/// with a `From <id> <date>` line.
pub fn is_mailbox(text: &str) -> bool {
  let first = text
    .lines()
    .find(|l| !l.trim().is_empty())
    .unwrap_or_default();
  first
    .strip_prefix("From ")
    .and_then(|r| r.split_whitespace().next())
    .is_some_and(|id| id.len() >= 40 && id.chars().all(|c| c.is_ascii_hexdigit()))
}

/// How many patches a mailbox holds.
fn mailbox_count(text: &str) -> usize {
  text
    .lines()
    .filter(|l| {
      l.strip_prefix("From ")
        .and_then(|r| r.split_whitespace().next())
        .is_some_and(|id| id.len() >= 40 && id.chars().all(|c| c.is_ascii_hexdigit()))
    })
    .count()
}

impl Repo {
  /// Writes each of `ids`, in the order given, to its own numbered patch file
  /// in `dir` (`0001-Subject.patch`, ...), creating `dir` if needed. Returns
  /// the files written.
  pub fn save_patches(&self, ids: &[&str], dir: &Path) -> Result<Vec<PathBuf>, Error> {
    std::fs::create_dir_all(dir)
      .map_err(|e| Error::Git(format!("creating {}: {e}", dir.display())))?;
    let dir_arg = dir.display().to_string();
    let mut written = Vec::new();
    for (n, id) in ids.iter().enumerate() {
      let start = (n + 1).to_string();
      let out = run_git(
        self.root(),
        &[
          "format-patch",
          "-1",
          "--start-number",
          &start,
          "-o",
          &dir_arg,
          id,
          "--"
        ],
        None
      )?;
      written.extend(
        String::from_utf8_lossy(&out)
          .lines()
          .filter(|l| !l.is_empty())
          .map(PathBuf::from)
      );
    }
    Ok(written)
  }

  /// Applies the patch file at `path`; see the module for how.
  pub fn apply_patch(&self, path: &Path) -> Result<Applied, Error> {
    let text =
      std::fs::read(path).map_err(|e| Error::Git(format!("reading {}: {e}", path.display())))?;
    let text = String::from_utf8_lossy(&text);
    let file = path.display().to_string();
    if is_mailbox(&text) {
      let count = mailbox_count(&text);
      return match run_git(self.root(), &["am", "-3", "-q", "--", &file], None) {
        Ok(_) => Ok(Applied::Commits(count)),
        Err(e)
          if self
            .operation()
            .is_some_and(|o| o.kind == crate::OperationKind::Am) =>
        {
          let first = e
            .to_string()
            .lines()
            .find(|l| l.starts_with("Patch failed") || l.starts_with("error:"))
            .map(str::to_string);
          Err(Error::Git(match first {
            Some(why) => {
              format!("{why}\nResolve the conflicts, then continue, skip this patch or abort.")
            }
            None => "Applying the patches stopped on conflicts. Resolve them, then continue, skip \
                     this patch or abort."
              .into()
          }))
        }
        Err(e) => Err(e)
      };
    }
    match run_git(self.root(), &["apply", "--3way", "--", &file], None) {
      Ok(_) => Ok(Applied::Changes),
      Err(e) => {
        let conflicted = self
          .status()
          .map(|s| {
            s.unstaged
              .iter()
              .any(|f| f.kind == crate::ChangeKind::Conflicted)
          })
          .unwrap_or(false);
        if conflicted {
          Err(Error::Git(
            "The patch applied with conflicts. Resolve them in Local Changes.".into()
          ))
        } else {
          Err(e)
        }
      }
    }
  }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
  use std::process::Command;

  use super::*;

  struct Scratch(PathBuf);

  impl Scratch {
    fn new(name: &str) -> Self {
      let dir = std::env::temp_dir().join(format!("gitux-patches-{name}-{}", std::process::id()));
      std::fs::remove_dir_all(&dir).ok();
      std::fs::create_dir_all(dir.join("repo")).unwrap();
      let s = Scratch(dir);
      s.git(&["init", "-q", "-b", "main"]);
      for (k, v) in [
        ("user.name", "Tester"),
        ("user.email", "t@example.com"),
        ("commit.gpgsign", "false")
      ] {
        s.git(&["config", k, v]);
      }
      s
    }

    fn root(&self) -> PathBuf {
      self.0.join("repo")
    }

    fn git(&self, args: &[&str]) -> String {
      let out = Command::new("git")
        .args(args)
        .current_dir(self.root())
        .output()
        .unwrap();
      assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
      );
      String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    fn commit(&self, path: &str, contents: &str, msg: &str) -> String {
      std::fs::write(self.root().join(path), contents).unwrap();
      self.git(&["add", "-A"]);
      self.git(&["commit", "-q", "-m", msg]);
      self.git(&["rev-parse", "HEAD"])
    }

    fn repo(&self) -> Repo {
      Repo::discover(&self.root()).unwrap()
    }
  }

  impl Drop for Scratch {
    fn drop(&mut self) {
      std::fs::remove_dir_all(&self.0).ok();
    }
  }

  #[test]
  fn saved_patches_apply_back_as_commits() {
    let s = Scratch::new("round-trip");
    s.commit("a.txt", "a\n", "base");
    let one = s.commit("b.txt", "b\n", "Add b");
    let two = s.commit("c.txt", "c\n", "Add c");
    let out = s.0.join("out");
    let files = s.repo().save_patches(&[&one, &two], &out).unwrap();
    let names: Vec<String> = files
      .iter()
      .map(|f| f.file_name().unwrap().to_string_lossy().into_owned())
      .collect();
    assert_eq!(names, ["0001-Add-b.patch", "0002-Add-c.patch"]);
    let text = std::fs::read_to_string(&files[0]).unwrap();
    assert!(is_mailbox(&text), "{text}");

    s.git(&["reset", "-q", "--hard", "HEAD~2"]);
    for f in &files {
      assert_eq!(s.repo().apply_patch(f).unwrap(), Applied::Commits(1));
    }
    assert_eq!(s.git(&["log", "-2", "--format=%s"]), "Add c\nAdd b");
    assert!(s.root().join("c.txt").exists());
  }

  #[test]
  fn a_plain_diff_is_applied_and_staged() {
    let s = Scratch::new("diff");
    s.commit("a.txt", "one\n", "base");
    std::fs::write(s.root().join("a.txt"), "two\n").unwrap();
    let diff = s.git(&["diff"]);
    s.git(&["checkout", "--", "a.txt"]);
    let file = s.0.join("change.diff");
    std::fs::write(&file, format!("{diff}\n")).unwrap();
    assert!(!is_mailbox(&diff));
    assert_eq!(s.repo().apply_patch(&file).unwrap(), Applied::Changes);
    assert_eq!(
      std::fs::read_to_string(s.root().join("a.txt")).unwrap(),
      "two\n"
    );
    assert_eq!(
      s.repo().status().unwrap().staged.len(),
      1,
      "--3way stages what it applies"
    );
  }

  #[test]
  fn a_conflicting_mailbox_stops_as_an_operation() {
    let s = Scratch::new("am-conflict");
    let base = s.commit("a.txt", "base\n", "base");
    let theirs = s.commit("a.txt", "theirs\n", "Their edit");
    let files = s.repo().save_patches(&[&theirs], &s.0.join("out")).unwrap();
    s.git(&["reset", "-q", "--hard", &base]);
    s.commit("a.txt", "ours\n", "Our edit");

    let err = s.repo().apply_patch(&files[0]).unwrap_err().to_string();
    assert!(err.contains("continue, skip this patch or abort"), "{err}");
    let op = s.repo().operation().expect("am is in progress");
    assert_eq!(op.kind, crate::OperationKind::Am);
    assert_eq!(op.step, Some((1, 1)));
    assert!(op.describe().starts_with("Applying patches to main"));
    s.repo().abort_operation().unwrap();
    assert_eq!(s.repo().operation(), None);
    assert_eq!(s.git(&["log", "-1", "--format=%s"]), "Our edit");
  }
}
