//! What the history's commit menu does to a commit: check it out detached, branch or tag it,
//! cherry-pick or revert it onto HEAD, reset the current branch to it, and read its message.
//!
//! Every write shells out to `git`, as the rest of the working-copy commands do. A cherry-pick
//! or revert that stops on conflicts leaves the repository mid-operation, for the user to
//! resolve, and fails with a message that says so.

use crate::worktree::run_git;
use crate::{Error, Repo};

/// How far `git reset` goes back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ResetMode {
    /// Moves the branch only; the changes since stay staged.
    Soft,
    /// Moves the branch and the index; the changes since stay in the working tree, unstaged.
    #[default]
    Mixed,
    /// Moves the branch, index and working tree; every change since is lost.
    Hard,
}

impl ResetMode {
    pub const ALL: [ResetMode; 3] = [ResetMode::Soft, ResetMode::Mixed, ResetMode::Hard];

    /// Its name, as a chooser labels it.
    pub fn name(self) -> &'static str {
        match self {
            ResetMode::Soft => "Soft",
            ResetMode::Mixed => "Mixed",
            ResetMode::Hard => "Hard",
        }
    }

    /// What it keeps, in a sentence.
    pub fn describe(self) -> &'static str {
        match self {
            ResetMode::Soft => "Keeps every change since, staged.",
            ResetMode::Mixed => "Keeps every change since, unstaged.",
            ResetMode::Hard => "Discards every change since, and local changes too.",
        }
    }

    fn flag(self) -> &'static str {
        match self {
            ResetMode::Soft => "--soft",
            ResetMode::Mixed => "--mixed",
            ResetMode::Hard => "--hard",
        }
    }
}

/// The operation a cherry-pick or revert leaves behind when it stops: its name, and the ref
/// that marks it in progress.
#[derive(Clone, Copy)]
enum Replay {
    CherryPick,
    Revert,
}

impl Replay {
    fn command(self) -> &'static str {
        match self {
            Replay::CherryPick => "cherry-pick",
            Replay::Revert => "revert",
        }
    }

    fn marker(self) -> &'static str {
        match self {
            Replay::CherryPick => "CHERRY_PICK_HEAD",
            Replay::Revert => "REVERT_HEAD",
        }
    }

    fn doing(self) -> &'static str {
        match self {
            Replay::CherryPick => "Cherry-picking",
            Replay::Revert => "Reverting",
        }
    }
}

impl Repo {
    fn run(&self, args: &[&str], stdin: Option<&[u8]>) -> Result<(), Error> {
        run_git(self.root(), args, stdin).map(drop)
    }

    /// Checks out commit `id` with a detached HEAD. Local changes come along; git refuses,
    /// changing nothing, when they would be overwritten.
    pub fn checkout_detached(&self, id: &str) -> Result<(), Error> {
        self.run(&["switch", "-q", "--detach", id], None)
    }

    /// Tags commit `id` as `name`: an annotated tag carrying `message` when it has any text,
    /// a lightweight one otherwise.
    pub fn create_tag(&self, name: &str, id: &str, message: &str) -> Result<(), Error> {
        let message = message.trim();
        if message.is_empty() {
            self.run(&["tag", name, id], None)
        } else {
            self.run(&["tag", "-a", "-F", "-", name, id], Some(message.as_bytes()))
        }
    }

    /// Applies commit `id`'s changes onto HEAD as a new commit. A merge is picked against its
    /// first parent. Stops on conflicts, leaving them for the user to resolve.
    pub fn cherry_pick(&self, id: &str) -> Result<(), Error> {
        self.replay(Replay::CherryPick, &[id])
    }

    /// Commits the inverse of commit `id` onto HEAD, with git's default message. A merge is
    /// reverted against its first parent. Stops on conflicts, leaving them for the user.
    pub fn revert(&self, id: &str) -> Result<(), Error> {
        self.replay(Replay::Revert, &[id])
    }

    /// Cherry-picks `ids` onto HEAD one after another, in the order given (oldest first keeps
    /// them in history order). Stops at the first conflict; continuing or skipping goes on
    /// with the rest.
    pub fn cherry_pick_commits(&self, ids: &[&str]) -> Result<(), Error> {
        self.replay(Replay::CherryPick, ids)
    }

