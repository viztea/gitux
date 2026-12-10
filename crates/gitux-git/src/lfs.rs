//! Git LFS awareness. A file tracked with LFS is stored in git as a small
//! pointer (its object id and size) while the real content lives in
//! `.git/lfs/objects`.
//!
//! - [`Repo::uses_lfs`] tells whether the repository tracks anything with LFS,
//!   and [`lfs_installed`] whether the `git-lfs` program is there to fetch and
//!   check out those files; without it, they stay pointers in the working tree.
//! - [`Repo::resolve_lfs`] swaps pointers in a diff's sides for the content
//!   they point at, when that content has been downloaded, so an LFS image
//!   diffs as an image and a changed binary shows its real sizes rather than
//!   two pointers.

use std::path::PathBuf;
use std::sync::OnceLock;

use gitux_log::Logged;

use crate::{FileVersions, Repo};

/// The first line of every LFS pointer file.
const SPEC: &str = "version https://git-lfs.github.com/spec/v1";

/// Objects bigger than this stay pointers in a diff rather than being read into
/// memory.
const DIFF_LIMIT: u64 = 64 * 1024 * 1024;

/// What an LFS pointer file says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LfsPointer {
  /// The object's SHA-256, in hex.
  pub oid: String,
  /// Its size in bytes.
  pub size: u64
}

/// Reads `bytes` as an LFS pointer file, or `None` when it isn't one.
pub fn parse_pointer(bytes: &[u8]) -> Option<LfsPointer> {
  // Pointers are a few lines of text, well under a kilobyte.
  if bytes.len() > 1024 {
    return None;
  }
  let text = std::str::from_utf8(bytes).ok()?;
  let mut lines = text.lines();
  if lines.next()?.trim() != SPEC {
    return None;
  }
  let (mut oid, mut size) = (None, None);
  for l in lines {
    if let Some(o) = l.strip_prefix("oid sha256:") {
      oid = Some(o.trim().to_string())
        .filter(|o| o.len() == 64 && o.chars().all(|c| c.is_ascii_hexdigit()));
    } else if let Some(s) = l.strip_prefix("size ") {
      size = s.trim().parse().ok();
    }
  }
  Some(LfsPointer { oid: oid?, size: size? })
}

/// Whether the `git-lfs` program is installed (`git lfs version` runs). Checked
/// once.
pub fn lfs_installed() -> bool {
  static INSTALLED: OnceLock<bool> = OnceLock::new();
  *INSTALLED.get_or_init(|| {
    crate::config::git_command()
      .args(["lfs", "version"])
      .stdin(std::process::Stdio::null())
      .stdout(std::process::Stdio::null())
      .stderr(std::process::Stdio::null())
      .logged_output(gitux_log::Kind::Git)
      .is_ok_and(|o| o.status.success())
  })
}

impl Repo {
  /// Whether the repository tracks files with LFS: some attributes file it
  /// reads at the top (`.gitattributes`, `.git/info/attributes`) sends a
  /// pattern through `filter=lfs`.
  pub fn uses_lfs(&self) -> bool {
    let files = [
      self.root().join(".gitattributes"),
      self.repo.common_dir().join("info").join("attributes")
    ];
    files.iter().any(|f| {
      std::fs::read_to_string(f).is_ok_and(|t| {
        t.lines()
          .any(|l| !l.trim_start().starts_with('#') && l.contains("filter=lfs"))
      })
    })
  }

  /// Where the object `p` points at is stored, when it has been downloaded.
  pub fn lfs_object(&self, p: &LfsPointer) -> Option<PathBuf> {
    let path = self
      .repo
      .common_dir()
      .join("lfs")
      .join("objects")
      .join(&p.oid[..2])
      .join(&p.oid[2..4])
      .join(&p.oid);
    path.is_file().then_some(path)
  }

  /// `v` with each side that is an LFS pointer replaced by the content it
  /// points at, when that is downloaded and not huge; other sides are left as
  /// they are.
  pub fn resolve_lfs(&self, v: FileVersions) -> FileVersions {
    let resolve = |side: Option<Vec<u8>>| {
      let bytes = side?;
      let content = parse_pointer(&bytes)
        .filter(|p| p.size <= DIFF_LIMIT)
        .and_then(|p| self.lfs_object(&p))
        .and_then(|path| std::fs::read(path).ok());
      Some(content.unwrap_or(bytes))
    };
    FileVersions { old: resolve(v.old), new: resolve(v.new) }
  }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
  use std::process::Command;

