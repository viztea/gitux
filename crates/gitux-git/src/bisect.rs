//! Bisect: finding the commit that broke something by marking commits good or bad while git
//! halves the range between them.
//!
//! Marking a commit when no bisect is running starts one. Once there is a bad commit and a
//! good one, git checks out the commit halfway between and waits for it to be marked; when one
//! commit is left, [`Bisect::first_bad`] names it. [`Repo::bisect_reset`] ends the bisect and
//! goes back to where it started.

use crate::worktree::run_git;
use crate::{Error, Repo};

/// How a commit is marked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mark {
    /// The problem isn't there yet (git's `good`, or `old`).
    Good,
    /// The problem is there (git's `bad`, or `new`).
    Bad,
    /// It can't be tested; git picks a neighbour instead.
    Skip,
}

impl Mark {
    pub fn verb(self) -> &'static str {
        match self {
            Mark::Good => "good",
            Mark::Bad => "bad",
            Mark::Skip => "skip",
        }
    }
}

/// A bisect in progress, read from its refs and log.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Bisect {
    /// The bad commit, the newest known to have the problem.
    pub bad: Option<String>,
    /// Commits marked good.
    pub good: Vec<String>,
    /// Commits skipped.
    pub skipped: Vec<String>,
    /// Commits left to test between the good ones and the bad one, and roughly how many more
    /// steps that takes; `None` until there is a bad and a good commit.
    pub remaining: Option<(usize, usize)>,
    /// The first bad commit, once the bisect has narrowed it down to one.
    pub first_bad: Option<String>,
}

impl Bisect {
    /// How commit `id` is marked, if it is.
    pub fn mark_of(&self, id: &str) -> Option<Mark> {
        if self.bad.as_deref() == Some(id) {
            Some(Mark::Bad)
        } else if self.good.iter().any(|g| g == id) {
            Some(Mark::Good)
        } else if self.skipped.iter().any(|g| g == id) {
            Some(Mark::Skip)
        } else {
            None
        }
    }
}

impl Repo {
    fn bisect_git(&self, args: &[&str]) -> Result<String, Error> {
        let out = run_git(self.root(), args, None)?;
        Ok(String::from_utf8_lossy(&out).trim().to_string())
    }

    /// The bisect in progress, or `None` when there isn't one.
    pub fn bisect(&self) -> Option<Bisect> {
        let dir = self.repo.git_dir();
        if !dir.join("BISECT_START").exists() {
            return None;
        }
        let refs = self.bisect_git(&["for-each-ref", "--format=%(objectname) %(refname)", "refs/bisect/"]).unwrap_or_default();
        let mut b = Bisect::default();
        for line in refs.lines() {
            let Some((id, name)) = line.split_once(' ') else { continue };
            let name = name.trim_start_matches("refs/bisect/");
            if name == "bad" || name == "new" {
                b.bad = Some(id.to_string());
            } else if name.starts_with("good-") || name.starts_with("old-") {
                b.good.push(id.to_string());
            } else if name.starts_with("skip-") {
                b.skipped.push(id.to_string());
            }
        }
        let log = std::fs::read_to_string(dir.join("BISECT_LOG")).unwrap_or_default();
        b.first_bad = log.lines().rev().find_map(|l| {
            // "# first bad commit: [id] subject"; newer gits quote the term: "first 'bad' commit".
            let rest = l.strip_prefix("# first ")?;
            let rest = &rest[rest.find("commit: [")? + 9..];
            Some(rest[..rest.find(']')?].to_string())
        });
        if b.first_bad.is_none()
            && let Some(bad) = &b.bad
            && !b.good.is_empty()
        {
            let mut args = vec!["rev-list".to_string(), "--bisect-vars".to_string(), bad.clone(), "--not".to_string()];
            args.extend(b.good.iter().cloned());
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let vars = self.bisect_git(&args).unwrap_or_default();
            let var = |name: &str| {
                vars.lines().find_map(|l| l.strip_prefix(&format!("{name}="))).and_then(|v| v.trim_matches('\'').parse::<usize>().ok())
            };
            // `bisect_all` counts the commits still in play, the one checked out among them.
            if let (Some(all), Some(steps)) = (var("bisect_all"), var("bisect_steps")) {
                b.remaining = Some((all, steps));
            }
        }
        Some(b)
    }

