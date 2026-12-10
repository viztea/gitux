//! Operations that stop part-way for a person: a merge, rebase, cherry-pick or revert that hit
//! conflicts, or a bisect. git records them as files in the git directory; [`Repo::operation`]
//! reads those, and the methods here continue, skip or abort them and resolve conflicted files.

use std::io::Write;
use std::path::Path;
use std::process::Stdio;

use crate::worktree::run_git;
use crate::{Error, Repo, read_err};

/// What kind of operation is in progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperationKind {
    Merge,
    Rebase,
    CherryPick,
    Revert,
    Bisect,
    /// Applying a mailbox of patches (`git am`).
    Am,
}

impl OperationKind {
    /// The noun, in sentence case: "Merge", "Rebase", "Cherry-pick".
    pub fn noun(self) -> &'static str {
        match self {
            OperationKind::Merge => "Merge",
            OperationKind::Rebase => "Rebase",
            OperationKind::CherryPick => "Cherry-pick",
            OperationKind::Revert => "Revert",
            OperationKind::Bisect => "Bisect",
            OperationKind::Am => "Patch",
        }
    }

    /// Whether it can skip the current step (a rebase, or applying patches).
    pub fn can_skip(self) -> bool {
        matches!(self, OperationKind::Rebase | OperationKind::Am)
    }

    /// Whether it has a next step to continue to (a bisect is stepped with good and bad).
    pub fn can_continue(self) -> bool {
        self != OperationKind::Bisect
    }
}

/// An operation in progress, as the banner describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Operation {
    pub kind: OperationKind,
    /// The branch being changed: the one HEAD was on when it started. `None` when HEAD was
    /// detached.
    pub head: Option<String>,
    /// The other side, by branch name where one points at it, else by short id: what's being
    /// merged in, what a rebase replays onto, the commit being picked or reverted.
    pub other: Option<String>,
    /// For a rebase, which step of how many it's on.
    pub step: Option<(usize, usize)>,
}

impl Operation {
    /// One line for the banner: "Rebasing main onto feature (3/7)", "Merging feature into
    /// main".
    pub fn describe(&self) -> String {
        let head = self.head.as_deref().unwrap_or("HEAD");
        let other = self.other.as_deref();
        let mut line = match (self.kind, other) {
            (OperationKind::Merge, Some(o)) => format!("Merging {o} into {head}"),
            (OperationKind::Merge, None) => format!("Merging into {head}"),
            (OperationKind::Rebase, Some(o)) => format!("Rebasing {head} onto {o}"),
            (OperationKind::Rebase, None) => format!("Rebasing {head}"),
            (OperationKind::CherryPick, Some(o)) => format!("Cherry-picking {o} onto {head}"),
            (OperationKind::CherryPick, None) => format!("Cherry-picking onto {head}"),
            (OperationKind::Revert, Some(o)) => format!("Reverting {o} on {head}"),
            (OperationKind::Revert, None) => format!("Reverting on {head}"),
            (OperationKind::Bisect, _) => format!("Bisecting {head}"),
            (OperationKind::Am, _) => format!("Applying patches to {head}"),
        };
        if let Some((n, m)) = self.step {
            line.push_str(&format!(" ({n}/{m})"));
        }
        line
    }
}

/// The three sides of a conflicted file, from index stages 1, 2 and 3; `None` where that side
/// has no file (added on one side only, or deleted on one).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ConflictVersions {
    pub base: Option<Vec<u8>>,
    pub ours: Option<Vec<u8>>,
    pub theirs: Option<Vec<u8>>,
}

/// Which side of a conflict to take a whole file from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Take {
    Ours,
    Theirs,
}