  use super::*;
  use crate::{ChangeKind, FileChange, Side};

  fn pointer(oid: &str, size: usize) -> String {
    format!("{SPEC}\noid sha256:{oid}\nsize {size}\n")
  }

  #[test]
  fn pulling_runs_git_lfs_pull() {
    assert_eq!(crate::RemoteJob::LfsPull.args(), ["lfs", "pull"]);
    assert_eq!(crate::RemoteJob::LfsPull.progress(), "Pulling LFS objects…");
  }

  #[test]
  fn parses_pointers_and_nothing_else() {
    let oid = "a".repeat(64);
    assert_eq!(
      parse_pointer(pointer(&oid, 12).as_bytes()),
      Some(LfsPointer { oid: oid.clone(), size: 12 })
    );
    assert_eq!(parse_pointer(b"just text\n"), None);
    assert_eq!(
      parse_pointer(format!("{SPEC}\noid sha256:short\nsize 1\n").as_bytes()),
      None
    );
    assert_eq!(parse_pointer(format!("{SPEC}\nsize 1\n").as_bytes()), None);
  }

  #[test]
  fn diffs_show_downloaded_content_instead_of_pointers() {
    let dir = std::env::temp_dir().join(format!("gitux-lfs-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let git = |args: &[&str]| {
      let out = Command::new("git")
        .args([
          "-c",
          "user.name=T",
          "-c",
          "user.email=t@example.com",
          "-c",
          "commit.gpgsign=false"
        ])
        .args(args)
        .current_dir(&dir)
        .output()
        .unwrap();
      assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
      );
      String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    git(&["init", "-q", "-b", "main"]);
    let repo = Repo::discover(&dir).unwrap();
    assert!(!repo.uses_lfs());
    // What git-lfs would leave behind: the attributes, a pointer in git, the
    // object stored.
    std::fs::write(
      dir.join(".gitattributes"),
      "*.bin filter=lfs diff=lfs merge=lfs -text\n"
    )
    .unwrap();
    assert!(repo.uses_lfs());
    let (old_oid, new_oid) = ("1".repeat(64), "2".repeat(64));
    std::fs::write(dir.join("big.bin"), pointer(&old_oid, 3)).unwrap();
    git(&[
      "-c",
      "filter.lfs.clean=cat",
      "-c",
      "filter.lfs.smudge=cat",
      "add",
      "-A"
    ]);
    git(&[
      "-c",
      "filter.lfs.clean=cat",
      "-c",
      "filter.lfs.smudge=cat",
      "commit",
      "-q",
      "-m",
      "one"
    ]);
    std::fs::write(dir.join("big.bin"), pointer(&new_oid, 4)).unwrap();
    git(&[
      "-c",
      "filter.lfs.clean=cat",
      "-c",
      "filter.lfs.smudge=cat",
      "commit",
      "-q",
      "-am",
      "two"
    ]);
    let store = |oid: &str, body: &[u8]| {
      let p = dir
        .join(".git/lfs/objects")
        .join(&oid[..2])
        .join(&oid[2..4]);
      std::fs::create_dir_all(&p).unwrap();
      std::fs::write(p.join(oid), body).unwrap();
    };
    store(&new_oid, b"NEW!");

    let id = git(&["rev-parse", "HEAD"]);
    let change = FileChange {
      path: "big.bin".into(),
      from: None,
      kind: ChangeKind::Modified
    };
    let v = repo.resolve_lfs(repo.file_versions(&id, &change).unwrap());
    assert_eq!(
      v.new.as_deref(),
      Some(&b"NEW!"[..]),
      "the downloaded side shows its content"
    );
    assert!(
      parse_pointer(v.old.as_deref().unwrap()).is_some(),
      "the missing one stays a pointer"
    );

    store(&old_oid, b"old");
    let v = repo.file_versions(&id, &change).unwrap();
    assert_eq!(
      v.old.as_deref(),
      Some(&b"old"[..]),
      "file_versions resolves on its own"
    );

    // A working copy checked out with git-lfs holds the content while the index
    // holds the pointer: the unstaged diff compares content with content.
    std::fs::write(dir.join("big.bin"), b"EDIT").unwrap();
    let v = repo.working_versions(Side::Unstaged, &change).unwrap();
    assert_eq!(v.old.as_deref(), Some(&b"NEW!"[..]));
    assert_eq!(v.new.as_deref(), Some(&b"EDIT"[..]));
    std::fs::remove_dir_all(&dir).ok();
  }
}
