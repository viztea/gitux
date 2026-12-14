//! The working copy: what's staged, what isn't, and the commands that move
//! changes between them, commit them and switch branches.
//!
//! Reads go through gix where it's straightforward. Status and every write
//! shell out to the `git` command, as Fork does, so hooks, signing,
//! `.gitattributes` filters and the user's config all behave exactly as on the
//! command line.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use gitux_log::Logged;

use crate::{
  ChangeKind, Error, FileChange, FileVersions, Repo, Submodule, SubmoduleState, read_err
};

/// Which half of the working copy a change sits in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
  /// In the index, ready to commit: HEAD → index.
  Staged,
  /// In the working tree only: index → files on disk. Includes untracked files.
  Unstaged
}

/// One of the repository's working trees, from `git worktree list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
  /// Its folder.
  pub path: std::path::PathBuf,
  /// The branch checked out there, short (`main`); `None` when detached.
  pub branch: Option<String>,
  /// The repository's main working tree, rather than a linked one.
  pub main: bool,
  /// It has uncommitted changes, untracked files included. Not read for the
  /// working tree the repository was opened from: its own status says.
  pub dirty: bool
}

/// What a tab calls the repository at `root`: its folder's name, or for a
/// linked worktree the main repository's name and the worktree's, `gitux ·
/// fix-login`.
pub fn display_name(root: &std::path::Path) -> String {
  let folder = |p: &std::path::Path| {
    p.file_name().map_or_else(
      || p.display().to_string(),
      |n| n.to_string_lossy().into_owned()
    )
  };
  // A linked worktree's `.git` is a file: `gitdir:
  // <main>/.git/worktrees/<name>`.
  let main = std::fs::read_to_string(root.join(".git"))
    .ok()
    .and_then(|t| {
      let dir = std::path::PathBuf::from(t.strip_prefix("gitdir:")?.trim());
      let common = dir.parent()?.parent()?; // <main>/.git
      (dir.parent()?.file_name()? == "worktrees").then(|| {
        common
          .parent()
          .map(folder)
          .unwrap_or_else(|| folder(common))
      })
    });
  match main {
    Some(m) => format!("{m} · {}", folder(root)),
    None => folder(root)
  }
}

/// A stash entry, newest first as `git stash list` gives them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stash {
  /// Its position: `stash@{index}`.
  pub index: usize,
  /// Its message, such as `WIP on main: 1a2b3c4 Fix typo`.
  pub message: String
}

impl Stash {
  pub fn refname(&self) -> String {
    format!("stash@{{{}}}", self.index)
  }
}

/// The working copy's changes, each list sorted by path.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Status {
  pub staged: Vec<FileChange>,
  pub unstaged: Vec<FileChange>
}

impl Status {
  pub fn is_clean(&self) -> bool {
    self.staged.is_empty() && self.unstaged.is_empty()
  }

  pub fn side(&self, side: Side) -> &[FileChange] {
    match side {
      Side::Staged => &self.staged,
      Side::Unstaged => &self.unstaged
    }
  }
}

fn kind(c: u8) -> Option<ChangeKind> {
  Some(match c {
    b'M' | b'T' => ChangeKind::Modified,
    b'A' => ChangeKind::Added,
    b'D' => ChangeKind::Deleted,
    b'R' => ChangeKind::Renamed,
    b'C' => ChangeKind::Copied,
    _ => return None
  })
}

