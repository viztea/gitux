//! Checking out a pull request's head through the git CLI: fetch the forge's
//! pull ref, then put it on a local branch named for the pull request's branch.

use std::path::Path;
use std::process::Command;

use gitux_log::Logged;

use crate::Error;

fn git(program: &Path, root: &Path, args: &[&str]) -> Result<String, Error> {
  let out = Command::new(program)
    .args(args)
    .current_dir(root)
    .env("GIT_TERMINAL_PROMPT", "0")
    .logged_output(gitux_log::Kind::Git)
    .map_err(|e| Error::Git(format!("git: {e}")))?;
  if !out.status.success() {
    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    return Err(Error::Git(if err.is_empty() {
      format!("git {} failed", args.first().unwrap_or(&""))
    } else {
      err
    }));
  }
  Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn exists(program: &Path, root: &Path, branch: &str) -> bool {
  git(
    program,
    root,
    &[
      "rev-parse",
      "--verify",
      "--quiet",
      &format!("refs/heads/{branch}")
    ]
  )
  .is_ok()
}

fn fast_forwards(program: &Path, root: &Path, branch: &str, to: &str) -> bool {
  git(
    program,
    root,
    &[
      "merge-base",
      "--is-ancestor",
      &format!("refs/heads/{branch}"),
      to
    ]
  )
  .is_ok()
}

/// Fetches `pull_ref` (`pull/42/head`) from `remote` and checks it out on
/// branch `head` (the pull request's branch name), or `pr-<number>` when a
/// local `head` has gone elsewhere. An existing branch only ever moves forward.
/// Returns the branch checked out.
pub fn checkout_pull_request(
  program: &Path, root: &Path, remote: &str, pull_ref: &str, number: u64, head: &str
) -> Result<String, Error> {
  git(program, root, &["fetch", "--no-tags", remote, pull_ref])?;
  let tip = git(program, root, &["rev-parse", "FETCH_HEAD"])?;
  let fallback = format!("pr-{number}");
  let name = [head, fallback.as_str()]
    .into_iter()
    .find(|b| !exists(program, root, b) || fast_forwards(program, root, b, &tip))
    .ok_or_else(|| {
      Error::Git(format!(
        "Branches {head} and {fallback} both have commits the pull request doesn't"
      ))
    })?;
  let current = git(
    program,
    root,
    &["symbolic-ref", "--quiet", "--short", "HEAD"]
  )
  .ok();
  if !exists(program, root, name) {
    git(program, root, &["checkout", "-b", name, &tip])?;
  } else if current.as_deref() == Some(name) {
    git(program, root, &["merge", "--ff-only", &tip])?;
  } else {
    git(program, root, &["branch", "-f", name, &tip])?;
    git(program, root, &["checkout", name])?;
  }
  Ok(name.to_string())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
  use std::path::PathBuf;

  use super::*;

  /// A bare "forge" with a pull ref, and a clone of it; removed on drop.
  struct Repos(PathBuf);

  impl Repos {
    fn new(name: &str) -> Self {
      let dir = std::env::temp_dir().join(format!("gitux-forge-{name}-{}", std::process::id()));
      std::fs::remove_dir_all(&dir).ok();
      std::fs::create_dir_all(dir.join("work")).unwrap();
      let r = Repos(dir);
      r.run("work", &["init", "-q", "-b", "main"]);
      r.commit("work", "one");
      r.run(".", &["clone", "-q", "--bare", "work", "forge.git"]);
      // The pull request: two commits on top of main, published only as
      // refs/pull/7/head.
      r.run("work", &["checkout", "-q", "-b", "scratch"]);
      r.commit("work", "two");
      r.commit("work", "three");
      r.run(
        "work",
        &["push", "-q", "../forge.git", "scratch:refs/pull/7/head"]
      );
      r.run("work", &["checkout", "-q", "main"]);
      r.run("work", &["branch", "-q", "-D", "scratch"]);
      r.run("work", &["remote", "add", "origin", "../forge.git"]);
      r
    }

    fn run(&self, dir: &str, args: &[&str]) -> String {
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
        .current_dir(self.0.join(dir))
        .output()
        .unwrap();
      assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
      );
      String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn commit(&self, dir: &str, msg: &str) {
      self.run(dir, &["commit", "-q", "--allow-empty", "-m", msg]);
    }

    fn work(&self) -> PathBuf {
      self.0.join("work")
    }
  }

  impl Drop for Repos {
    fn drop(&mut self) {
      std::fs::remove_dir_all(&self.0).ok();
    }
  }

  #[test]
  fn a_pull_request_lands_on_its_branch_name() {
    let r = Repos::new("checkout");
    let b = checkout_pull_request(
      Path::new("git"),
      &r.work(),
      "origin",
      "pull/7/head",
      7,
      "feature"
    )
    .unwrap();
    assert_eq!(b, "feature");
    assert_eq!(
      r.run("work", &["symbolic-ref", "--short", "HEAD"]),
      "feature"
    );
    assert_eq!(r.run("work", &["log", "-1", "--format=%s"]), "three");
    // Again, from elsewhere: the same branch, still there.
    r.run("work", &["checkout", "-q", "main"]);
    assert_eq!(
      checkout_pull_request(
        Path::new("git"),
        &r.work(),
        "origin",
        "pull/7/head",
        7,
        "feature"
      )
      .unwrap(),
      "feature"
    );
  }

  #[test]
  fn a_local_branch_of_the_same_name_with_other_work_is_left_alone() {
    let r = Repos::new("clash");
    r.run("work", &["checkout", "-q", "-b", "feature"]);
    r.commit("work", "mine");
    r.run("work", &["checkout", "-q", "main"]);
    let b = checkout_pull_request(
      Path::new("git"),
      &r.work(),
      "origin",
      "pull/7/head",
      7,
      "feature"
    )
    .unwrap();
    assert_eq!(b, "pr-7");
    assert_eq!(
      r.run("work", &["log", "-1", "--format=%s", "feature"]),
      "mine"
    );
    assert_eq!(r.run("work", &["log", "-1", "--format=%s"]), "three");
  }

  #[test]
  fn a_missing_pull_ref_is_an_error() {
    let r = Repos::new("missing");
    assert!(matches!(
      checkout_pull_request(Path::new("git"), &r.work(), "origin", "pull/8/head", 8, "x"),
      Err(Error::Git(_))
    ));
  }
}
