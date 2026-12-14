//! Branch, remote and tag management, as Fork's sidebar does it: ahead/behind
//! counts against each branch's upstream, the remotes and their URLs, and the
//! commands behind the sidebar's menus and the toolbar's push, pull and fetch
//! options.
//!
//! Everything that writes shells out to `git`. Commands that talk to a remote
//! are a [`RemoteJob`], which takes the repository's root so it can run on a
//! worker thread.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::worktree::run_git;
use crate::{Error, Repo};

/// A local branch's upstream and how far apart they are.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Tracking {
  /// The upstream's short name, such as `origin/main`.
  pub upstream: String,
  /// Commits on the branch that the upstream doesn't have.
  pub ahead: usize,
  /// Commits on the upstream that the branch doesn't have.
  pub behind: usize,
  /// The upstream is configured but its remote-tracking branch no longer
  /// exists.
  pub gone: bool
}

/// A configured remote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remote {
  pub name: String,
  /// Its fetch URL.
  pub url: String
}

/// What the sidebar shows about refs beyond their names, read alongside them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RefsInfo {
  /// Each local branch with an upstream, by short name.
  pub tracking: HashMap<String, Tracking>,
  /// Remotes, sorted by name.
  pub remotes: Vec<Remote>,
  /// Commits on a local branch that no remote-tracking branch has: not pushed
  /// anywhere yet. Empty when there are no remotes, where nothing could have
  /// been pushed.
  pub unpushed: HashSet<String>,
  /// Commits on the current branch's upstream that the branch doesn't have yet.
  pub incoming: HashSet<String>
}

impl RefsInfo {
  /// The remote a remote-tracking branch such as `origin/feature/x` belongs to,
  /// and the branch's name there. Remote names may themselves contain `/`, so
  /// the longest known remote wins; an unknown one splits at the first `/`.
  pub fn split_remote_branch<'a>(&self, full: &'a str) -> (&'a str, &'a str) {
    let known = self
      .remotes
      .iter()
      .filter(|r| {
        full.len() > r.name.len() &&
          full.starts_with(&r.name) &&
          full.as_bytes()[r.name.len()] == b'/'
      })
      .map(|r| r.name.len())
      .max();
    match known {
      Some(n) => (&full[..n], &full[n + 1..]),
      None => full.split_once('/').unwrap_or(("", full))
    }
  }

  /// The remote to push `branch` to: its upstream's remote, else `origin`, else
  /// the first.
  pub fn push_remote(&self, branch: &str) -> Option<String> {
    if let Some(t) = self.tracking.get(branch) {
      let (remote, _) = self.split_remote_branch(&t.upstream);
      if !remote.is_empty() {
        return Some(remote.to_string());
      }
    }
    self
      .remotes
      .iter()
      .find(|r| r.name == "origin")
      .or_else(|| self.remotes.first())
      .map(|r| r.name.clone())
  }
}

/// Parses `%(upstream:track,nobracket)`: `ahead 1, behind 2`, `gone`, or
/// nothing.
fn parse_track(track: &str) -> (usize, usize, bool) {
  let (mut ahead, mut behind) = (0, 0);
  for part in track.split(',').map(str::trim) {
    if let Some(n) = part.strip_prefix("ahead ") {
      ahead = n.parse().unwrap_or(0);
    } else if let Some(n) = part.strip_prefix("behind ") {
      behind = n.parse().unwrap_or(0);
    }
  }
  (ahead, behind, track.trim() == "gone")
}

/// Parses `for-each-ref` records of `name NUL upstream NUL track` lines.
fn parse_tracking(out: &str) -> HashMap<String, Tracking> {
  let mut map = HashMap::new();
  for line in out.lines() {
    let mut f = line.split('\0');
    let (Some(name), Some(upstream), track) = (f.next(), f.next(), f.next().unwrap_or("")) else {
      continue;
    };
    if upstream.is_empty() {
      continue;
    }
    let (ahead, behind, gone) = parse_track(track);
    map.insert(
      name.to_string(),
      Tracking {
        upstream: upstream.to_string(),
        ahead,
        behind,
        gone
      }
    );
  }
  map
}