/// Parses `git status --porcelain=v2 -z` output.
fn parse_status(out: &[u8]) -> Status {
  let mut st = Status::default();
  let mut fields = out.split(|b| *b == 0).filter(|f| !f.is_empty());
  let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
  while let Some(rec) = fields.next() {
    match rec.first() {
      Some(b'1') => {
        // 1 XY sub mH mI mW hH hI path
        let parts: Vec<&[u8]> = rec.splitn(9, |b| *b == b' ').collect();
        let (Some(xy), Some(path)) = (parts.get(1), parts.get(8)) else {
          continue;
        };
        let path = text(path);
        if let Some(k) = kind(xy[0]) {
          st.staged
            .push(FileChange { path: path.clone(), from: None, kind: k });
        }
        if let Some(k) = kind(xy[1]) {
          st.unstaged.push(FileChange { path, from: None, kind: k });
        }
      }
      Some(b'2') => {
        // 2 XY sub mH mI mW hH hI Xscore path, then the original path as its
        // own field.
        let parts: Vec<&[u8]> = rec.splitn(10, |b| *b == b' ').collect();
        let from = fields.next().map(text);
        let (Some(xy), Some(path)) = (parts.get(1), parts.get(9)) else {
          continue;
        };
        let path = text(path);
        if let Some(k) = kind(xy[0]) {
          let from = matches!(k, ChangeKind::Renamed | ChangeKind::Copied)
            .then(|| from.clone())
            .flatten();
          st.staged
            .push(FileChange { path: path.clone(), from, kind: k });
        }
        if let Some(k) = kind(xy[1]) {
          st.unstaged.push(FileChange { path, from: None, kind: k });
        }
      }
      Some(b'u') => {
        // u XY sub m1 m2 m3 mW h1 h2 h3 path
        let parts: Vec<&[u8]> = rec.splitn(11, |b| *b == b' ').collect();
        if let Some(path) = parts.get(10) {
          st.unstaged.push(FileChange {
            path: text(path),
            from: None,
            kind: ChangeKind::Conflicted
          });
        }
      }
      Some(b'?') => {
        st.unstaged.push(FileChange {
          path: text(&rec[2..]),
          from: None,
          kind: ChangeKind::Added
        });
      }
      _ => {}
    }
  }
  st.staged.sort_by(|a, b| a.path.cmp(&b.path));
  st.unstaged.sort_by(|a, b| a.path.cmp(&b.path));
  st
}

/// The git commands that may talk to a remote over SSH.
const NETWORK: [&str; 8] = [
  "fetch",
  "pull",
  "push",
  "ls-remote",
  "clone",
  "remote",
  "submodule",
  "lfs"
];

/// The SSH command for a network command in `root`: the one git would use
/// anyway (from `core.sshCommand`, which per-repository and `includeIf` config
/// use to pick an identity, else plain `ssh`) with `BatchMode` on, so a prompt
/// fails fast instead of waiting on a terminal nobody sees. `None` leaves git
/// alone, when `GIT_SSH_COMMAND` or `GIT_SSH` is already set.
pub(crate) fn batch_ssh(root: &Path) -> Option<String> {
  if std::env::var_os("GIT_SSH_COMMAND").is_some() || std::env::var_os("GIT_SSH").is_some() {
    return None;
  }
  let configured = crate::config::git_command()
    .arg("-C")
    .arg(root)
    .args(["config", "--get", "core.sshCommand"])
    .stdin(Stdio::null())
    .stderr(Stdio::null())
    .logged_output(gitux_log::Kind::Git)
    .ok()
    .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    .filter(|c| !c.is_empty());
  Some(format!(
    "{} -o BatchMode=yes",
    configured.as_deref().unwrap_or("ssh")
  ))
}

/// The `url.<base>.insteadOf` rule that sends an HTTP(S) `url` over SSH: its
/// scheme and host (with any user and port) become `git@host:`. `None` for a
/// URL that isn't HTTP(S).
pub(crate) fn ssh_rule(url: &str) -> Option<String> {
  let rest = url
    .strip_prefix("https://")
    .or_else(|| url.strip_prefix("http://"))?;
  let authority = rest.split('/').next().filter(|a| !a.is_empty())?;
  let host_port = authority.rsplit('@').next()?;
  let host = match host_port.strip_prefix('[') {
    Some(v6) => v6.split(']').next()?,
    None => host_port.split(':').next()?
  };
  if host.is_empty() {
    return None;
  }
  let prefix = &url[..url.len() - rest.len() + authority.len()];
  Some(format!("url.git@{host}:.insteadOf={prefix}/"))
}

/// `-c` options that send the HTTP(S) remotes a network command uses over SSH,
/// when [`crate::prefer_ssh`] is on: one rule per remote URL in `root` and per
/// URL among `args` (a clone's).
fn ssh_rewrites(root: &Path, args: &[&str]) -> Vec<String> {
  if !crate::config::prefer_ssh() {
    return Vec::new();
  }
  let configured = crate::config::git_command()
    .arg("-C")
    .arg(root)
    .args(["config", "--get-regexp", r"^remote\..*\.(push)?url$"])
    .stdin(Stdio::null())
    .stderr(Stdio::null())
    .logged_output(gitux_log::Kind::Git)
    .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
    .unwrap_or_default();
  let urls = configured
    .lines()
    .filter_map(|l| l.split_once(' ').map(|(_, url)| url.trim().to_string()))
    .chain(args.iter().map(|a| a.to_string()));
  let mut rules: Vec<String> = urls.filter_map(|u| ssh_rule(&u)).collect();
  rules.sort();
  rules.dedup();
  rules
    .into_iter()
    .flat_map(|r| ["-c".to_string(), r])
    .collect()
}

