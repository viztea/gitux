//! Which `git` gitux runs, and reading and writing git's own configuration
//! (`git config`).
//!
//! Every git command gitux starts goes through [`git_command`], so the program
//! it runs can be swapped for another (an absolute path, a wrapper script) with
//! [`set_git_program`].

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};

use gitux_log::Logged;

use crate::Error;

static PROGRAM: RwLock<Option<PathBuf>> = RwLock::new(None);
static PREFER_SSH: AtomicBool = AtomicBool::new(false);

/// Makes network commands reach HTTP(S) remotes over SSH from now on, as
/// `git@host:path`, without changing the remotes' URLs.
pub fn set_prefer_ssh(on: bool) {
  PREFER_SSH.store(on, Ordering::Relaxed);
}

/// Whether network commands reach HTTP(S) remotes over SSH.
pub fn prefer_ssh() -> bool {
  PREFER_SSH.load(Ordering::Relaxed)
}

/// Runs `program` for every git command from now on; `None` (or an empty path)
/// goes back to `git` on the `PATH`.
pub fn set_git_program(program: Option<PathBuf>) {
  let program = program.filter(|p| !p.as_os_str().is_empty());
  if let Ok(mut p) = PROGRAM.write() {
    *p = program;
  }
}

/// The program git commands run: the one set with [`set_git_program`], else
/// `git`.
pub fn git_program() -> PathBuf {
  PROGRAM
    .read()
    .ok()
    .and_then(|p| p.clone())
    .unwrap_or_else(|| PathBuf::from("git"))
}

/// A `Command` for the configured git program.
pub(crate) fn git_command() -> Command {
  Command::new(git_program())
}

/// Where a `git config` value lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigScope {
  /// The user's `~/.gitconfig` (`--global`).
  Global,
  /// One repository's `.git/config` (`--local`).
  Repo(PathBuf),
  /// A config file of its own (`--file`), for tests.
  File(PathBuf)
}

impl ConfigScope {
  fn apply(&self, cmd: &mut Command) {
    match self {
      ConfigScope::Global => {
        cmd.arg("config").arg("--global");
      }
      ConfigScope::Repo(root) => {
        cmd.arg("-C").arg(root).arg("config").arg("--local");
      }
      ConfigScope::File(path) => {
        cmd.arg("config").arg("--file").arg(path);
      }
    }
  }
}

/// `key`'s value in `scope` alone, or `None` when it isn't set there.
pub fn config_get(scope: &ConfigScope, key: &str) -> Option<String> {
  let mut cmd = git_command();
  scope.apply(&mut cmd);
  let out = cmd
    .args(["--get", key])
    .stdin(Stdio::null())
    .stderr(Stdio::null())
    .logged_output(gitux_log::Kind::Git)
    .ok()?;
  out.status.success().then(|| {
    String::from_utf8_lossy(&out.stdout)
      .trim_end_matches('\n')
      .to_string()
  })
}

/// Sets `key` to `value` in `scope`; an empty `value` unsets it.
pub fn config_set(scope: &ConfigScope, key: &str, value: &str) -> Result<(), Error> {
  let mut cmd = git_command();
  scope.apply(&mut cmd);
  if value.is_empty() {
    cmd.args(["--unset-all", key]);
  } else {
    cmd.args([key, value]);
  }
  let out = cmd
    .stdin(Stdio::null())
    .logged_output(gitux_log::Kind::Git)
    .map_err(|e| Error::Git(format!("running git: {e}")))?;
  // `--unset-all` of a key that isn't there exits 5: already the wanted state.
  if out.status.success() || (value.is_empty() && out.status.code() == Some(5)) {
    Ok(())
  } else {
    let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
    Err(Error::Git(if msg.is_empty() {
      format!("git config {key} failed")
    } else {
      msg
    }))
  }
}

/// The git program's version line (`git version 2.47.1`), to check a configured
/// path works.
pub fn git_version(program: &Path) -> Result<String, Error> {
  let out = Command::new(program)
    .arg("--version")
    .stdin(Stdio::null())
    .logged_output(gitux_log::Kind::Git)
    .map_err(|e| Error::Git(format!("running {}: {e}", program.display())))?;
  if out.status.success() {
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
  } else {
    Err(Error::Git(format!(
      "{} --version failed",
      program.display()
    )))
  }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
  use super::*;

  #[test]
  fn config_values_set_read_and_unset_in_a_file() {
    let dir = std::env::temp_dir().join(format!("gitux-config-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let scope = ConfigScope::File(dir.join("gitconfig"));
    assert_eq!(config_get(&scope, "user.name"), None);
    config_set(&scope, "user.name", "Ada Lovelace").unwrap();
    assert_eq!(
      config_get(&scope, "user.name").as_deref(),
      Some("Ada Lovelace")
    );
    config_set(&scope, "user.name", "").unwrap();
    assert_eq!(config_get(&scope, "user.name"), None);
    config_set(&scope, "user.name", "").unwrap();
    std::fs::remove_dir_all(&dir).ok();
  }

  #[test]
  fn the_version_of_a_missing_program_is_an_error() {
    assert!(git_version(Path::new("/nonexistent/git")).is_err());
    assert!(
      git_version(Path::new("git"))
        .unwrap()
        .starts_with("git version")
    );
  }
}