    /// Marks commit `id` (HEAD when `None`) good, bad or skipped, starting a bisect when none is
    /// running. Returns git's word on it: what's left to test, or the first bad commit.
    pub fn bisect_mark(&self, mark: Mark, id: Option<&str>) -> Result<String, Error> {
        if self.bisect().is_none() {
            self.bisect_git(&["bisect", "start"])?;
        }
        let mut args = vec!["bisect", mark.verb()];
        args.extend(id);
        let said = self.bisect_git(&args)?;
        Ok(said.lines().next().unwrap_or_default().to_string())
    }

    /// Ends the bisect, checking out the branch or commit it started from.
    pub fn bisect_reset(&self) -> Result<(), Error> {
        self.bisect_git(&["bisect", "reset"]).map(drop)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command;

    struct Scratch(PathBuf);

    impl Scratch {
        /// Ten commits on `main`; the bug arrives in the seventh, `c7`.
        fn new(name: &str) -> (Self, Vec<String>) {
            let dir = std::env::temp_dir().join(format!("gitux-bisect-{name}-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            std::fs::create_dir_all(&dir).unwrap();
            let s = Scratch(dir);
            s.git(&["init", "-q", "-b", "main"]);
            for (k, v) in [("user.name", "Tester"), ("user.email", "t@example.com"), ("commit.gpgsign", "false")] {
                s.git(&["config", k, v]);
            }
            let mut ids = Vec::new();
            for i in 1..=10 {
                std::fs::write(s.0.join("bug.txt"), if i >= 7 { "broken\n" } else { "fine\n" }).unwrap();
                std::fs::write(s.0.join("n.txt"), format!("{i}\n")).unwrap();
                s.git(&["add", "-A"]);
                s.git(&["commit", "-q", "-m", &format!("c{i}")]);
                ids.push(s.git(&["rev-parse", "HEAD"]));
            }
            (s, ids)
        }

        fn git(&self, args: &[&str]) -> String {
            let out = Command::new("git").args(args).current_dir(&self.0).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        }

        fn broken(&self) -> bool {
            std::fs::read_to_string(self.0.join("bug.txt")).unwrap().starts_with("broken")
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    #[test]
    fn marking_finds_the_first_bad_commit_then_reset_goes_back() {
        let (s, ids) = Scratch::new("find");
        let repo = Repo::discover(&s.0).unwrap();
        assert_eq!(repo.bisect(), None);

        repo.bisect_mark(Mark::Bad, None).unwrap();
        let b = repo.bisect().expect("marking started a bisect");
        assert_eq!(b.bad.as_deref(), Some(ids[9].as_str()));
        assert_eq!(b.remaining, None, "nothing to halve without a good commit");
        assert_eq!(repo.operation().map(|o| o.kind), Some(crate::OperationKind::Bisect));

        let said = repo.bisect_mark(Mark::Good, Some(&ids[0])).unwrap();
        assert!(said.starts_with("Bisecting:"), "{said}");
        let b = repo.bisect().unwrap();
        assert_eq!(b.good, std::slice::from_ref(&ids[0]));
        assert_eq!(b.mark_of(&ids[0]), Some(Mark::Good));
        let (left, _) = b.remaining.expect("counts what's left");
        assert!(left > 1 && left < 10, "{left}");

        // Test what's checked out each step, as a person would.
        let mut steps = 0;
        let found = loop {
            steps += 1;
            assert!(steps < 10);
            let mark = if s.broken() { Mark::Bad } else { Mark::Good };
            repo.bisect_mark(mark, None).unwrap();
            if let Some(f) = repo.bisect().unwrap().first_bad {
                break f;
            }
        };
        assert_eq!(found, ids[6], "c7 brought the bug");

        repo.bisect_reset().unwrap();
        assert_eq!(repo.bisect(), None);
        assert_eq!(repo.head_branch().unwrap().as_deref(), Some("main"));
    }

    #[test]
    fn a_skipped_commit_is_remembered() {
        let (s, ids) = Scratch::new("skip");
        let repo = Repo::discover(&s.0).unwrap();
        repo.bisect_mark(Mark::Bad, Some(&ids[9])).unwrap();
        repo.bisect_mark(Mark::Good, Some(&ids[0])).unwrap();
        let head = s.git(&["rev-parse", "HEAD"]);
        repo.bisect_mark(Mark::Skip, None).unwrap();
        let b = repo.bisect().unwrap();
        assert_eq!(b.skipped, std::slice::from_ref(&head));
        assert_eq!(b.mark_of(&head), Some(Mark::Skip));
        assert_ne!(s.git(&["rev-parse", "HEAD"]), head, "git moved to a neighbour");
    }
}