/// Runs `git` in `root` with `args`, feeding it `stdin`; returns its stdout, or
/// its stderr as [`Error::Git`] when it fails. Never prompts: credentials come
/// from helpers or an SSH agent.
pub(crate) fn run_git(root: &Path, args: &[&str], stdin: Option<&[u8]>) -> Result<Vec<u8>, Error> {
  let network = args.first().is_some_and(|a| NETWORK.contains(a));
  let mut cmd = crate::config::git_command();
  cmd.arg("-C").arg(root);
  if network {
    cmd.args(ssh_rewrites(root, args));
  }
  cmd
    .args(args)
    .env("GIT_TERMINAL_PROMPT", "0")
    .env("GIT_OPTIONAL_LOCKS", "0")
    .stdin(if stdin.is_some() {
      Stdio::piped()
    } else {
      Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
  if network && let Some(ssh) = batch_ssh(root) {
    cmd.env("GIT_SSH_COMMAND", ssh);
  }
  let out = gitux_log::output_with_input(gitux_log::Kind::Git, &mut cmd, stdin)
    .map_err(|e| Error::Git(format!("running git: {e}")))?;
  if out.status.success() {
    Ok(out.stdout)
  } else {
    let stderr = String::from_utf8_lossy(&out.stderr);
    // Merge diagnostics can be on stdout even when git pull ran quietly.
    let stdout = String::from_utf8_lossy(&out.stdout);
    let msg = if matches!(args.first(), Some(&("pull" | "merge" | "rebase"))) {
      [stderr.trim(), stdout.trim()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
    } else {
      stderr.trim().to_string()
    };
    Err(Error::Git(if msg.is_empty() {
      format!("git {} failed", args.join(" "))
    } else {
      msg
    }))
  }
}

/// A working-tree checkout that can be retried after resolving local changes.
#[derive(Debug, Clone)]
pub enum Checkout {
  Local(String),
  Remote(String),
  Detached(String),
  NewBranch { name: String, base: Option<String> }
}

impl Checkout {
  pub fn target(&self) -> &str {
    match self {
      Self::Local(name) |
      Self::Remote(name) |
      Self::Detached(name) |
      Self::NewBranch { name, .. } => name
    }
  }

  pub fn run(&self, repo: &Repo, discard: bool) -> Result<(), Error> {
    // Force checkout also replaces untracked files in the way. Switch's
    // --discard-changes can still refuse when one of those files overlaps.
    let (mut args, create) = if discard {
      (vec!["checkout", "-q", "--force", "--no-guess"], "-b")
    } else {
      (vec!["switch", "-q"], "-c")
    };
    match self {
      Self::Local(name) => {
        if discard {
          // Unlike switch, checkout will accept a tag if the branch
          // disappeared.
          repo
            .git(
              &[
                "show-ref",
                "--verify",
                "--quiet",
                "--",
                &format!("refs/heads/{name}")
              ],
              None
            )
            .map_err(|_| Error::Git(format!("Branch {name} no longer exists.")))?;
        }
        args.push(name);
      }
      Self::Detached(id) => args.extend(["--detach", id]),
      Self::NewBranch { name, base } => {
        if let Some(base) = base {
          args.extend(["--no-track", create, name, base]);
        } else {
          args.extend([create, name]);
        }
      }
      Self::Remote(remote_branch) => {
        let local = remote_branch
          .split_once('/')
          .map_or(remote_branch.as_str(), |(_, b)| b);
        if repo
          .git(
            &[
              "rev-parse",
              "--verify",
              "--quiet",
              &format!("refs/heads/{local}")
            ],
            None
          )
          .is_ok()
        {
          args.push(local);
        } else {
          args.extend(["--track", create, local, remote_branch]);
        }
      }
    }
    if discard {
      args.push("--"); // Disambiguate checkout from a path restore.
    }
    repo.git(&args, None).map(drop)
  }
}

/// A command that talks to a remote. These can take a while, so they take the
/// repository's root rather than a [`Repo`] and can run on any thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteOp {
  /// Fetches every remote, pruning branches deleted there.
  Fetch,
  /// Pulls the current branch's upstream, as configured (merge or rebase).
  Pull,
  /// Pushes the current branch; the first push of a branch sets its upstream on
  /// `origin` (or the only remote).
  Push
}

impl RemoteOp {
  /// What the toolbar says while it runs.
  pub fn progress(self) -> &'static str {
    match self {
      RemoteOp::Fetch => "Fetching…",
      RemoteOp::Pull => "Pulling…",
      RemoteOp::Push => "Pushing…"
    }
  }

  pub fn run(self, root: &Path) -> Result<(), Error> {
    match self {
      RemoteOp::Fetch => run_git(root, &["fetch", "--all", "--prune", "--quiet"], None).map(drop),
      RemoteOp::Pull => run_git(root, &["pull", "--quiet"], None).map(drop),
      RemoteOp::Push => {
        let has_upstream =
          run_git(root, &["rev-parse", "--abbrev-ref", "@{upstream}"], None).is_ok();
        if has_upstream {
          return run_git(root, &["push", "--quiet"], None).map(drop);
        }
        let remotes = run_git(root, &["remote"], None)?;
        let remotes = String::from_utf8_lossy(&remotes);
        let remote = match remotes
          .lines()
          .find(|r| *r == "origin")
          .or_else(|| remotes.lines().next())
        {
          Some(r) => r.to_string(),
          None => {
            return Err(Error::Git(
              "This repository has no remote to push to.".into()
            ));
          }
        };
        run_git(
          root,
          &["push", "--quiet", "--set-upstream", &remote, "HEAD"],
          None
        )
        .map(drop)
      }
    }
  }
}

impl Repo {
  fn git(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<Vec<u8>, Error> {
    run_git(self.root(), args, stdin)
  }

  /// Every file in commit `rev`'s tree, sorted by path.
  pub fn tree_paths(&self, rev: &str) -> Result<Vec<String>, Error> {
    let out = self.git(&["ls-tree", "-r", "--name-only", "-z", rev], None)?;
    Ok(
      out
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect()
    )
  }

  /// File `path` as it is in commit `rev`.
  pub fn file_at(&self, rev: &str, path: &str) -> Result<Vec<u8>, Error> {
    self.git(&["cat-file", "blob", &format!("{rev}:{path}")], None)
  }

  /// The files `pattern` would ignore, as `.gitignore` reads it from the
  /// repository's root: untracked files it would hide, and tracked ones it
  /// matches (which stay tracked until they leave the index). At most `limit`
  /// of each.
  pub fn ignore_preview(
    &self, pattern: &str, limit: usize
  ) -> Result<(Vec<String>, Vec<String>), Error> {
    let pattern = pattern.trim();
    if pattern.is_empty() || pattern.starts_with('#') {
      return Ok((Vec::new(), Vec::new()));
    }
    let exclude = format!("--exclude={pattern}");
    let list = |args: &[&str]| -> Result<Vec<String>, Error> {
      let out = self.git(args, None)?;
      Ok(
        String::from_utf8_lossy(&out)
          .lines()
          .take(limit)
          .map(str::to_string)
          .collect()
      )
    };
    let untracked = list(&["ls-files", "--others", "--ignored", "--directory", &exclude])?;
    let tracked = list(&["ls-files", "--cached", "--ignored", &exclude])?;
    Ok((untracked, tracked))
  }

  /// Adds `pattern` as a line of the repository's `.gitignore`, or of
  /// `.git/info/exclude` (ignored for this clone only) when `local`; a pattern
  /// already there isn't repeated.
  pub fn add_ignore(&self, pattern: &str, local: bool) -> Result<(), Error> {
    let pattern = pattern.trim();
    if pattern.is_empty() {
      return Err(Error::Git("The pattern is empty.".into()));
    }
    let file = self.ignore_file(local)?;
    let mut text = std::fs::read_to_string(&file).unwrap_or_default();
    if text.lines().any(|l| l.trim() == pattern) {
      return Ok(());
    }
    if !text.is_empty() && !text.ends_with('\n') {
      text.push('\n');
    }
    text.push_str(pattern);
    text.push('\n');
    if let Some(dir) = file.parent() {
      std::fs::create_dir_all(dir).map_err(|e| Error::Git(e.to_string()))?;
    }
    std::fs::write(&file, text).map_err(|e| Error::Git(e.to_string()))
  }

  /// The repository's top `.gitignore`, or this clone's `info/exclude` when
  /// `local`.
  fn ignore_file(&self, local: bool) -> Result<std::path::PathBuf, Error> {
    if !local {
      return Ok(self.root().join(".gitignore"));
    }
    let out = self.git(&["rev-parse", "--git-path", "info/exclude"], None)?;
    let p = std::path::PathBuf::from(String::from_utf8_lossy(&out).trim());
    Ok(if p.is_absolute() {
      p
    } else {
      self.root().join(p)
    })
  }

  /// The patterns in the top `.gitignore` (or `info/exclude` when `local`), in
  /// file order, without blank lines and comments. Empty when there is no file.
  pub fn ignore_entries(&self, local: bool) -> Result<Vec<String>, Error> {
    let text = std::fs::read_to_string(self.ignore_file(local)?).unwrap_or_default();
    Ok(
      text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_string)
        .collect()
    )
  }

  /// Removes every line that is `pattern` from the top `.gitignore` (or
  /// `info/exclude` when `local`), keeping the rest of the file as it was.
  pub fn remove_ignore(&self, pattern: &str, local: bool) -> Result<(), Error> {
    let pattern = pattern.trim();
    let file = self.ignore_file(local)?;
    let Ok(text) = std::fs::read_to_string(&file) else {
      return Ok(());
    };
    let kept: Vec<&str> = text.lines().filter(|l| l.trim() != pattern).collect();
    let mut out = kept.join("\n");
    if !out.is_empty() {
      out.push('\n');
    }
    std::fs::write(&file, out).map_err(|e| Error::Git(e.to_string()))
  }

  /// Creates branch `name` at HEAD, checking it out when `checkout` is set.
  pub fn create_branch(&self, name: &str, checkout: bool) -> Result<(), Error> {
    if checkout {
      Checkout::NewBranch { name: name.into(), base: None }.run(self, false)
    } else {
      self.git(&["branch", name], None).map(drop)
    }
  }

  /// Deletes local branch `name` if it's merged; git refuses otherwise, and
  /// says why.
  pub fn delete_branch(&self, name: &str) -> Result<(), Error> {
    self.git(&["branch", "-d", name], None).map(drop)
  }

  /// Merges `name` into the current branch.
  pub fn merge(&self, name: &str) -> Result<(), Error> {
    self.git(&["merge", "--no-edit", name], None).map(drop)
  }

  /// Checks out remote-tracking branch `remote_branch` (such as
  /// `origin/feature`) as a local branch of the same short name tracking it, or
  /// switches to that local branch if it exists.
  pub fn checkout_remote(&self, remote_branch: &str) -> Result<(), Error> {
    Checkout::Remote(remote_branch.into()).run(self, false)
  }

  /// What's staged and what isn't. Untracked files are listed one by one, as
  /// added.
  pub fn status(&self) -> Result<Status, Error> {
    let out = self.git(
      &["status", "--porcelain=v2", "-z", "--untracked-files=all"],
      None
    )?;
    Ok(parse_status(&out))
  }

  /// Whether HEAD names a commit yet (false in a fresh repository).
  fn has_head(&self) -> bool {
    self.repo.head_id().is_ok()
  }

  /// Stages `paths` as they are on disk, deletions included.
  pub fn stage(&self, paths: &[&str]) -> Result<(), Error> {
    if paths.is_empty() {
      return Ok(());
    }
    let mut args = vec!["add", "-A", "--"];
    args.extend_from_slice(paths);
    self.git(&args, None).map(drop)
  }

  /// Takes `paths` out of the index back to HEAD, leaving the files on disk
  /// alone.
  pub fn unstage(&self, paths: &[&str]) -> Result<(), Error> {
    if paths.is_empty() {
      return Ok(());
    }
    let mut args: Vec<&str> = if self.has_head() {
      vec!["reset", "-q", "--"]
    } else {
      vec!["rm", "-q", "-r", "--cached", "--"]
    };
    args.extend_from_slice(paths);
    self.git(&args, None).map(drop)
  }

  /// Commits what's staged with `message`, running hooks and signing as
  /// configured. With `amend`, replaces the last commit instead (staged changes
  /// join it). A hook that refuses the commit fails it with [`Error::Hook`].
  pub fn create_commit(&self, message: &str, amend: bool) -> Result<(), Error> {
    let mut args = vec!["commit", "-q", "-F", "-"];
    if amend {
      args.push("--amend");
    }
    crate::hooks::run_watching_hooks(self.root(), &args, Some(message.as_bytes())).map(drop)
  }

  /// HEAD's full commit message, to start an amend from; `None` before the
  /// first commit.
  pub fn head_message(&self) -> Option<String> {
    let head = self.repo.head_commit().ok()?;
    Some(head.message_raw_sloppy().to_string().trim_end().to_string())
  }

  /// Throws away unstaged changes: tracked files go back to their staged (or
  /// committed) content, and untracked files in `changes` are deleted. Staged
  /// changes are left alone.
  pub fn discard(&self, changes: &[FileChange]) -> Result<(), Error> {
    let untracked = self.status()?.unstaged;
    let is_untracked = |c: &FileChange| {
      c.kind == ChangeKind::Added &&
        untracked
          .iter()
          .any(|u| u.path == c.path && u.kind == ChangeKind::Added)
    };
    let (new, tracked): (Vec<&FileChange>, Vec<&FileChange>) =
      changes.iter().partition(|c| is_untracked(c));
    if !tracked.is_empty() {
      let mut args = vec!["restore", "--worktree", "--"];
      args.extend(tracked.iter().map(|c| c.path.as_str()));
      self.git(&args, None)?;
    }
    if !new.is_empty() {
      let mut args = vec!["clean", "-q", "-f", "--"];
      args.extend(new.iter().map(|c| c.path.as_str()));
      self.git(&args, None)?;
    }
    Ok(())
  }

  /// Stash entries, newest first.
  /// The repository's submodules, in path order; empty without a `.gitmodules`.
  pub fn submodules(&self) -> Result<Vec<Submodule>, Error> {
    if !self.root().join(".gitmodules").exists() {
      return Ok(Vec::new());
    }
    let out = self.git(&["submodule", "status"], None)?;
    let mut list: Vec<Submodule> = String::from_utf8_lossy(&out)
      .lines()
      .filter_map(|l| {
        let state = match l.chars().next()? {
          '-' => SubmoduleState::Uninitialized,
          '+' => SubmoduleState::Moved,
          'U' => SubmoduleState::Conflicted,
          _ => SubmoduleState::Current
        };
        let mut parts = l[1..].split(' ');
        let id = parts.next()?.to_string();
        let path = parts.next()?.to_string();
        Some(Submodule { path, id, state })
      })
      .collect();
    list.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(list)
  }

  /// The repository's working trees, the main one first.
  pub fn worktrees(&self) -> Result<Vec<Worktree>, Error> {
    let out = self.git(&["worktree", "list", "--porcelain"], None)?;
    let mut list = Vec::new();
    for block in String::from_utf8_lossy(&out).split("\n\n") {
      let mut w = Worktree {
        path: Default::default(),
        branch: None,
        main: list.is_empty(),
        dirty: false
      };
      let mut bare = false;
      for line in block.lines() {
        if let Some(p) = line.strip_prefix("worktree ") {
          w.path = p.into();
        } else if let Some(b) = line.strip_prefix("branch ") {
          w.branch = Some(b.strip_prefix("refs/heads/").unwrap_or(b).to_string());
        } else if line == "bare" {
          bare = true;
        }
      }
      if !w.path.as_os_str().is_empty() && !bare {
        list.push(w);
      }
    }
    // Each other worktree's status, all at once: one `git status` apiece, side
    // by side.
    let here = std::fs::canonicalize(self.root()).unwrap_or_else(|_| self.root().to_path_buf());
    std::thread::scope(|scope| {
      for w in list.iter_mut() {
        if std::fs::canonicalize(&w.path).unwrap_or_else(|_| w.path.clone()) == here ||
          !w.path.exists()
        {
          continue;
        }
        scope.spawn(move || {
          w.dirty = run_git(
            &w.path,
            &["status", "--porcelain", "--untracked-files=normal"],
            None
          )
          .is_ok_and(|out| !out.is_empty());
        });
      }
    });
    Ok(list)
  }

  pub fn stashes(&self) -> Result<Vec<Stash>, Error> {
    let out = self.git(&["stash", "list", "--format=%s"], None)?;
    Ok(
      String::from_utf8_lossy(&out)
        .lines()
        .enumerate()
        .map(|(index, message)| Stash { index, message: message.to_string() })
        .collect()
    )
  }

  /// Stashes every change, untracked files included, with `message` (git's
  /// default when empty), leaving the working copy clean.
  pub fn stash_save(&self, message: &str) -> Result<(), Error> {
    let mut args = vec!["stash", "push", "-q", "--include-untracked"];
    if !message.trim().is_empty() {
      args.extend(["-m", message.trim()]);
    }
    self.git(&args, None).map(drop)
  }

  /// Applies stash `index` onto the working copy, keeping it in the list.
  pub fn stash_apply(&self, index: usize) -> Result<(), Error> {
    self
      .git(
        &["stash", "apply", "-q", &format!("stash@{{{index}}}")],
        None
      )
      .map(drop)
  }

  /// Applies stash `index` and removes it when that succeeds.
  pub fn stash_pop(&self, index: usize) -> Result<(), Error> {
    self
      .git(&["stash", "pop", "-q", &format!("stash@{{{index}}}")], None)
      .map(drop)
  }

  /// Deletes stash `index`.
  pub fn stash_drop(&self, index: usize) -> Result<(), Error> {
    self
      .git(
        &["stash", "drop", "-q", &format!("stash@{{{index}}}")],
        None
      )
      .map(drop)
  }

  /// Checks out the local branch `name`. Fails, changing nothing, when local
  /// changes would be overwritten.
  pub fn checkout(&self, name: &str) -> Result<(), Error> {
    Checkout::Local(name.into()).run(self, false)
  }

  /// Both sides of a working-copy change: HEAD and the index for a staged
  /// change, the index and the file on disk for an unstaged one.
  pub fn working_versions(&self, side: Side, change: &FileChange) -> Result<FileVersions, Error> {
    let old_path = change.from.as_deref().unwrap_or(&change.path);
    match side {
      Side::Staged => {
        let old = match change.kind {
          ChangeKind::Added => None,
          _ => self.head_blob(old_path)?
        };
        let new = match change.kind {
          ChangeKind::Deleted => None,
          _ => self.index_blob(&change.path)?
        };
        Ok(self.resolve_lfs(FileVersions { old, new }))
      }
      Side::Unstaged => {
        let old = self.index_blob(old_path)?;
        let new = match change.kind {
          ChangeKind::Deleted => None,
          _ => read_file(&self.root().join(&change.path))?
        };
        Ok(self.resolve_lfs(FileVersions { old, new }))
      }
    }
  }

  /// Whether any of `paths`, reported changed by a file watcher, can change
  /// what gitux shows: a file git doesn't ignore, or the refs, HEAD or index
  /// inside the git directory. Object writes, reflogs and lock files don't
  /// count, nor do ignored files such as build output. One-off; a watcher keeps
  /// a [`crate::ChangeFilter`] so it learns ignored directories.
  pub fn affects_view(&self, paths: &[PathBuf]) -> bool {
    crate::ChangeFilter::new(self).relevant(paths)
  }

  fn head_blob(&self, path: &str) -> Result<Option<Vec<u8>>, Error> {
    let Ok(head) = self.repo.head_commit() else {
      return Ok(None);
    };
    self.blob_at(&head.tree().map_err(read_err)?, path)
  }

  pub(crate) fn index_blob(&self, path: &str) -> Result<Option<Vec<u8>>, Error> {
    let index = self.repo.index_or_empty().map_err(read_err)?;
    let Some(entry) = index.entry_by_path(path.into()) else {
      return Ok(None);
    };
    let blob = self.repo.find_object(entry.id).map_err(read_err)?;
    Ok(Some(blob.detach().data))
  }
}

fn read_file(path: &Path) -> Result<Option<Vec<u8>>, Error> {
  match std::fs::symlink_metadata(path) {
    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
    Err(e) => Err(read_err(e)),
    Ok(m) if m.is_symlink() => {
      let target = std::fs::read_link(path).map_err(read_err)?;
      Ok(Some(target.to_string_lossy().into_owned().into_bytes()))
    }
    Ok(m) if m.is_dir() => Ok(None),
    Ok(_) => std::fs::read(path).map(Some).map_err(read_err)
  }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {

  #[test]
  fn network_commands_keep_the_configured_ssh_identity() {
    let dir = std::env::temp_dir().join(format!("gitux-ssh-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let git = |args: &[&str]| {
      assert!(
        std::process::Command::new("git")
          .arg("-C")
          .arg(&dir)
          .args(args)
          .status()
          .unwrap()
          .success()
      )
    };
    git(&["init", "-q"]);
    if std::env::var_os("GIT_SSH_COMMAND").is_none() && std::env::var_os("GIT_SSH").is_none() {
      assert_eq!(batch_ssh(&dir).as_deref(), Some("ssh -o BatchMode=yes"));
      git(&[
        "config",
        "core.sshCommand",
        "ssh -i ~/.ssh/work -o IdentitiesOnly=yes"
      ]);
      assert_eq!(
        batch_ssh(&dir).as_deref(),
        Some("ssh -i ~/.ssh/work -o IdentitiesOnly=yes -o BatchMode=yes")
      );
    }
    std::fs::remove_dir_all(&dir).ok();
  }

  #[test]
  fn http_remotes_become_ssh_rules() {
    assert_eq!(
      ssh_rule("https://github.com/viztea/gitux.git").as_deref(),
      Some("url.git@github.com:.insteadOf=https://github.com/")
    );
    assert_eq!(
      ssh_rule("http://me@git.example.org:8080/team/app").as_deref(),
      Some("url.git@git.example.org:.insteadOf=http://me@git.example.org:8080/")
    );
    assert_eq!(ssh_rule("git@github.com:viztea/gitux.git"), None);
    assert_eq!(ssh_rule("/srv/git/app.git"), None);
    assert_eq!(ssh_rule("https://"), None);
  }

  #[test]
  fn preferring_ssh_rewrites_http_remotes_for_network_commands() {
    let dir = std::env::temp_dir().join(format!("gitux-prefer-ssh-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    run_git(&dir, &["init", "-q"], None).unwrap();
    run_git(
      &dir,
      &[
        "remote",
        "add",
        "origin",
        "https://github.com/viztea/gitux.git"
      ],
      None
    )
    .unwrap();
    // `ls-remote --get-url` applies insteadOf without touching the network.
    let url = || {
      String::from_utf8(run_git(&dir, &["ls-remote", "--get-url", "origin"], None).unwrap())
        .unwrap()
        .trim()
        .to_string()
    };
    assert_eq!(url(), "https://github.com/viztea/gitux.git");
    crate::config::set_prefer_ssh(true);
    let rewritten = url();
    crate::config::set_prefer_ssh(false);
    assert_eq!(rewritten, "git@github.com:viztea/gitux.git");
    // The remote's own URL is left as it was.
    assert_eq!(
      String::from_utf8(run_git(&dir, &["config", "remote.origin.url"], None).unwrap())
        .unwrap()
        .trim(),
      "https://github.com/viztea/gitux.git"
    );
    std::fs::remove_dir_all(&dir).ok();
  }

  use super::*;

  #[test]
  fn parses_ordinary_renamed_unmerged_and_untracked_records() {
    let out = b"1 M. N... 100644 100644 100644 aaa bbb staged.txt\0\
1 .M N... 100644 100644 100644 aaa bbb edited.txt\0\
1 MD N... 100644 100644 000000 aaa bbb both.txt\0\
2 R. N... 100644 100644 100644 aaa bbb R100 new name.txt\0old name.txt\0\
u UU N... 100644 100644 100644 100644 a b c fight.txt\0\
? new dir/file.txt\0";
    let st = parse_status(out);
    let f = |path: &str, from: Option<&str>, kind| FileChange {
      path: path.into(),
      from: from.map(Into::into),
      kind
    };
    assert_eq!(
      st.staged,
      [
        f("both.txt", None, ChangeKind::Modified),
        f("new name.txt", Some("old name.txt"), ChangeKind::Renamed),
        f("staged.txt", None, ChangeKind::Modified),
      ]
    );
    assert_eq!(
      st.unstaged,
      [
        f("both.txt", None, ChangeKind::Deleted),
        f("edited.txt", None, ChangeKind::Modified),
        f("fight.txt", None, ChangeKind::Conflicted),
        f("new dir/file.txt", None, ChangeKind::Added),
      ]
    );
  }
}
