//! Interactive rebase, as Fork's dialog does it: list the commits after a base, let the user
//! choose an action for each and reorder them, then run `git rebase -i` with that plan.
//!
//! `git rebase -i` runs without a terminal: `GIT_SEQUENCE_EDITOR` copies the todo gitux wrote
//! over the one git offers, and `GIT_EDITOR=true` accepts the combined message of a squash as
//! git drafts it. A reworded commit is picked as is and followed by an `exec` line that amends
//! its message from a file, so no editor has to know which commit it is looking at, and a
//! rebase that stops on a conflict before the `exec` still rewords once it is continued.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::{Error, Repo};

/// What to do with one commit, as a line of a rebase todo says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TodoAction {
    /// Keep the commit as it is.
    #[default]
    Pick,
    /// Keep the commit with a new message.
    Reword,
    /// Keep the commit and stop after it, so it can be amended.
    Edit,
    /// Meld into the commit before, joining the two messages.
    Squash,
    /// Meld into the commit before, keeping only that commit's message.
    Fixup,
    /// Leave the commit out.
    Drop,
}

impl TodoAction {
    pub const ALL: [TodoAction; 6] =
        [TodoAction::Pick, TodoAction::Reword, TodoAction::Edit, TodoAction::Squash, TodoAction::Fixup, TodoAction::Drop];

    /// The todo command, which is also the name the dialog shows.
    pub fn name(self) -> &'static str {
        match self {
            TodoAction::Pick => "pick",
            TodoAction::Reword => "reword",
            TodoAction::Edit => "edit",
            TodoAction::Squash => "squash",
            TodoAction::Fixup => "fixup",
            TodoAction::Drop => "drop",
        }
    }

    pub fn from_name(name: &str) -> Option<TodoAction> {
        TodoAction::ALL.into_iter().find(|a| a.name() == name)
    }

    /// Whether the commit melds into the one before it.
    pub fn melds(self) -> bool {
        matches!(self, TodoAction::Squash | TodoAction::Fixup)
    }
}

/// One commit of an interactive rebase and what to do with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoItem {
    pub action: TodoAction,
    /// The full hex id.
    pub id: String,
    /// The first line of its message.
    pub summary: String,
    /// Its full message; for [`TodoAction::Reword`], the message it gets.
    pub message: String,
}

impl TodoItem {
    /// The id abbreviated to 7 characters.
    pub fn short_id(&self) -> &str {
        &self.id[..self.id.len().min(7)]
    }
}

/// How a rebase that ran without failing ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RebaseEnd {
    /// Every line ran; the branch now holds the rewritten commits.
    Done,
    /// It stopped part way, at an `edit` or on a conflict, and is still in progress; holds
    /// what git said.
    Stopped(String),
}

/// Why a plan can't run: the first melding commit has nothing before it to meld into.
pub fn validate(items: &[TodoItem]) -> Result<(), String> {
    match items.iter().find(|i| i.action != TodoAction::Drop) {
        Some(first) if first.action.melds() => Err(format!(
            "{} {} has no earlier commit to {} into.",
            first.short_id(),
            first.summary,
            first.action.name()
        )),
        None if !items.is_empty() => Err("Every commit is dropped; nothing would be left.".into()),
        _ => Ok(()),
    }
}

/// Quotes `s` for a POSIX shell.
fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

impl Repo {
    /// The commits after `base` up to HEAD, oldest first as a todo lists them, each picked.
    /// Fails when `base` isn't an ancestor of HEAD or a merge lies in between.
    pub fn rebase_todo(&self, base: &str) -> Result<Vec<TodoItem>, Error> {
        let git = |args: &[&str]| crate::worktree::run_git(self.root(), args, None);
        if git(&["merge-base", "--is-ancestor", base, "HEAD"]).is_err() {
            return Err(Error::Git(format!("{} is not an ancestor of HEAD.", &base[..base.len().min(7)])));
        }
        let range = format!("{base}..HEAD");
        let out = git(&["log", "--reverse", "-z", "--format=%H%x00%P%x00%B", &range])?;
        let text = String::from_utf8_lossy(&out);
        let mut fields = text.split('\0');
        let mut items = Vec::new();
        while let Some(id) = fields.next() {
            let id = id.trim_start_matches('\n');
            if id.is_empty() {
                break;
            }
            let parents = fields.next().unwrap_or_default();
            let message = fields.next().unwrap_or_default().trim_end().to_string();
            if parents.split_whitespace().count() > 1 {
                return Err(Error::Git(format!(
                    "{} is a merge; interactive rebase only rewrites a straight line of commits.",
                    &id[..id.len().min(7)]
                )));
            }
            items.push(TodoItem {
                action: TodoAction::Pick,
                id: id.to_string(),
                summary: message.lines().next().unwrap_or_default().to_string(),
                message,
            });
        }
        Ok(items)
    }