    /// Reverts `ids` one after another, in the order given (newest first undoes them cleanly),
    /// each as its own commit. Stops at the first conflict, like [`Repo::cherry_pick_commits`].
    pub fn revert_commits(&self, ids: &[&str]) -> Result<(), Error> {
        self.replay(Replay::Revert, ids)
    }

    fn replay(&self, op: Replay, ids: &[&str]) -> Result<(), Error> {
        if ids.is_empty() {
            return Ok(());
        }
        let mut merge = false;
        for id in ids {
            merge |= self.parent_count(id)? > 1;
        }
        let mut args = vec![op.command(), "--no-edit"];
        // git takes -m on ordinary commits too, so one merge among them is enough.
        if merge {
            args.extend(["-m", "1"]);
        }
        args.extend_from_slice(ids);
        let Err(e) = self.run(&args, None) else { return Ok(()) };
        if !self.in_progress(op) {
            return Err(e);
        }
        let conflicted: Vec<String> = self
            .status()
            .map(|s| {
                s.unstaged.into_iter().filter(|f| f.kind == crate::ChangeKind::Conflicted).map(|f| f.path).collect()
            })
            .unwrap_or_default();
        // The commit it stopped at.
        let at = run_git(self.root(), &["rev-parse", "-q", "--verify", op.marker()], None)
            .map(|o| String::from_utf8_lossy(&o).trim().to_string())
            .unwrap_or_else(|_| ids[0].to_string());
        let short = &at[..at.len().min(7)];
        let files = match conflicted.len() {
            0 => String::new(),
            1 => format!(" in {}", conflicted[0]),
            n => format!(" in {n} files"),
        };
        let of = match ids.len() {
            1 => String::new(),
            n => {
                let k = ids.iter().position(|i| at.starts_with(i) || i.starts_with(&at)).map_or(String::new(), |k| format!("{} of ", k + 1));
                format!(" ({k}{n})")
            }
        };
        Err(Error::Git(format!(
            "{} {short}{of} stopped on conflicts{files}. Resolve them, then continue or abort the {}.",
            op.doing(),
            op.command()
        )))
    }

    fn in_progress(&self, op: Replay) -> bool {
        run_git(self.root(), &["rev-parse", "-q", "--verify", op.marker()], None).is_ok()
    }

    fn parent_count(&self, id: &str) -> Result<usize, Error> {
        let out = run_git(self.root(), &["rev-list", "--parents", "-n", "1", id], None)?;
        Ok(String::from_utf8_lossy(&out).split_whitespace().count().saturating_sub(1))
    }

    /// Moves the current branch (or a detached HEAD) to commit `id`, as `mode` says.
    pub fn reset_to(&self, id: &str, mode: ResetMode) -> Result<(), Error> {
        self.run(&["reset", "-q", mode.flag(), id, "--"], None)
    }

    /// Commit `id`'s whole message, trailing whitespace removed.
    pub fn commit_message(&self, id: &str) -> Result<String, Error> {
        let out = run_git(self.root(), &["show", "-s", "--format=%B", id, "--"], None)?;
        Ok(String::from_utf8_lossy(&out).trim_end().to_string())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command;

    /// A throwaway repository with identity configured, so gitux's own commands can commit.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gitux-commit-ops-{name}-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            std::fs::create_dir_all(&dir).unwrap();
            let s = Scratch(dir);
            s.git(&["init", "-q", "-b", "main"]);
            for (k, v) in [("user.name", "Tester"), ("user.email", "t@example.com"), ("commit.gpgsign", "false"), ("tag.gpgsign", "false")] {
                s.git(&["config", k, v]);
            }
            s
        }

        fn git(&self, args: &[&str]) -> String {
            let out = Command::new("git").args(args).current_dir(&self.0).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        }

        fn write(&self, path: &str, contents: &str) {
            std::fs::write(self.0.join(path), contents).unwrap();
        }

        fn read(&self, path: &str) -> String {
            std::fs::read_to_string(self.0.join(path)).unwrap()
        }