/// Parses `git remote -v`: `name<TAB>url (fetch)` lines.
fn parse_remotes(out: &str) -> Vec<Remote> {
  let mut remotes: Vec<Remote> = Vec::new();
  for line in out.lines() {
    let Some((name, rest)) = line.split_once('\t') else {
      continue;
    };
    let Some(url) = rest.strip_suffix(" (fetch)") else {
      continue;
    };
    remotes.push(Remote { name: name.to_string(), url: url.to_string() });
  }
  remotes.sort_by(|a, b| a.name.cmp(&b.name));
  remotes.dedup_by(|a, b| a.name == b.name);
  remotes
}

impl Repo {
  fn git_ref(&self, args: &[&str]) -> Result<(), Error> {
    run_git(self.root(), args, None).map(drop)
  }

  /// Upstreams with ahead/behind counts, and the remotes.
  pub fn refs_info(&self) -> Result<RefsInfo, Error> {
    let out = run_git(
      self.root(),
      &[
        "for-each-ref",
        "--format=%(refname:short)%00%(upstream:short)%00%(upstream:track,nobracket)",
        "refs/heads"
      ],
      None
    )?;
    let tracking = parse_tracking(&String::from_utf8_lossy(&out));
    let out = run_git(self.root(), &["remote", "-v"], None)?;
    let remotes = parse_remotes(&String::from_utf8_lossy(&out));
    let ids = |args: &[&str]| -> HashSet<String> {
      run_git(self.root(), args, None)
        .map(|out| {
          String::from_utf8_lossy(&out)
            .lines()
            .map(str::to_owned)
            .collect()
        })
        .unwrap_or_default()
    };
    // Capped, so a repository with nothing pushed yet doesn't list its whole
    // history.
    let unpushed = if remotes.is_empty() {
      HashSet::new()
    } else {
      ids(&[
        "rev-list",
        "--max-count=5000",
        "--branches",
        "--not",
        "--remotes"
      ])
    };
    // Fails, leaving it empty, when HEAD has no upstream.
    let incoming = ids(&["rev-list", "--max-count=5000", "HEAD..@{upstream}"]);
    Ok(RefsInfo { tracking, remotes, unpushed, incoming })
  }

  /// Renames local branch `old` to `new`; git refuses if `new` exists.
  pub fn rename_branch(&self, old: &str, new: &str) -> Result<(), Error> {
    self.git_ref(&["branch", "-m", "--", old, new])
  }

  /// Whether deleting `name` loses no commits: it is merged into HEAD or into
  /// its upstream, as `git branch -d` checks.
  pub fn is_merged(&self, name: &str) -> bool {
    let into = |target: &str| {
      self
        .git_ref(&[
          "merge-base",
          "--is-ancestor",
          &format!("refs/heads/{name}"),
          target
        ])
        .is_ok()
    };
    into("HEAD") || into(&format!("refs/heads/{name}@{{upstream}}"))
  }

  /// Deletes local branch `name` even if it isn't merged.
  pub fn force_delete_branch(&self, name: &str) -> Result<(), Error> {
    self.git_ref(&["branch", "-D", "--", name])
  }

  /// Makes `upstream` (such as `origin/main`) the upstream of local branch
  /// `branch`.
  pub fn set_upstream(&self, branch: &str, upstream: &str) -> Result<(), Error> {
    self.git_ref(&[
      "branch",
      &format!("--set-upstream-to={upstream}"),
      "--",
      branch
    ])
  }

  /// Removes local branch `branch`'s upstream.
  pub fn unset_upstream(&self, branch: &str) -> Result<(), Error> {
    self.git_ref(&["branch", "--unset-upstream", "--", branch])
  }

  /// Rebases the current branch onto `onto`.
  pub fn rebase_onto(&self, onto: &str) -> Result<(), Error> {
    self.git_ref(&["-c", "core.editor=true", "rebase", "--quiet", onto])
  }

  /// Creates branch `name` at `base` (a branch, tag or commit), checking it out
  /// when `checkout` is set.
  pub fn create_branch_at(&self, name: &str, base: &str, checkout: bool) -> Result<(), Error> {
    if checkout {
      crate::Checkout::NewBranch { name: name.into(), base: Some(base.into()) }.run(self, false)
    } else {
      self.git_ref(&["branch", "--no-track", "--", name, base])
    }
  }

  /// The URL a push to the named remote uses.
  pub fn push_url(&self, name: &str) -> Result<String, Error> {
    let out = run_git(
      self.root(),
      &["remote", "get-url", "--push", "--", name],
      None
    )?;
    Ok(String::from_utf8_lossy(&out).trim().to_string())
  }