    /// Where gitux keeps the todo and reworded messages while a rebase runs.
    fn rebase_scratch(&self) -> PathBuf {
        self.repo.git_dir().join("gitux-rebase")
    }

    /// Rewrites the commits after `base` as `items` say, oldest first. Stops part way at an
    /// `edit` or a conflict, leaving the repository mid-rebase for `git rebase --continue`.
    pub fn run_interactive_rebase(&self, base: &str, items: &[TodoItem]) -> Result<RebaseEnd, Error> {
        validate(items).map_err(Error::Git)?;
        if self.rebase_in_progress() {
            return Err(Error::Git("A rebase is already in progress.".into()));
        }
        let dir = self.rebase_scratch();
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).map_err(|e| Error::Git(format!("writing the rebase plan: {e}")))?;
        let write = |name: &str, body: &str| -> Result<PathBuf, Error> {
            let path = dir.join(name);
            std::fs::write(&path, body).map_err(|e| Error::Git(format!("writing the rebase plan: {e}")))?;
            Ok(path)
        };

        let mut todo = String::new();
        for (n, item) in items.iter().enumerate() {
            let summary = item.summary.replace('\n', " ");
            match item.action {
                TodoAction::Reword => {
                    let file = write(&format!("message-{n}"), &item.message)?;
                    todo.push_str(&format!("pick {} {summary}\n", item.id));
                    let file = quote(&file.to_string_lossy());
                    todo.push_str(&format!("exec git commit --amend --allow-empty --quiet --no-verify -F {file}\n"));
                }
                action => todo.push_str(&format!("{} {} {summary}\n", action.name(), item.id)),
            }
        }
        let todo = write("todo", &todo)?;