        /// Writes `path`, commits it with `msg`, and returns the new commit's id.
        fn commit(&self, path: &str, contents: &str, msg: &str) -> String {
            self.write(path, contents);
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "-m", msg]);
            self.git(&["rev-parse", "HEAD"])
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

    #[test]
    fn checks_out_a_commit_detached() {
        let s = Scratch::new("detach");
        let first = s.commit("a.txt", "1\n", "first");
        s.commit("a.txt", "2\n", "second");
        s.repo().checkout_detached(&first).unwrap();
        assert_eq!(s.git(&["rev-parse", "HEAD"]), first);
        assert_eq!(s.repo().head_branch().unwrap(), None, "HEAD is detached");
        assert_eq!(s.read("a.txt"), "1\n");
    }

    #[test]
    fn branches_at_a_commit_with_or_without_checking_out() {
        let s = Scratch::new("branch-at");
        let first = s.commit("a.txt", "1\n", "first");
        s.commit("a.txt", "2\n", "second");
        let repo = s.repo();
        repo.create_branch_at("stay", &first, false).unwrap();
        assert_eq!(s.git(&["rev-parse", "stay"]), first);
        assert_eq!(repo.head_branch().unwrap().as_deref(), Some("main"));
        repo.create_branch_at("go", &first, true).unwrap();
        assert_eq!(s.repo().head_branch().unwrap().as_deref(), Some("go"));
        assert_eq!(s.read("a.txt"), "1\n");
        assert!(repo.create_branch_at("go", &first, false).is_err(), "an existing name is refused");
    }

    #[test]
    fn tags_are_lightweight_without_a_message_and_annotated_with_one() {
        let s = Scratch::new("tag");
        let first = s.commit("a.txt", "1\n", "first");
        s.commit("a.txt", "2\n", "second");
        let repo = s.repo();
        repo.create_tag("light", &first, "  ").unwrap();
        repo.create_tag("v1.0", &first, "Release one\n\nNotes.").unwrap();
        assert_eq!(s.git(&["cat-file", "-t", "light"]), "commit");
        assert_eq!(s.git(&["cat-file", "-t", "v1.0"]), "tag");
        assert_eq!(s.git(&["rev-parse", "v1.0^{commit}"]), first);
        assert_eq!(s.git(&["tag", "-l", "--format=%(contents)", "v1.0"]), "Release one\n\nNotes.");
    }

    #[test]
    fn cherry_picks_and_reverts_onto_head() {
        let s = Scratch::new("pick");
        s.commit("a.txt", "a\n", "base");
        s.git(&["switch", "-q", "-c", "topic"]);
        let pick = s.commit("b.txt", "b\n", "add b");
        s.git(&["switch", "-q", "main"]);
        s.commit("c.txt", "c\n", "main moves on");
        let repo = s.repo();
        repo.cherry_pick(&pick).unwrap();
        assert_eq!(s.read("b.txt"), "b\n");
        assert_eq!(s.git(&["log", "-1", "--format=%s"]), "add b");
        assert_ne!(s.git(&["rev-parse", "HEAD"]), pick, "a new commit");

        let head = s.git(&["rev-parse", "HEAD"]);
        repo.revert(&head).unwrap();
        assert!(!s.0.join("b.txt").exists());
        assert!(s.git(&["log", "-1", "--format=%s"]).starts_with("Revert \"add b\""));
        assert!(repo.status().unwrap().is_clean());
    }

    #[test]
    fn a_conflicting_cherry_pick_stops_mid_way_and_says_so() {
        let s = Scratch::new("pick-conflict");
        s.commit("a.txt", "base\n", "base");
        s.git(&["switch", "-q", "-c", "topic"]);
        let pick = s.commit("a.txt", "topic\n", "topic edit");
        s.git(&["switch", "-q", "main"]);
        s.commit("a.txt", "main\n", "main edit");
        let err = s.repo().cherry_pick(&pick).unwrap_err().to_string();
        assert!(err.contains("stopped on conflicts in a.txt"), "{err}");
        assert!(s.0.join(".git/CHERRY_PICK_HEAD").exists(), "left in progress");
        let status = s.repo().status().unwrap();
        assert!(status.unstaged.iter().any(|f| f.kind == crate::ChangeKind::Conflicted));
    }

    #[test]
    fn a_conflicting_revert_stops_mid_way_and_says_so() {
        let s = Scratch::new("revert-conflict");
        s.commit("a.txt", "one\n", "one");
        let two = s.commit("a.txt", "two\n", "two");
        s.commit("a.txt", "three\n", "three");
        let err = s.repo().revert(&two).unwrap_err().to_string();
        assert!(err.starts_with("Reverting") && err.contains("abort the revert"), "{err}");
        assert!(s.0.join(".git/REVERT_HEAD").exists());
    }

    #[test]
    fn several_commits_pick_in_order_and_revert_newest_first() {
        let s = Scratch::new("pick-many");
        s.commit("a.txt", "a\n", "base");
        s.git(&["switch", "-q", "-c", "topic"]);
        let one = s.commit("b.txt", "1\n", "b one");
        let two = s.commit("b.txt", "2\n", "b two");
        s.git(&["switch", "-q", "main"]);
        let repo = s.repo();
        repo.cherry_pick_commits(&[&one, &two]).unwrap();
        assert_eq!(s.git(&["log", "-2", "--format=%s"]), "b two\nb one");
        assert_eq!(s.read("b.txt"), "2\n");

        let picked = s.git(&["rev-list", "-2", "HEAD"]);
        let picked: Vec<&str> = picked.lines().collect();
        repo.revert_commits(&picked).unwrap();
        assert!(!s.0.join("b.txt").exists());
        assert!(s.git(&["log", "-1", "--format=%s"]).starts_with("Revert \"b one\""));
    }

    #[test]
    fn a_conflict_partway_through_says_which_commit_of_how_many() {
        let s = Scratch::new("pick-many-conflict");
        s.commit("a.txt", "base\n", "base");
        s.git(&["switch", "-q", "-c", "topic"]);
        let one = s.commit("b.txt", "b\n", "clean");
        let two = s.commit("a.txt", "topic\n", "clash");
        let three = s.commit("c.txt", "c\n", "after");
        s.git(&["switch", "-q", "main"]);
        s.commit("a.txt", "main\n", "main edit");
        let err = s.repo().cherry_pick_commits(&[&one, &two, &three]).unwrap_err().to_string();
        assert!(err.contains(&format!("{} (2 of 3) stopped on conflicts in a.txt", &two[..7])), "{err}");
        assert_eq!(s.repo().operation().map(|o| o.kind), Some(crate::OperationKind::CherryPick));
        // Taking theirs and continuing goes on to the third.
        s.repo().take(crate::Take::Theirs, &["a.txt"]).unwrap();
        s.repo().continue_operation(None).unwrap();
        assert_eq!(s.read("a.txt"), "topic\n");
        assert_eq!(s.read("c.txt"), "c\n");
        assert_eq!(s.repo().operation(), None);
    }

    #[test]
    fn cherry_picking_a_merge_uses_its_first_parent() {
        let s = Scratch::new("pick-merge");
        s.commit("a.txt", "a\n", "base");
        s.git(&["switch", "-q", "-c", "side"]);
        s.commit("s.txt", "s\n", "side");
        s.git(&["switch", "-q", "main"]);
        s.commit("m.txt", "m\n", "main");
        s.git(&["merge", "-q", "--no-ff", "--no-edit", "side"]);
        let merge = s.git(&["rev-parse", "HEAD"]);
        s.git(&["switch", "-q", "-c", "elsewhere", "HEAD~2"]);
        s.repo().cherry_pick(&merge).unwrap();
        assert_eq!(s.read("s.txt"), "s\n", "brings in what the merge brought to main");
    }

    #[test]
    fn resets_soft_mixed_and_hard() {
        let s = Scratch::new("reset");
        let first = s.commit("a.txt", "1\n", "first");
        let second = s.commit("a.txt", "2\n", "second");
        let repo = s.repo();

        repo.reset_to(&first, ResetMode::Soft).unwrap();
        assert_eq!(s.git(&["rev-parse", "HEAD"]), first);
        assert_eq!(repo.status().unwrap().staged.len(), 1, "the change stays staged");

        s.git(&["reset", "-q", "--hard", &second]);
        repo.reset_to(&first, ResetMode::Mixed).unwrap();
        let st = repo.status().unwrap();
        assert!(st.staged.is_empty() && st.unstaged.len() == 1, "unstaged");

        repo.reset_to(&first, ResetMode::Hard).unwrap();
        assert!(repo.status().unwrap().is_clean());
        assert_eq!(s.read("a.txt"), "1\n");
        assert_eq!(repo.head_branch().unwrap().as_deref(), Some("main"), "the branch moved, not HEAD alone");
    }

    #[test]
    fn reads_a_commits_whole_message() {
        let s = Scratch::new("message");
        s.write("a.txt", "1\n");
        s.git(&["add", "-A"]);
        s.git(&["commit", "-q", "-m", "Subject", "-m", "Body line."]);
        let id = s.git(&["rev-parse", "HEAD"]);
        assert_eq!(s.repo().commit_message(&id).unwrap(), "Subject\n\nBody line.");
    }
}