  /// Automatic integration and lease recovery require one shared destination.
  pub fn recovery_endpoint(&self, remote: &str) -> Result<String, Error> {
    let urls = |push| {
      let mut args = vec!["remote", "get-url", "--all"];
      if push {
        args.push("--push");
      }
      args.extend(["--", remote]);
      run_git(self.root(), &args, None)
    };
    let fetch = urls(false)?;
    let push = urls(true)?;
    if fetch == push && fetch.iter().filter(|&&b| b == b'\n').count() == 1 {
      return Ok(String::from_utf8_lossy(&fetch).trim_end().to_string());
    }
    Err(Error::Git(format!(
      "Automatic recovery needs one shared fetch and push URL for {remote}. Use a remote \
       configured for the push repository."
    )))
  }

  /// The upstream's remote and source ref, before applying any fetch refspec.
  pub fn recovery_upstream(&self, branch: &str) -> Result<(String, String), Error> {
    let out = run_git(
      self.root(),
      &[
        "for-each-ref",
        "--format=%(upstream:remotename)%00%(upstream:remoteref)",
        "--",
        &format!("refs/heads/{branch}")
      ],
      None
    )?;
    let data = String::from_utf8_lossy(&out);
    if let Some((remote, source)) = data.trim_end_matches('\n').split_once('\0') &&
      !remote.is_empty() &&
      !source.is_empty()
    {
      return Ok((remote.into(), source.into()));
    }
    Err(Error::Git(format!(
      "Branch {branch} has no upstream configured."
    )))
  }

  /// Fetches one source ref and returns the exact downloaded commit. A private
  /// ref keeps concurrent fetches from substituting their FETCH_HEAD.
  pub fn fetch_recovery_tip(&self, remote: &str, source: &str) -> Result<String, Error> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    self.git_ref(&["check-ref-format", source])?;
    let time = std::time::SystemTime::now()
      .duration_since(std::time::UNIX_EPOCH)
      .map_or(0, |d| d.as_nanos());
    let destination = format!(
      "refs/gitux/recovery/{}-{time}-{}",
      std::process::id(),
      NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let fetched = self
      .git_ref(&[
        "fetch",
        "--quiet",
        "--no-tags",
        "--no-write-fetch-head",
        "--",
        remote,
        &format!("{source}:{destination}")
      ])
      .and_then(|()| Repo::discover(self.root())?.resolve(&destination));
    let cleanup = self.git_ref(&["update-ref", "-d", &destination]);
    let tip = fetched?;
    cleanup?;
    Ok(tip)
  }

  /// Integrates a commit already fetched by recovery.
  pub fn integrate_recovery_tip(
    &self, tip: &str, rebase: bool, autostash: bool
  ) -> Result<(), Error> {
    let mut args = if rebase {
      vec!["rebase"]
    } else {
      vec!["merge", "--ff", "--no-edit"]
    };
    if autostash {
      args.push("--autostash");
    }
    args.extend(["--", tip]);
    self.git_ref(&args)
  }

  pub fn add_remote(&self, name: &str, url: &str) -> Result<(), Error> {
    self.git_ref(&["remote", "add", "--", name, url])
  }

  pub fn set_remote_url(&self, name: &str, url: &str) -> Result<(), Error> {
    self.git_ref(&["remote", "set-url", "--", name, url])
  }

  /// Renames remote `old`, moving its remote-tracking branches and the
  /// upstreams using them.
  pub fn rename_remote(&self, old: &str, new: &str) -> Result<(), Error> {
    self.git_ref(&["remote", "rename", "--", old, new])
  }

  /// Removes remote `name` with its remote-tracking branches.
  pub fn remove_remote(&self, name: &str) -> Result<(), Error> {
    self.git_ref(&["remote", "remove", "--", name])
  }

  /// Deletes the local tag `name`.
  pub fn delete_tag(&self, name: &str) -> Result<(), Error> {
    self.git_ref(&["tag", "-d", "--", name])
  }
}