        let out = Command::new("git")
            .arg("-C")
            .arg(self.root())
            .args(["-c", "rebase.abbreviateCommands=false", "-c", "rebase.missingCommitsCheck=ignore"])
            .args(["rebase", "--interactive", "--no-autosquash", "--no-autostash", base])
            .env("GIT_SEQUENCE_EDITOR", format!("cp {}", quote(&todo.to_string_lossy())))
            .env("GIT_EDITOR", "true")
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| Error::Git(format!("running git: {e}")))?;
        let said = |out: &std::process::Output| {
            let mut s = String::from_utf8_lossy(&out.stderr).trim().to_string();
            if s.is_empty() {
                s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            }
            s
        };
        if self.rebase_in_progress() {
            return Ok(RebaseEnd::Stopped(said(&out)));
        }
        std::fs::remove_dir_all(&dir).ok();
        if out.status.success() {
            Ok(RebaseEnd::Done)
        } else {
            let msg = said(&out);
            Err(Error::Git(if msg.is_empty() { "git rebase failed".into() } else { msg }))
        }
    }

    /// Whether a rebase has stopped part way and waits to be continued or aborted.
    pub fn rebase_in_progress(&self) -> bool {
        let git_dir: &Path = self.repo.git_dir();
        git_dir.join("rebase-merge").exists() || git_dir.join("rebase-apply").exists()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    /// A scratch repository with commits `base`, then `c1`..`cN`, each adding its own file.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str, commits: usize) -> Self {
            let dir = std::env::temp_dir().join(format!("gitux-rebase-{name}-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            std::fs::create_dir_all(&dir).unwrap();
            let s = Scratch(dir);
            s.git(&["init", "-q", "-b", "main"]);
            for (k, v) in [("user.name", "Tester"), ("user.email", "t@example.com"), ("commit.gpgsign", "false")] {
                s.git(&["config", k, v]);
            }
            s.commit_file("base.txt", "base\n", "base");
            for n in 1..=commits {
                s.commit_file(&format!("c{n}.txt"), &format!("{n}\n"), &format!("c{n}\n\nbody of c{n}"));
            }
            s
        }

        fn git(&self, args: &[&str]) -> String {
            let out = std::process::Command::new("git").args(args).current_dir(&self.0).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        }

        fn commit_file(&self, path: &str, body: &str, msg: &str) {
            std::fs::write(self.0.join(path), body).unwrap();
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "-m", msg]);
        }

        fn repo(&self) -> Repo {
            Repo::discover(&self.0).unwrap()
        }

        fn base(&self) -> String {
            self.git(&["rev-list", "--max-parents=0", "HEAD"])
        }

        /// Subjects from the base's child to HEAD, oldest first.
        fn subjects(&self) -> Vec<String> {
            let out = self.git(&["log", "--reverse", "--format=%s", "HEAD"]);
            out.lines().skip(1).map(str::to_string).collect()
        }

        fn files(&self) -> Vec<String> {
            let out = self.git(&["ls-tree", "--name-only", "HEAD"]);
            out.lines().map(str::to_string).collect()
        }
    }

    impl std::ops::Drop for Scratch {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    fn with(mut items: Vec<TodoItem>, actions: &[TodoAction]) -> Vec<TodoItem> {
        for (i, a) in items.iter_mut().zip(actions) {
            i.action = *a;
        }
        items
    }

    use TodoAction::*;

    #[test]
    fn the_todo_lists_commits_after_the_base_oldest_first() {
        let s = Scratch::new("todo", 3);
        let items = s.repo().rebase_todo(&s.base()).unwrap();
        let subjects: Vec<_> = items.iter().map(|i| i.summary.as_str()).collect();
        assert_eq!(subjects, ["c1", "c2", "c3"]);
        assert!(items.iter().all(|i| i.action == Pick));
        assert_eq!(items[0].message, "c1\n\nbody of c1");
        let head = s.git(&["rev-parse", "HEAD"]);
        assert!(s.repo().rebase_todo(&head).unwrap().is_empty());
    }

    #[test]
    fn the_todo_refuses_a_base_off_the_branch_and_merges() {
        let s = Scratch::new("refuse", 1);
        s.git(&["switch", "-q", "-c", "side", "HEAD~1"]);
        s.commit_file("side.txt", "side\n", "side");
        let side = s.git(&["rev-parse", "HEAD"]);
        s.git(&["switch", "-q", "main"]);
        assert!(s.repo().rebase_todo(&side).is_err(), "not an ancestor");
        s.git(&["merge", "-q", "--no-edit", "side"]);
        let err = s.repo().rebase_todo(&s.base()).unwrap_err().to_string();
        assert!(err.contains("merge"), "{err}");
    }

    #[test]
    fn reorders_commits() {
        let s = Scratch::new("reorder", 3);
        let mut items = s.repo().rebase_todo(&s.base()).unwrap();
        items.reverse();
        assert_eq!(s.repo().run_interactive_rebase(&s.base(), &items).unwrap(), RebaseEnd::Done);
        assert_eq!(s.subjects(), ["c3", "c2", "c1"]);
        assert!(!s.repo().rebase_in_progress());
        assert!(!s.repo().rebase_scratch().exists(), "the plan is cleaned up");
    }

    #[test]
    fn squash_joins_messages_and_fixup_keeps_the_first() {
        let s = Scratch::new("squash", 4);
        let items = with(s.repo().rebase_todo(&s.base()).unwrap(), &[Pick, Squash, Pick, Fixup]);
        assert_eq!(s.repo().run_interactive_rebase(&s.base(), &items).unwrap(), RebaseEnd::Done);
        assert_eq!(s.subjects(), ["c1", "c3"]);
        let squashed = s.git(&["log", "-1", "--format=%B", "HEAD~1"]);
        assert!(squashed.contains("body of c1") && squashed.contains("body of c2"), "{squashed}");
        assert!(!squashed.contains('#'), "comment lines are stripped: {squashed}");
        assert_eq!(s.git(&["log", "-1", "--format=%B", "HEAD"]), "c3\n\nbody of c3");
        assert_eq!(s.files(), ["base.txt", "c1.txt", "c2.txt", "c3.txt", "c4.txt"]);
    }

    #[test]
    fn drop_leaves_a_commit_out() {
        let s = Scratch::new("drop", 3);
        let items = with(s.repo().rebase_todo(&s.base()).unwrap(), &[Pick, Drop, Pick]);
        s.repo().run_interactive_rebase(&s.base(), &items).unwrap();
        assert_eq!(s.subjects(), ["c1", "c3"]);
        assert_eq!(s.files(), ["base.txt", "c1.txt", "c3.txt"]);
    }

    #[test]
    fn reword_sets_new_messages_even_with_quotes_and_before_a_squash() {
        let s = Scratch::new("reword", 3);
        let mut items = with(s.repo().rebase_todo(&s.base()).unwrap(), &[Reword, Squash, Reword]);
        items[0].message = "First, it's \"new\"\n\nwith $HOME and `ticks`".into();
        items[2].message = "Third".into();
        s.repo().run_interactive_rebase(&s.base(), &items).unwrap();
        assert_eq!(s.subjects(), ["First, it's \"new\"", "Third"]);
        let first = s.git(&["log", "-1", "--format=%B", "HEAD~1"]);
        assert!(first.starts_with("First, it's \"new\"\n\nwith $HOME and `ticks`"), "{first}");
        assert!(first.contains("body of c2"), "the squashed message follows: {first}");
        assert_eq!(s.git(&["log", "-1", "--format=%an", "HEAD"]), "Tester", "authorship is kept");
    }

    #[test]
    fn edit_stops_mid_rebase() {
        let s = Scratch::new("edit", 2);
        let items = with(s.repo().rebase_todo(&s.base()).unwrap(), &[Edit, Pick]);
        let end = s.repo().run_interactive_rebase(&s.base(), &items).unwrap();
        assert!(matches!(end, RebaseEnd::Stopped(_)), "{end:?}");
        assert!(s.repo().rebase_in_progress());
        s.git(&["rebase", "--continue"]);
        assert_eq!(s.subjects(), ["c1", "c2"]);
    }

    #[test]
    fn a_conflict_stops_and_a_reword_still_lands_after_continuing() {
        let s = Scratch::new("conflict", 0);
        s.commit_file("f.txt", "one\n", "one");
        s.commit_file("f.txt", "two\n", "two");
        let mut items = s.repo().rebase_todo(&s.base()).unwrap();
        items.reverse();
        items[0].action = Reword;
        items[0].message = "two, reworded".into();
        let end = s.repo().run_interactive_rebase(&s.base(), &items).unwrap();
        assert!(matches!(end, RebaseEnd::Stopped(_)), "{end:?}");
        std::fs::write(s.0.join("f.txt"), "two\n").unwrap();
        s.git(&["add", "f.txt"]);
        let out = std::process::Command::new("git")
            .args(["rebase", "--continue"])
            .env("GIT_EDITOR", "true")
            .current_dir(&s.0)
            .output()
            .unwrap();
        // The next pick conflicts too; take its side and carry on.
        if s.repo().rebase_in_progress() {
            assert!(!out.status.success());
            std::fs::write(s.0.join("f.txt"), "one\n").unwrap();
            s.git(&["add", "f.txt"]);
            let ok = std::process::Command::new("git")
                .args(["rebase", "--continue"])
                .env("GIT_EDITOR", "true")
                .current_dir(&s.0)
                .output()
                .unwrap();
            assert!(ok.status.success());
        }
        assert_eq!(s.subjects(), ["two, reworded", "one"]);
    }

    #[test]
    fn a_plan_that_melds_into_nothing_is_refused() {
        let s = Scratch::new("validate", 2);
        let items = with(s.repo().rebase_todo(&s.base()).unwrap(), &[Drop, Fixup]);
        assert!(validate(&items).is_err());
        assert!(s.repo().run_interactive_rebase(&s.base(), &items).is_err());
        assert_eq!(s.subjects(), ["c1", "c2"], "nothing ran");
        assert!(validate(&with(items.clone(), &[Pick, Fixup])).is_ok());
        assert!(validate(&with(items, &[Drop, Drop])).is_err());
    }

    #[test]
    fn a_dirty_working_tree_fails_without_starting() {
        let s = Scratch::new("dirty", 2);
        std::fs::write(s.0.join("c1.txt"), "edited\n").unwrap();
        let items = s.repo().rebase_todo(&s.base()).unwrap();
        assert!(s.repo().run_interactive_rebase(&s.base(), &items).is_err());
        assert!(!s.repo().rebase_in_progress());
    }
}
