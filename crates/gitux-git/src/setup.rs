//! Getting a repository to open: cloning one, or starting a new one in a
//! folder.

use std::path::{Path, PathBuf};

use crate::Error;
use crate::worktree::run_git;

/// The folder name `git clone` would pick for `url`: its last path part without
/// `.git`. `https://host/team/app.git`, `git@host:team/app.git` and `/srv/app` all give `app`.
pub fn clone_dir_name(url: &str) -> String {
  let url = url.trim().trim_end_matches('/');
  let url = url.strip_suffix("/.git").unwrap_or(url);
  let last = url.rsplit(['/', ':', '\\']).next().unwrap_or(url);
  let name = last.strip_suffix(".git").unwrap_or(last);
  name.to_string()
}

/// Clones `url` into `dest`, which must not exist yet or be empty, and returns
/// `dest`. Never prompts: credentials come from helpers or an SSH agent. Can
/// take a while; run it off the UI thread.
pub fn clone_repo(url: &str, dest: &Path) -> Result<PathBuf, Error> {
  let url = url.trim();
  if url.is_empty() {
    return Err(Error::Git("Enter the URL to clone.".into()));
  }
  let parent = dest
    .parent()
    .filter(|p| !p.as_os_str().is_empty())
    .unwrap_or(Path::new("."));
  std::fs::create_dir_all(parent)
    .map_err(|e| Error::Git(format!("creating {}: {e}", parent.display())))?;
  let dest_arg = dest.display().to_string();
  run_git(
    parent,
    &[
      "clone",
      "--quiet",
      "--recurse-submodules",
      "--",
      url,
      &dest_arg
    ],
    None
  )?;
  Ok(dest.to_path_buf())
}

/// Starts a new repository in `dir`, creating the folder if needed; `branch`
/// names the first branch (git's `init.defaultBranch` otherwise). A folder that
/// already is a repository is left as it is (git only re-initialises it).
pub fn init_repo(dir: &Path, branch: Option<&str>) -> Result<(), Error> {
  std::fs::create_dir_all(dir)
    .map_err(|e| Error::Git(format!("creating {}: {e}", dir.display())))?;
  let mut args = vec!["init", "-q"];
  if let Some(b) = branch.map(str::trim).filter(|b| !b.is_empty()) {
    args.extend(["-b", b]);
  }
  run_git(dir, &args, None).map(drop)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
  use std::process::Command;

  use super::*;

  #[test]
  fn names_the_folder_after_the_url() {
    assert_eq!(clone_dir_name("https://example.com/team/app.git"), "app");
    assert_eq!(clone_dir_name("git@example.com:team/app.git"), "app");
    assert_eq!(clone_dir_name("ssh://example.com/app/"), "app");
    assert_eq!(clone_dir_name("/srv/repos/app/.git"), "app");
    assert_eq!(clone_dir_name("C:\\repos\\app"), "app");
  }

  #[test]
  fn clones_a_local_bare_repository_and_inits_a_new_one() {
    let base = std::env::temp_dir().join(format!("gitux-setup-{}", std::process::id()));
    std::fs::remove_dir_all(&base).ok();
    let git = |dir: &Path, args: &[&str]| {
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
        .current_dir(dir)
        .output()
        .unwrap();
      assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
      );
    };

    let fresh = base.join("fresh");
    init_repo(&fresh, Some("trunk")).unwrap();
    let repo = crate::Repo::discover(&fresh).unwrap();
    assert_eq!(repo.head_branch().unwrap().as_deref(), Some("trunk"));
    git(&fresh, &["commit", "-q", "--allow-empty", "-m", "hello"]);

    let origin = base.join("origin.git");
    git(
      &base,
      &[
        "clone",
        "-q",
        "--bare",
        fresh.to_str().unwrap(),
        origin.to_str().unwrap()
      ]
    );
    let dest = base
      .join("work")
      .join(clone_dir_name(origin.to_str().unwrap()));
    assert!(dest.ends_with("work/origin"));
    assert_eq!(clone_repo(origin.to_str().unwrap(), &dest).unwrap(), dest);
    let cloned = crate::Repo::discover(&dest).unwrap();
    assert_eq!(cloned.log(5).unwrap()[0].summary, "hello");

    let again = clone_repo(origin.to_str().unwrap(), &dest)
      .unwrap_err()
      .to_string();
    assert!(again.contains("already exists"), "{again}");
    assert!(clone_repo("  ", &base.join("x")).is_err());
    std::fs::remove_dir_all(&base).ok();
  }
}