/// A command that talks to a remote, with its options. Like [`crate::RemoteOp`]
/// it takes the repository's root so it can run on any thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteJob {
  /// Fetches `remote`, or every remote when `None`; `prune` drops
  /// remote-tracking branches deleted there.
  Fetch { remote: Option<String>, prune: bool },
  /// Pulls the current branch's upstream, merging or rebasing; `autostash` sets
  /// local changes aside for the duration.
  Pull { rebase: bool, autostash: bool },
  /// Create a remote branch without overwriting an existing ref.
  PushNewBranch {
    remote: String,
    branch: String,
    target: String
  },
  /// Pushes local `branch` to `target` on `remote`. `set_upstream` makes that
  /// the branch's upstream, `tags` pushes every tag too, and `force_with_lease`
  /// overwrites the remote branch only if it is where we last saw it.
  Push {
    remote: String,
    branch: String,
    target: String,
    set_upstream: bool,
    tags: bool,
    force_with_lease: bool,
    /// Exact tip approved for a recovery push. An empty string requires an
    /// absent ref.
    lease_expected: Option<String>
  },
  /// Pushes tag `tag` to `remote`.
  PushTag { remote: String, tag: String },
  /// Deletes tag `tag` on `remote`.
  DeleteRemoteTag { remote: String, tag: String },
  /// Drops `remote`'s remote-tracking branches whose branch was deleted there.
  Prune { remote: String },
  /// Checks submodule `path` (every submodule when `None`) out at the commit
  /// the repository records, fetching it if needed, and its own submodules too;
  /// `init` registers and clones those not cloned yet.
  SubmoduleUpdate { path: Option<String>, init: bool },
  /// Downloads the Git LFS objects the checked-out commit needs and puts them
  /// in the working tree (`git lfs pull`).
  LfsPull
}

impl RemoteJob {
  /// What the toolbar says while it runs.
  pub fn progress(&self) -> String {
    match self {
      RemoteJob::Fetch { remote: None, .. } => "Fetching…".into(),
      RemoteJob::Fetch { remote: Some(r), .. } => format!("Fetching {r}…"),
      RemoteJob::Pull { .. } => "Pulling…".into(),
      RemoteJob::PushNewBranch { remote, target, .. } => format!("Pushing {target} to {remote}…"),
      RemoteJob::Push { remote, branch, .. } => format!("Pushing {branch} to {remote}…"),
      RemoteJob::PushTag { remote, tag } => format!("Pushing {tag} to {remote}…"),
      RemoteJob::DeleteRemoteTag { remote, tag } => format!("Deleting {tag} on {remote}…"),
      RemoteJob::Prune { remote } => format!("Pruning {remote}…"),
      RemoteJob::SubmoduleUpdate { path: Some(p), .. } => format!("Updating {p}…"),
      RemoteJob::SubmoduleUpdate { path: None, .. } => "Updating submodules…".into(),
      RemoteJob::LfsPull => "Pulling LFS objects…".into()
    }
  }

  /// The git arguments this job runs.
  pub fn args(&self) -> Vec<String> {
    let mut a: Vec<String> = Vec::new();
    let mut push = |s: &str| a.push(s.to_string());
    match self {
      RemoteJob::Fetch { remote, prune } => {
        push("fetch");
        push("--quiet");
        if *prune {
          push("--prune");
        }
        match remote {
          Some(r) => {
            push("--");
            push(r);
          }
          None => push("--all")
        }
      }
      RemoteJob::Pull { rebase, autostash } => {
        push("pull");
        push("--quiet");
        push(if *rebase { "--rebase" } else { "--no-rebase" });
        if *autostash {
          push("--autostash");
        }
      }
      RemoteJob::PushNewBranch { remote, branch, target } => {
        push("push");
        push("--quiet");
        push(&format!("--force-with-lease=refs/heads/{target}:"));
        push("--");
        push(remote);
        push(&format!("refs/heads/{branch}:refs/heads/{target}"));
      }
      RemoteJob::Push {
        remote,
        branch,
        target,
        set_upstream,
        tags,
        force_with_lease,
        lease_expected
      } => {
        push("push");
        push("--quiet");
        if *set_upstream {
          push("--set-upstream");
        }
        if *tags {
          push("--tags");
        }
        if *force_with_lease {
          if let Some(expected) = lease_expected {
            push(&format!(
              "--force-with-lease=refs/heads/{target}:{expected}"
            ));
          } else {
            push("--force-with-lease");
          }
        }
        push("--");
        push(remote);
        push(&format!("refs/heads/{branch}:refs/heads/{target}"));
      }
      RemoteJob::PushTag { remote, tag } => {
        for s in ["push", "--quiet", "--", remote, &format!("refs/tags/{tag}")] {
          push(s);
        }
      }
      RemoteJob::DeleteRemoteTag { remote, tag } => {
        for s in [
          "push",
          "--quiet",
          "--delete",
          "--",
          remote,
          &format!("refs/tags/{tag}")
        ] {
          push(s);
        }
      }
      RemoteJob::Prune { remote } => {
        for s in ["remote", "prune", "--", remote] {
          push(s);
        }
      }
      RemoteJob::SubmoduleUpdate { path, init } => {
        for s in ["submodule", "--quiet", "update", "--recursive"] {
          push(s);
        }
        if *init {
          push("--init");
        }
        if let Some(p) = path {
          push("--");
          push(p);
        }
      }
      RemoteJob::LfsPull => {
        push("lfs");
        push("pull");
      }
    }
    a
  }

