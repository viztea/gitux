//! Quick history edits from the commit menu: give a commit a new message, squash a run of
//! commits into one, or drop commits.
//!
//! Rewording and squashing never change a file, only which commits hold the trees, so they are
//! rebuilt with `git commit-tree` on top of each other and the branch moved with
//! `git update-ref`: nothing is checked out, local changes stay put, and nothing can conflict.
//! Dropping changes what later commits apply onto, so it runs a real rebase.

use std::io::Write;
use std::process::Stdio;

use crate::rebase::{RebaseEnd, TodoAction};
use crate::{Error, Repo};

/// One commit on the line being rewritten.
#[derive(Debug, Clone)]
struct Line {
    id: String,
    parent: Option<String>,
}

/// Who wrote a commit and when, as `git commit-tree` reads them from the environment.
struct Author {
    name: String,
    email: String,
    date: String,
}

fn short(id: &str) -> &str {
    &id[..id.len().min(7)]
}

impl Repo {
    fn rw_git(&self, args: &[&str]) -> Result<String, Error> {
        crate::worktree::run_git(self.root(), args, None).map(|o| String::from_utf8_lossy(&o).into_owned())
    }

    /// The commits from `oldest` up to HEAD, oldest first. Fails unless they're a straight line
    /// on HEAD: `oldest` an ancestor of HEAD and no merge from there on.
    fn line_from(&self, oldest: &str) -> Result<Vec<Line>, Error> {
        if self.rw_git(&["merge-base", "--is-ancestor", oldest, "HEAD"]).is_err() {
            return Err(Error::Git(format!("{} isn't on the current branch.", short(oldest))));
        }
        let parent = self.rw_git(&["rev-parse", "--verify", "--quiet", &format!("{oldest}^")]).ok().map(|p| p.trim().to_string());
        let range = match &parent {
            Some(p) => format!("{p}..HEAD"),
            None => "HEAD".to_string(),
        };
        // From the root there's no bottom to trace a path from; the chain check below still
        // holds the line straight.
        let mut args = vec!["rev-list", "--reverse", "--parents"];
        if parent.is_some() {
            args.push("--ancestry-path");
        }
        args.push(&range);
        let out = self.rw_git(&args)?;
        let mut line = Vec::new();
        for l in out.lines() {
            let mut ids = l.split_whitespace();
            let Some(id) = ids.next() else { continue };
            let parents: Vec<&str> = ids.collect();
            if parents.len() > 1 {
                return Err(Error::Git(format!("{} is a merge; only a straight line of commits can be rewritten.", short(id))));
            }
            line.push(Line { id: id.to_string(), parent: parents.first().map(|p| p.to_string()) });
        }
        // A straight line: each commit's parent is the one before it.
        let chained = line.windows(2).all(|w| w[1].parent.as_deref() == Some(w[0].id.as_str()));
        if line.first().map(|l| l.id.as_str()) != Some(oldest) || !chained {
            return Err(Error::Git(format!("The commits after {} aren't a straight line.", short(oldest))));
        }
        Ok(line)
    }

    fn author_of(&self, id: &str) -> Result<Author, Error> {
        let out = self.rw_git(&["show", "-s", "--date=raw", "--format=%an%x00%ae%x00%ad", id])?;
        let mut f = out.trim_end_matches('\n').split('\0');
        let mut next = || f.next().unwrap_or_default().to_string();
        Ok(Author { name: next(), email: next(), date: next() })
    }

    /// A commit's whole message, as written.
    pub fn full_message(&self, id: &str) -> Result<String, Error> {
        self.rw_git(&["show", "-s", "--format=%B", id]).map(|m| m.trim_end().to_string())
    }