fn read_trimmed(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Runs `git` like `run_git`, but with `GIT_EDITOR=true` so a step that would open an editor
/// for a message (continuing a rebase, cherry-pick or revert) takes git's message as it is.
fn run_git_no_editor(root: &Path, args: &[&str]) -> Result<(), Error> {
    let out = crate::config::git_command()
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_EDITOR", "true")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| Error::Git(format!("running git: {e}")))?;
    if out.status.success() {
        return Ok(());
    }
    // A failed continue can explain itself on stdout ("You must edit all merge conflicts...").
    let mut msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if msg.is_empty() {
        msg = String::from_utf8_lossy(&out.stdout).trim().to_string();
    }
    Err(Error::Git(if msg.is_empty() { format!("git {} failed", args.join(" ")) } else { msg }))
}

impl Repo {
    /// The merge, rebase, cherry-pick, revert or bisect in progress, if any.
    pub fn operation(&self) -> Option<Operation> {
        let dir = self.repo.git_dir();
        let am = dir.join("rebase-apply");
        if am.join("applying").exists() {
            let n = read_trimmed(&am.join("next")).and_then(|n| n.parse().ok());
            let m = read_trimmed(&am.join("last")).and_then(|m| m.parse().ok());
            let step = n.zip(m).filter(|&(n, m): &(usize, usize)| n >= 1 && m >= 1).map(|(n, m)| (n.min(m), m));
            return Some(Operation { kind: OperationKind::Am, head: self.head_branch().ok().flatten(), other: None, step });
        }
        for sub in ["rebase-merge", "rebase-apply"] {
            let d = dir.join(sub);
            if !d.is_dir() {
                continue;
            }
            let head = read_trimmed(&d.join("head-name"))
                .map(|h| h.strip_prefix("refs/heads/").map(str::to_string).unwrap_or(h))
                .filter(|h| h != "detached HEAD");
            let other = read_trimmed(&d.join("onto")).map(|id| self.name_of(&id));
            let (num, end) = if sub == "rebase-merge" { ("msgnum", "end") } else { ("next", "last") };
            let n = read_trimmed(&d.join(num)).and_then(|n| n.parse().ok());
            let m = read_trimmed(&d.join(end)).and_then(|m| m.parse().ok());
            let step = n.zip(m).filter(|&(n, m): &(usize, usize)| n >= 1 && m >= 1).map(|(n, m)| (n.min(m), m));
            return Some(Operation { kind: OperationKind::Rebase, head, other, step });
        }
        let head = self.head_branch().ok().flatten();
        let at = |file: &str, kind| {
            read_trimmed(&dir.join(file)).map(|id| Operation { kind, head: head.clone(), other: Some(self.name_of(&id)), step: None })
        };
        if let Some(op) = at("MERGE_HEAD", OperationKind::Merge) {
            return Some(op);
        }
        if let Some(op) = at("CHERRY_PICK_HEAD", OperationKind::CherryPick) {
            return Some(op);
        }
        if let Some(op) = at("REVERT_HEAD", OperationKind::Revert) {
            return Some(op);
        }
        if dir.join("BISECT_LOG").exists() {
            let head = read_trimmed(&dir.join("BISECT_START")).or(head);
            return Some(Operation { kind: OperationKind::Bisect, head, other: None, step: None });
        }
        None
    }

    /// A name for commit `id`: a local branch pointing at it, else a remote branch, else its
    /// short id. The first line of a multi-line file (MERGE_HEAD of an octopus) is used.
    fn name_of(&self, id: &str) -> String {
        let id = id.lines().next().unwrap_or(id).trim();
        let refs = run_git(
            self.root(),
            &["for-each-ref", "--points-at", id, "--format=%(refname)", "refs/heads", "refs/remotes"],
            None,
        )
        .map(|o| String::from_utf8_lossy(&o).into_owned())
        .unwrap_or_default();
        let local = refs.lines().find_map(|r| r.strip_prefix("refs/heads/"));
        let remote = refs.lines().filter_map(|r| r.strip_prefix("refs/remotes/")).find(|r| !r.ends_with("/HEAD"));
        local.or(remote).map(str::to_string).unwrap_or_else(|| id.chars().take(7).collect())
    }

    /// The message git prepared for the merge commit (`.git/MERGE_MSG`), comment lines
    /// dropped; `None` when there isn't one.
    pub fn merge_message(&self) -> Option<String> {
        let raw = std::fs::read_to_string(self.repo.git_dir().join("MERGE_MSG")).ok()?;
        let kept: Vec<&str> = raw.lines().filter(|l| !l.starts_with('#')).collect();
        let msg = kept.join("\n").trim().to_string();
        (!msg.is_empty()).then_some(msg)
    }

    /// Goes on with the operation once its conflicts are resolved and staged. A merge is
    /// committed with `message`, or git's prepared message when that is `None` or blank; the
    /// others take git's message for the step.
    pub fn continue_operation(&self, message: Option<&str>) -> Result<(), Error> {
        let Some(op) = self.operation() else { return Err(Error::Git("Nothing is in progress.".into())) };
        let root = self.root();
        match op.kind {
            OperationKind::Merge => match message.map(str::trim).filter(|m| !m.is_empty()) {
                Some(m) => run_git(root, &["commit", "-q", "-F", "-"], Some(m.as_bytes())).map(drop),
                None => run_git_no_editor(root, &["commit", "-q", "--no-edit"]),
            },
            OperationKind::Rebase => run_git_no_editor(root, &["rebase", "--continue"]),
            OperationKind::CherryPick => run_git_no_editor(root, &["cherry-pick", "--continue"]),
            OperationKind::Revert => run_git_no_editor(root, &["revert", "--continue"]),
            OperationKind::Bisect => Err(Error::Git("A bisect is stepped by marking commits good or bad.".into())),
            OperationKind::Am => run_git_no_editor(root, &["am", "--continue"]),
        }
    }

    /// Skips the current commit of a rebase (or a multi-commit cherry-pick or revert).
    pub fn skip_operation(&self) -> Result<(), Error> {
        match self.operation().map(|o| o.kind) {
            Some(OperationKind::Rebase) => run_git_no_editor(self.root(), &["rebase", "--skip"]),
            Some(OperationKind::CherryPick) => run_git_no_editor(self.root(), &["cherry-pick", "--skip"]),
            Some(OperationKind::Revert) => run_git_no_editor(self.root(), &["revert", "--skip"]),
            Some(OperationKind::Am) => run_git_no_editor(self.root(), &["am", "--skip"]),
            _ => Err(Error::Git("Only a rebase can skip a commit.".into())),
        }
    }

    /// Abandons the operation, putting the branch and working copy back as they were before it
    /// started (a bisect goes back to the commit it started from).
    pub fn abort_operation(&self) -> Result<(), Error> {
        let Some(op) = self.operation() else { return Err(Error::Git("Nothing is in progress.".into())) };
        let args: &[&str] = match op.kind {
            OperationKind::Merge => &["merge", "--abort"],
            OperationKind::Rebase => &["rebase", "--abort"],
            OperationKind::CherryPick => &["cherry-pick", "--abort"],
            OperationKind::Revert => &["revert", "--abort"],
            OperationKind::Bisect => &["bisect", "reset"],
            OperationKind::Am => &["am", "--abort"],
        };
        run_git(self.root(), args, None).map(drop)
    }

    /// The base, ours and theirs versions of conflicted `path`, from index stages 1, 2 and 3.
    pub fn conflict_versions(&self, path: &str) -> Result<ConflictVersions, Error> {
        use gix::index::entry::Stage;
        let index = self.repo.index_or_empty().map_err(read_err)?;
        let blob = |stage| -> Result<Option<Vec<u8>>, Error> {
            let Some(entry) = index.entry_by_path_and_stage(path.into(), stage) else { return Ok(None) };
            let obj = self.repo.find_object(entry.id).map_err(read_err)?;
            Ok(Some(obj.detach().data))
        };
        Ok(ConflictVersions { base: blob(Stage::Base)?, ours: blob(Stage::Ours)?, theirs: blob(Stage::Theirs)? })
    }

    /// Resolves each of `paths` with one side's whole file and stages it. Where that side
    /// deleted the file, the file is removed.
    pub fn take(&self, side: Take, paths: &[&str]) -> Result<(), Error> {
        for path in paths {
            let v = self.conflict_versions(path)?;
            let present = match side {
                Take::Ours => v.ours.is_some(),
                Take::Theirs => v.theirs.is_some(),
            };
            if present {
                let flag = if side == Take::Ours { "--ours" } else { "--theirs" };
                run_git(self.root(), &["checkout", flag, "--", path], None)?;
                run_git(self.root(), &["add", "--", path], None)?;
            } else {
                run_git(self.root(), &["rm", "-q", "--ignore-unmatch", "--", path], None)?;
            }
        }
        Ok(())
    }

    /// Marks `paths` resolved as they are on disk: stages them, or their deletion.
    pub fn mark_resolved(&self, paths: &[&str]) -> Result<(), Error> {
        self.stage(paths)
    }

    /// Writes `contents` to conflicted `path` and stages it, resolving it.
    pub fn resolve_with(&self, path: &str, contents: &[u8]) -> Result<(), Error> {
        let full = self.root().join(path);
        let mut f = std::fs::File::create(&full).map_err(read_err)?;
        f.write_all(contents).map_err(read_err)?;
        drop(f);
        self.stage(&[path])
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::ChangeKind;
    use std::path::PathBuf;

    /// A repository where `main` and `feature` both changed line 2 of `a.txt`; removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gitux-op-{name}-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            std::fs::create_dir_all(&dir).unwrap();
            let s = Scratch(dir);
            s.git(&["init", "-q", "-b", "main"]);
            for (k, v) in [("user.name", "Tester"), ("user.email", "t@example.com"), ("commit.gpgsign", "false")] {
                s.git(&["config", k, v]);
            }
            s.write("a.txt", "one\ntwo\nthree\n");
            s.git(&["add", "-A"]);
            s.git(&["commit", "-q", "-m", "base"]);
            s.git(&["checkout", "-q", "-b", "feature"]);
            s.write("a.txt", "one\nTWO from feature\nthree\n");
            s.git(&["commit", "-q", "-am", "feature edit"]);
            s.git(&["checkout", "-q", "main"]);
            s.write("a.txt", "one\nTwo from main\nthree\n");
            s.git(&["commit", "-q", "-am", "main edit"]);
            s
        }

        fn git(&self, args: &[&str]) -> bool {
            std::process::Command::new("git")
                .args(args)
                .current_dir(&self.0)
                .env("GIT_EDITOR", "true")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .unwrap()
                .success()
        }

        fn write(&self, path: &str, contents: &str) {
            std::fs::write(self.0.join(path), contents).unwrap();
        }

        fn read(&self, path: &str) -> String {
            std::fs::read_to_string(self.0.join(path)).unwrap()
        }

        fn repo(&self) -> Repo {
            Repo::discover(&self.0).unwrap()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    fn conflicted(repo: &Repo) -> Vec<String> {
        repo.status().unwrap().unstaged.into_iter().filter(|f| f.kind == ChangeKind::Conflicted).map(|f| f.path).collect()
    }

    #[test]
    fn a_clean_repository_has_nothing_in_progress() {
        let s = Scratch::new("none");
        assert_eq!(s.repo().operation(), None);
    }

    #[test]
    fn a_conflicted_merge_is_detected_resolved_with_ours_and_committed_with_its_message() {
        let s = Scratch::new("merge");
        assert!(!s.git(&["merge", "feature"]), "the merge stops on the conflict");
        let repo = s.repo();
        let op = repo.operation().unwrap();
        assert_eq!(op.kind, OperationKind::Merge);
        assert_eq!(op.describe(), "Merging feature into main");
        assert_eq!(conflicted(&repo), ["a.txt"]);

        let v = repo.conflict_versions("a.txt").unwrap();
        assert_eq!(v.base.as_deref(), Some(&b"one\ntwo\nthree\n"[..]));
        assert_eq!(v.ours.as_deref(), Some(&b"one\nTwo from main\nthree\n"[..]));
        assert_eq!(v.theirs.as_deref(), Some(&b"one\nTWO from feature\nthree\n"[..]));
        assert!(repo.merge_message().unwrap().starts_with("Merge branch 'feature'"));

        assert!(repo.continue_operation(None).is_err(), "conflicts are still there");
        repo.take(Take::Ours, &["a.txt"]).unwrap();
        assert!(conflicted(&repo).is_empty());
        assert_eq!(s.read("a.txt"), "one\nTwo from main\nthree\n");
        repo.continue_operation(None).unwrap();
        assert_eq!(repo.operation(), None);
        let parents = run_git(&s.0, &["rev-list", "--parents", "-1", "HEAD"], None).unwrap();
        assert_eq!(String::from_utf8_lossy(&parents).split_whitespace().count(), 3, "a merge commit");
        assert!(repo.head_message().unwrap().starts_with("Merge branch 'feature'"));
    }

    #[test]
    fn theirs_and_a_hand_written_resolution_and_abort() {
        let s = Scratch::new("theirs");
        s.git(&["merge", "feature"]);
        let repo = s.repo();
        repo.take(Take::Theirs, &["a.txt"]).unwrap();
        assert_eq!(s.read("a.txt"), "one\nTWO from feature\nthree\n");
        repo.abort_operation().unwrap();
        assert_eq!(repo.operation(), None);
        assert_eq!(s.read("a.txt"), "one\nTwo from main\nthree\n", "abort puts main back");

        s.git(&["merge", "feature"]);
        repo.resolve_with("a.txt", b"one\nboth\nthree\n").unwrap();
        assert!(conflicted(&repo).is_empty());
        repo.continue_operation(Some("Merge it my way")).unwrap();
        assert_eq!(repo.head_message().as_deref(), Some("Merge it my way"));
    }

    #[test]
    fn a_rebase_reports_its_step_and_can_skip_or_continue() {
        let s = Scratch::new("rebase");
        s.git(&["checkout", "-q", "feature"]);
        s.write("b.txt", "b\n");
        s.git(&["add", "b.txt"]);
        s.git(&["commit", "-q", "-m", "add b"]);
        assert!(!s.git(&["rebase", "main"]), "the first commit conflicts");
        let repo = s.repo();
        let op = repo.operation().unwrap();
        assert_eq!(op.kind, OperationKind::Rebase);
        assert_eq!(op.head.as_deref(), Some("feature"));
        assert_eq!(op.other.as_deref(), Some("main"));
        assert_eq!(op.step, Some((1, 2)));
        assert_eq!(op.describe(), "Rebasing feature onto main (1/2)");
        assert_eq!(conflicted(&repo), ["a.txt"]);

        s.write("a.txt", "one\nrebased\nthree\n");
        repo.mark_resolved(&["a.txt"]).unwrap();
        repo.continue_operation(None).unwrap();
        assert_eq!(repo.operation(), None, "the second commit applies cleanly");
        let log: Vec<String> = repo.log(10).unwrap().into_iter().map(|c| c.summary).collect();
        assert_eq!(log, ["add b", "feature edit", "main edit", "base"]);

        // Skip drops the conflicting commit instead.
        let s2 = Scratch::new("rebase-skip");
        s2.git(&["checkout", "-q", "feature"]);
        assert!(!s2.git(&["rebase", "main"]));
        let repo2 = s2.repo();
        repo2.skip_operation().unwrap();
        assert_eq!(repo2.operation(), None);
        assert_eq!(repo2.head_message().as_deref(), Some("main edit"));
    }

    #[test]
    fn cherry_pick_and_revert_conflicts_and_bisect_are_detected() {
        let s = Scratch::new("pick");
        assert!(!s.git(&["cherry-pick", "feature"]));
        let repo = s.repo();
        let op = repo.operation().unwrap();
        assert_eq!(op.kind, OperationKind::CherryPick);
        assert_eq!(op.describe(), "Cherry-picking feature onto main");
        repo.abort_operation().unwrap();
        assert_eq!(repo.operation(), None);

        s.write("a.txt", "one\nlater\nthree\n");
        s.git(&["commit", "-q", "-am", "later"]);
        assert!(!s.git(&["revert", "--no-edit", "HEAD~1"]));
        assert_eq!(repo.operation().map(|o| o.kind), Some(OperationKind::Revert));
        repo.abort_operation().unwrap();

        s.git(&["bisect", "start"]);
        let op = repo.operation().unwrap();
        assert_eq!(op.kind, OperationKind::Bisect);
        assert!(!op.kind.can_continue());
        repo.abort_operation().unwrap();
        assert_eq!(repo.operation(), None);
    }

    #[test]
    fn taking_the_side_that_deleted_the_file_removes_it() {
        let s = Scratch::new("delete");
        s.git(&["checkout", "-q", "feature"]);
        s.git(&["rm", "-q", "a.txt"]);
        s.git(&["commit", "-q", "-m", "delete a"]);
        s.git(&["checkout", "-q", "main"]);
        assert!(!s.git(&["merge", "feature"]));
        let repo = s.repo();
        let v = repo.conflict_versions("a.txt").unwrap();
        assert!(v.ours.is_some() && v.theirs.is_none());
        repo.take(Take::Theirs, &["a.txt"]).unwrap();
        assert!(!s.0.join("a.txt").exists());
        assert!(conflicted(&repo).is_empty());
        repo.continue_operation(None).unwrap();
    }
}