  pub fn run(&self, root: &Path) -> Result<(), Error> {
    let args = self.args();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    run_git(root, &args, None).map(drop)
  }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
  use std::path::PathBuf;
  use std::process::Command;

  use super::*;

  /// A repository with one commit on `main`, and a bare repository as its
  /// `origin`; both removed on drop.
  struct Scratch {
    dir: PathBuf,
    bare: PathBuf
  }

  impl Scratch {
    fn new(name: &str) -> Self {
      let base = std::env::temp_dir().join(format!("gitux-refs-{name}-{}", std::process::id()));
      std::fs::remove_dir_all(&base).ok();
      let dir = base.join("work");
      let bare = base.join("origin.git");
      std::fs::create_dir_all(&dir).unwrap();
      let s = Scratch { dir, bare };
      s.git(&["init", "-q", "-b", "main"]);
      s.git(&[
        "init",
        "-q",
        "--bare",
        "-b",
        "main",
        s.bare.to_str().unwrap()
      ]);
      s.git(&["remote", "add", "origin", s.bare.to_str().unwrap()]);
      s.commit("first");
      s
    }

    fn git(&self, args: &[&str]) -> String {
      let out = Command::new("git")
        .args([
          "-c",
          "user.name=Tester",
          "-c",
          "user.email=t@example.com",
          "-c",
          "commit.gpgsign=false"
        ])
        .args(args)
        .current_dir(&self.dir)
        .output()
        .unwrap();
      assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
      );
      String::from_utf8(out.stdout).unwrap()
    }