    /// A new commit of `tree` on `parent`, written by `author`, saying `message`.
    fn commit_tree(&self, tree: &str, parent: Option<&str>, author: &Author, message: &str) -> Result<String, Error> {
        let mut cmd = crate::config::git_command();
        cmd.arg("-C").arg(self.root()).args(["commit-tree", tree]);
        if let Some(p) = parent {
            cmd.args(["-p", p]);
        }
        let mut child = cmd
            .args(["-F", "-"])
            .env("GIT_AUTHOR_NAME", &author.name)
            .env("GIT_AUTHOR_EMAIL", &author.email)
            .env("GIT_AUTHOR_DATE", &author.date)
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| Error::Git(format!("running git: {e}")))?;
        if let Some(mut pipe) = child.stdin.take() {
            let mut body = message.trim_end().to_string();
            body.push('\n');
            pipe.write_all(body.as_bytes()).map_err(|e| Error::Git(format!("writing to git: {e}")))?;
        }
        let out = child.wait_with_output().map_err(|e| Error::Git(format!("running git: {e}")))?;
        if !out.status.success() {
            return Err(Error::Git(String::from_utf8_lossy(&out.stderr).trim().to_string()));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    /// Replaces the first `count` commits of the line from `oldest` with one commit holding the
    /// newest one's files and `message`, credited to the oldest one's author, then lays every
    /// later commit back on top, files and message unchanged, and moves the branch.
    fn replace_run(&self, oldest: &str, count: usize, message: &str, what: &str) -> Result<(), Error> {
        if message.trim().is_empty() {
            return Err(Error::Git("The message is empty.".into()));
        }
        let line = self.line_from(oldest)?;
        if count == 0 || count > line.len() {
            return Err(Error::Git("Those commits aren't on the current branch.".into()));
        }
        let old_head = &line[line.len() - 1].id;
        let tree = |id: &str| self.rw_git(&["rev-parse", &format!("{id}^{{tree}}")]).map(|t| t.trim().to_string());
        let mut head = self.commit_tree(&tree(&line[count - 1].id)?, line[0].parent.as_deref(), &self.author_of(oldest)?, message)?;
        for c in &line[count..] {
            head = self.commit_tree(&tree(&c.id)?, Some(&head), &self.author_of(&c.id)?, &self.full_message(&c.id)?)?;
        }
        self.rw_git(&["update-ref", "-m", &format!("gitux: {what}"), "HEAD", &head, old_head])?;
        Ok(())
    }

    /// Gives commit `id`, on the current branch, a new message. Later commits are rewritten on
    /// top of it; no file changes and local changes are left alone.
    pub fn reword_commit(&self, id: &str, message: &str) -> Result<(), Error> {
        self.replace_run(id, 1, message, &format!("reword {}", short(id)))
    }

    /// Melds `ids`, consecutive commits on the current branch given oldest first, into one
    /// commit with `message`.
    pub fn squash_commits(&self, ids: &[&str], message: &str) -> Result<(), Error> {
        let Some(oldest) = ids.first() else { return Ok(()) };
        if ids.len() < 2 {
            return Err(Error::Git("Squashing takes at least two commits.".into()));
        }
        let line = self.line_from(oldest)?;
        let run: Vec<&str> = line.iter().take(ids.len()).map(|l| l.id.as_str()).collect();
        if run != ids {
            return Err(Error::Git("Only commits next to each other on the current branch can be squashed.".into()));
        }
        self.replace_run(oldest, ids.len(), message, &format!("squash {} commits", ids.len()))
    }

    /// The message a squash of `ids` (oldest first) starts from: each one's, oldest first.
    pub fn squash_message(&self, ids: &[&str]) -> Result<String, Error> {
        let messages: Result<Vec<String>, Error> = ids.iter().map(|id| self.full_message(id)).collect();
        Ok(messages?.join("\n\n"))
    }

    /// Takes commits `ids` out of the current branch with a rebase. Stops on a conflict, as
    /// any rebase does, for the merge view.
    pub fn drop_commits(&self, ids: &[&str]) -> Result<RebaseEnd, Error> {
        let oldest = ids
            .iter()
            .filter_map(|id| self.line_from(id).ok().map(|l| (l.len(), *id)))
            .max_by_key(|(n, _)| *n)
            .map(|(_, id)| id)
            .ok_or_else(|| Error::Git("Those commits aren't on the current branch.".into()))?;
        let base = self
            .rw_git(&["rev-parse", "--verify", "--quiet", &format!("{oldest}^")])
            .map_err(|_| Error::Git("The first commit has nothing before it; it can't be dropped.".into()))?;
        let base = base.trim();
        let mut items = self.rebase_todo(base)?;
        for item in items.iter_mut() {
            if ids.contains(&item.id.as_str()) {
                item.action = TodoAction::Drop;
            }
        }
        if items.iter().filter(|i| i.action == TodoAction::Drop).count() != ids.len() {
            return Err(Error::Git("Those commits aren't all on the current branch.".into()));
        }
        if items.iter().all(|i| i.action == TodoAction::Drop) {
            // Nothing left to replay: the branch simply moves back.
            if !self.status()?.is_clean() {
                return Err(Error::Git("Commit or stash your local changes before dropping commits.".into()));
            }
            self.rw_git(&["reset", "--hard", "-q", base]).map(|_| ())?;
            return Ok(RebaseEnd::Done);
        }
        self.run_interactive_rebase(base, &items)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Scratch {
            let dir = std::env::temp_dir().join(format!("gitux-rewrite-{name}-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            std::fs::create_dir_all(&dir).unwrap();
            let s = Scratch(dir);
            s.git(&["init", "-q", "-b", "main"]);
            s
        }
        fn git(&self, args: &[&str]) -> String {
            let out = Command::new("git")
                .args(["-c", "user.name=Tester", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"])
                .args(args)
                .current_dir(&self.0)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        }
        fn commit(&self, file: &str, body: &str, message: &str) -> String {
            std::fs::write(self.0.join(file), body).unwrap();
            self.git(&["add", "-A"]);
            self.git(&["commit", "-qm", message]);
            self.git(&["rev-parse", "HEAD"])
        }
        fn repo(&self) -> Repo {
            // The identity commit-tree uses for the committer.
            self.git(&["config", "user.name", "Tester"]);
            self.git(&["config", "user.email", "t@example.com"]);
            Repo::discover(&self.0).unwrap()
        }
        fn subjects(&self) -> Vec<String> {
            self.git(&["log", "--format=%s"]).lines().map(String::from).collect()
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    #[test]
    fn rewording_an_older_commit_keeps_files_later_commits_and_local_changes() {
        let s = Scratch::new("reword");
        s.commit("a", "1", "one");
        let two = s.commit("b", "2", "two");
        s.commit("c", "3", "three");
        std::fs::write(s.path().join("a"), "local edit").unwrap();
        let repo = s.repo();
        repo.reword_commit(&two, "Two, better\n\nWith a body.").unwrap();
        assert_eq!(s.subjects(), ["three", "Two, better", "one"]);
        assert_eq!(s.git(&["show", "-s", "--format=%b", "HEAD~1"]), "With a body.");
        assert_eq!(s.git(&["ls-tree", "--name-only", "HEAD"]).lines().count(), 3);
        assert_eq!(std::fs::read_to_string(s.path().join("a")).unwrap(), "local edit");
        assert_eq!(s.git(&["show", "-s", "--format=%an", "HEAD~1"]), "Tester");
    }

    #[test]
    fn rewording_the_root_and_head_work() {
        let s = Scratch::new("reword-ends");
        let one = s.commit("a", "1", "one");
        let repo = s.repo();
        repo.reword_commit(&one, "first").unwrap();
        assert_eq!(s.subjects(), ["first"]);
        let head = s.commit("b", "2", "two");
        repo.reword_commit(&head, "second").unwrap();
        assert_eq!(s.subjects(), ["second", "first"]);
    }

    #[test]
    fn squashing_melds_consecutive_commits_and_refuses_gaps() {
        let s = Scratch::new("squash");
        s.commit("a", "1", "one");
        let two = s.commit("b", "2", "two");
        let three = s.commit("c", "3", "three");
        let four = s.commit("d", "4", "four");
        let repo = s.repo();
        assert!(repo.squash_commits(&[&two, &four], "x").is_err(), "not next to each other");
        let message = repo.squash_message(&[&two, &three]).unwrap();
        assert_eq!(message, "two\n\nthree");
        repo.squash_commits(&[&two, &three], &message).unwrap();
        assert_eq!(s.subjects(), ["four", "two", "one"]);
        assert_eq!(s.git(&["show", "--name-only", "--format=", "HEAD~1"]), "b\nc");
    }

    #[test]
    fn dropping_takes_commits_out_and_a_commit_off_another_branch_is_refused() {
        let s = Scratch::new("drop");
        s.commit("a", "1", "one");
        let two = s.commit("b", "2", "two");
        s.commit("c", "3", "three");
        s.git(&["switch", "-q", "-c", "side", "HEAD~2"]);
        let side = s.commit("z", "z", "side");
        s.git(&["switch", "-q", "main"]);
        let repo = s.repo();
        assert!(repo.reword_commit(&side, "x").is_err());
        assert_eq!(repo.drop_commits(&[&two]).unwrap(), RebaseEnd::Done);
        assert_eq!(s.subjects(), ["three", "one"]);
        assert!(!s.path().join("b").exists());
        assert_eq!(repo.drop_commits(&[&s.git(&["rev-parse", "HEAD"])]).unwrap(), RebaseEnd::Done);
        assert_eq!(s.subjects(), ["one"]);
    }
}