    fn bare_git(&self, args: &[&str]) -> Result<String, String> {
      let out = Command::new("git")
        .arg("--git-dir")
        .arg(&self.bare)
        .args(args)
        .output()
        .unwrap();
      if out.status.success() {
        Ok(String::from_utf8(out.stdout).unwrap().trim().to_string())
      } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
      }
    }

    fn commit(&self, msg: &str) {
      self.git(&["commit", "-q", "--allow-empty", "-m", msg]);
    }

    fn repo(&self) -> Repo {
      Repo::discover(&self.dir).unwrap()
    }

    fn rev(&self, r: &str) -> String {
      self.git(&["rev-parse", r]).trim().to_string()
    }
  }

  impl Drop for Scratch {
    fn drop(&mut self) {
      if let Some(base) = self.dir.parent() {
        std::fs::remove_dir_all(base).ok();
      }
    }
  }

  #[test]
  fn prune_drops_branches_deleted_on_the_remote() {
    let s = Scratch::new("prune");
    s.git(&["push", "-q", "origin", "main", "main:gone"]);
    s.git(&["fetch", "-q", "origin"]);
    s.bare_git(&["branch", "-D", "gone"]).unwrap();
    assert!(s.git(&["branch", "-r"]).contains("origin/gone"));
    RemoteJob::Prune { remote: "origin".into() }
      .run(&s.dir)
      .unwrap();
    let left = s.git(&["branch", "-r"]);
    assert!(
      !left.contains("origin/gone") && left.contains("origin/main"),
      "{left}"
    );
  }

  #[test]
  fn submodules_update_to_the_recorded_commit_and_init_again() {
    let s = Scratch::new("submodule");
    // The bare origin doubles as the submodule's source: give it two commits.
    s.commit("sub one");
    s.git(&["push", "-q", "origin", "main"]);
    let first = s.rev("main");
    s.commit("sub two");
    s.git(&["push", "-q", "origin", "main"]);
    let second = s.rev("main");
    let url = s.bare.to_str().unwrap().to_string();
    s.git(&[
      "-c",
      "protocol.file.allow=always",
      "submodule",
      "add",
      "-q",
      &url,
      "sub"
    ]);
    s.git(&["commit", "-q", "-m", "add sub at its tip"]);
    let sub = s.dir.join("sub");
    let sub_git = |args: &[&str]| {
      let out = Command::new("git")
        .args(args)
        .current_dir(&sub)
        .output()
        .unwrap();
      assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
      );
      String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    sub_git(&["checkout", "-q", &first]);
    let state = |s: &Scratch| s.repo().submodules().unwrap()[0].state;
    assert_eq!(state(&s), crate::SubmoduleState::Moved);

    RemoteJob::SubmoduleUpdate { path: Some("sub".into()), init: false }
      .run(&s.dir)
      .unwrap();
    assert_eq!(sub_git(&["rev-parse", "HEAD"]), second);
    assert_eq!(state(&s), crate::SubmoduleState::Current);

    s.git(&["submodule", "deinit", "-q", "-f", "sub"]);
    assert_eq!(state(&s), crate::SubmoduleState::Uninitialized);
    RemoteJob::SubmoduleUpdate { path: None, init: true }
      .run(&s.dir)
      .unwrap();
    assert_eq!(state(&s), crate::SubmoduleState::Current);
  }

  #[test]
  fn parses_track_and_remotes() {
    assert_eq!(parse_track("ahead 3, behind 2"), (3, 2, false));
    assert_eq!(parse_track("behind 7"), (0, 7, false));
    assert_eq!(parse_track("gone"), (0, 0, true));
    assert_eq!(parse_track(""), (0, 0, false));
    let r = parse_remotes("origin\t/a (fetch)\norigin\t/b (push)\nup\thttps://x (fetch)\n");
    assert_eq!(
      r,
      [
        Remote { name: "origin".into(), url: "/a".into() },
        Remote { name: "up".into(), url: "https://x".into() }
      ]
    );
  }

  #[test]
  fn unpushed_and_incoming_commits_are_told_apart() {
    let s = Scratch::new("unpushed");
    let repo = s.repo();
    assert!(
      repo.refs_info().unwrap().unpushed.contains(&s.rev("HEAD")),
      "nothing is pushed yet"
    );

    s.git(&["push", "-q", "-u", "origin", "main"]);
    assert!(repo.refs_info().unwrap().unpushed.is_empty(), "all pushed");

    s.commit("local one");
    s.commit("local two");
    s.git(&["branch", "side"]);
    let info = repo.refs_info().unwrap();
    assert_eq!(info.unpushed.len(), 2);
    assert!(info.unpushed.contains(&s.rev("HEAD")) && info.unpushed.contains(&s.rev("HEAD~1")));
    assert!(info.incoming.is_empty());

    // Someone else's commit lands on origin/main; after a fetch it is incoming.
    s.git(&["push", "-q", "origin", "HEAD:main"]);
    s.git(&["reset", "-q", "--hard", "HEAD~2"]);
    s.commit("theirs");
    s.git(&["push", "-q", "-f", "origin", "HEAD:main"]);
    let theirs = s.rev("HEAD");
    s.git(&["reset", "-q", "--hard", "HEAD~1"]);
    s.git(&["fetch", "-q"]);
    let info = repo.refs_info().unwrap();
    assert_eq!(info.incoming.iter().collect::<Vec<_>>(), [&theirs]);
    assert_eq!(
      info.unpushed.len(),
      2,
      "side still holds the two local commits"
    );

    let lone = Scratch::new("no-remote");
    lone.git(&["remote", "remove", "origin"]);
    assert!(
      lone.repo().refs_info().unwrap().unpushed.is_empty(),
      "no remotes, nothing to mark"
    );
  }

  #[test]
  fn splits_remote_branches_by_the_longest_known_remote() {
    let info = RefsInfo {
      tracking: HashMap::new(),
      remotes: vec![
        Remote { name: "a".into(), url: String::new() },
        Remote { name: "a/b".into(), url: String::new() },
      ],
      ..RefsInfo::default()
    };
    assert_eq!(info.split_remote_branch("a/b/main"), ("a/b", "main"));
    assert_eq!(info.split_remote_branch("a/feature/x"), ("a", "feature/x"));
    assert_eq!(info.split_remote_branch("zz/main"), ("zz", "main"));
  }

  #[test]
  fn counts_ahead_and_behind_against_the_upstream() {
    let s = Scratch::new("track");
    let job = RemoteJob::Push {
      remote: "origin".into(),
      branch: "main".into(),
      target: "main".into(),
      set_upstream: true,
      tags: false,
      force_with_lease: false,
      lease_expected: None
    };
    job.run(&s.dir).unwrap();
    let info = s.repo().refs_info().unwrap();
    assert_eq!(info.remotes.len(), 1);
    assert_eq!(
      info.tracking["main"],
      Tracking {
        upstream: "origin/main".into(),
        ahead: 0,
        behind: 0,
        gone: false
      }
    );
    assert_eq!(info.push_remote("main").as_deref(), Some("origin"));

    s.commit("local one");
    s.commit("local two");
    // Someone else pushes to origin: reset our tracking ref back and fake a
    // remote commit.
    let first = s.rev("main~2");
    let other = s
      .git(&[
        "commit-tree",
        "-p",
        &first,
        "-m",
        "remote",
        &format!("{first}^{{tree}}")
      ])
      .trim()
      .to_string();
    s.git(&["update-ref", "refs/remotes/origin/main", &other]);
    let info = s.repo().refs_info().unwrap();
    assert_eq!(
      (info.tracking["main"].ahead, info.tracking["main"].behind),
      (2, 1)
    );

    s.git(&["branch", "loose"]);
    assert!(
      !s.repo().refs_info().unwrap().tracking.contains_key("loose"),
      "no upstream, no entry"
    );
  }

  #[test]
  fn rename_delete_and_upstream() {
    let s = Scratch::new("branch");
    let repo = s.repo();
    s.git(&["branch", "topic"]);
    repo.rename_branch("topic", "renamed").unwrap();
    assert!(repo.branches().unwrap().iter().any(|b| b.name == "renamed"));
    assert!(
      repo.rename_branch("renamed", "main").is_err(),
      "an existing name is refused"
    );

    // An unmerged branch: -d refuses, so the UI asks to force.
    s.git(&["switch", "-q", "renamed"]);
    s.commit("only on renamed");
    s.git(&["switch", "-q", "main"]);
    assert!(!repo.is_merged("renamed"));
    assert!(repo.delete_branch("renamed").is_err());
    repo.force_delete_branch("renamed").unwrap();
    assert!(repo.branches().unwrap().iter().all(|b| b.name != "renamed"));
    s.git(&["branch", "merged"]);
    assert!(repo.is_merged("merged"));

    RemoteJob::Fetch { remote: None, prune: true }
      .run(&s.dir)
      .unwrap();
    RemoteJob::Push {
      remote: "origin".into(),
      branch: "main".into(),
      target: "main".into(),
      set_upstream: false,
      tags: false,
      force_with_lease: false,
      lease_expected: None
    }
    .run(&s.dir)
    .unwrap();
    RemoteJob::Fetch { remote: Some("origin".into()), prune: false }
      .run(&s.dir)
      .unwrap();
    repo.set_upstream("merged", "origin/main").unwrap();
    assert_eq!(
      repo.refs_info().unwrap().tracking["merged"].upstream,
      "origin/main"
    );
    repo.unset_upstream("merged").unwrap();
    assert!(!repo.refs_info().unwrap().tracking.contains_key("merged"));
  }

  #[test]
  fn push_sets_upstream_and_force_with_lease_overwrites() {
    let s = Scratch::new("push");
    s.git(&["switch", "-q", "-c", "feature"]);
    s.commit("feature work");
    let push = |force| RemoteJob::Push {
      remote: "origin".into(),
      branch: "feature".into(),
      target: "feature".into(),
      set_upstream: true,
      tags: true,
      force_with_lease: force,
      lease_expected: None
    };
    s.git(&["tag", "v1"]);
    push(false).run(&s.dir).unwrap();
    assert_eq!(
      s.bare_git(&["rev-parse", "refs/heads/feature"]).unwrap(),
      s.rev("feature")
    );
    assert!(
      s.bare_git(&["rev-parse", "refs/tags/v1"]).is_ok(),
      "tags went too"
    );
    assert_eq!(
      s.repo().refs_info().unwrap().tracking["feature"].upstream,
      "origin/feature"
    );

    s.git(&[
      "commit",
      "-q",
      "--amend",
      "--allow-empty",
      "-m",
      "rewritten"
    ]);
    assert!(
      push(false).run(&s.dir).is_err(),
      "a rewrite isn't a fast-forward"
    );
    push(true).run(&s.dir).unwrap();
    assert_eq!(
      s.bare_git(&["rev-parse", "refs/heads/feature"]).unwrap(),
      s.rev("feature")
    );
  }

  #[test]
  fn pull_rebases_with_autostash() {
    let s = Scratch::new("pull");
    RemoteJob::Push {
      remote: "origin".into(),
      branch: "main".into(),
      target: "main".into(),
      set_upstream: true,
      tags: false,
      force_with_lease: false,
      lease_expected: None
    }
    .run(&s.dir)
    .unwrap();
    // Another clone pushes a commit.
    let other = s.dir.parent().unwrap().join("other");
    let ok = Command::new("git")
      .args([
        "clone",
        "-q",
        s.bare.to_str().unwrap(),
        other.to_str().unwrap()
      ])
      .status()
      .unwrap();
    assert!(ok.success());
    let ok = Command::new("git")
      .args([
        "-c",
        "user.name=O",
        "-c",
        "user.email=o@example.com",
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "theirs"
      ])
      .current_dir(&other)
      .status()
      .unwrap();
    assert!(ok.success());
    assert!(
      Command::new("git")
        .args(["push", "-q"])
        .current_dir(&other)
        .status()
        .unwrap()
        .success()
    );

    s.commit("ours");
    std::fs::write(s.dir.join("dirty.txt"), "x").unwrap();
    s.git(&["add", "dirty.txt"]);
    RemoteJob::Pull { rebase: true, autostash: true }
      .run(&s.dir)
      .unwrap();
    let log = s.git(&["log", "--format=%s"]);
    assert_eq!(
      log.lines().collect::<Vec<_>>(),
      ["ours", "theirs", "first"],
      "rebased, not merged"
    );
    assert!(
      s.dir.join("dirty.txt").exists(),
      "the stashed change is back"
    );
  }

  #[test]
  fn remotes_and_tags() {
    let s = Scratch::new("remotes");
    let repo = s.repo();
    let url = s.bare.to_str().unwrap().to_string();
    repo.add_remote("mirror", &url).unwrap();
    assert!(repo.add_remote("mirror", &url).is_err());
    repo.set_remote_url("mirror", "/nowhere").unwrap();
    repo.rename_remote("mirror", "backup").unwrap();
    let info = repo.refs_info().unwrap();
    assert_eq!(
      info
        .remotes
        .iter()
        .map(|r| (r.name.as_str(), r.url.as_str()))
        .collect::<Vec<_>>(),
      [("backup", "/nowhere"), ("origin", url.as_str())]
    );
    repo.remove_remote("backup").unwrap();
    assert_eq!(repo.refs_info().unwrap().remotes.len(), 1);

    s.git(&["tag", "v1"]);
    RemoteJob::PushTag { remote: "origin".into(), tag: "v1".into() }
      .run(&s.dir)
      .unwrap();
    assert!(s.bare_git(&["rev-parse", "refs/tags/v1"]).is_ok());
    RemoteJob::DeleteRemoteTag { remote: "origin".into(), tag: "v1".into() }
      .run(&s.dir)
      .unwrap();
    assert!(
      s.bare_git(&["rev-parse", "--verify", "-q", "refs/tags/v1"])
        .is_err()
    );
    repo.delete_tag("v1").unwrap();
    assert!(repo.tags().unwrap().is_empty());

    repo.create_branch_at("from-tag", "main", false).unwrap();
    assert_eq!(s.rev("from-tag"), s.rev("main"));
    s.commit("second");
    repo.create_branch_at("old", "main~1", true).unwrap();
    assert_eq!(repo.head_branch().unwrap().as_deref(), Some("old"));
    s.git(&["switch", "-q", "main"]);
    s.git(&["switch", "-q", "old"]);
    repo.rebase_onto("main").unwrap();
    assert_eq!(s.rev("old"), s.rev("main"));
  }
}
