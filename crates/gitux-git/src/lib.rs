//! Git access for gitux, kept free of any UI so it can be tested on its own.
//!
//! Reads go through gix. What the views need is copied out into plain structs, so the UI
//! never holds a gix handle.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{} is not inside a git repository: {reason}", path.display())]
    NotARepo { path: PathBuf, reason: String },
    #[error("reading the repository: {0}")]
    Read(String),
}

fn read_err(e: impl std::fmt::Display) -> Error {
    Error::Read(e.to_string())
}

/// A local branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Branch {
    /// The short name, such as `main` or `feature/x`.
    pub name: String,
    /// Whether HEAD points at this branch.
    pub is_head: bool,
}

/// One commit as a history list shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitSummary {
    /// The full hex object id.
    pub id: String,
    /// The first line of the message.
    pub summary: String,
    pub author: String,
    /// Author time, in seconds since the Unix epoch.
    pub time: i64,
}

impl CommitSummary {
    /// The id abbreviated to 7 characters.
    pub fn short_id(&self) -> &str {
        &self.id[..self.id.len().min(7)]
    }
}

/// A repository on disk, found from any path inside its working tree.
pub struct Repo {
    repo: gix::Repository,
}

impl Repo {
    /// Finds the repository that contains `path`, walking up its parents.
    pub fn discover(path: &Path) -> Result<Self, Error> {
        let repo = gix::discover(path).map_err(|e| Error::NotARepo {
            path: path.to_path_buf(),
            reason: e.to_string(),
        })?;
        Ok(Repo { repo })
    }

    /// The working tree, or the git directory for a bare repository.
    pub fn root(&self) -> &Path {
        self.repo.workdir().unwrap_or_else(|| self.repo.git_dir())
    }

    /// The directory name, as a sidebar shows it.
    pub fn name(&self) -> String {
        let root = self.root();
        root.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| root.display().to_string())
    }

    /// The branch HEAD points at, or `None` when HEAD is detached.
    pub fn head_branch(&self) -> Result<Option<String>, Error> {
        Ok(self.repo.head_name().map_err(read_err)?.map(|n| n.shorten().to_string()))
    }

    /// Local branches, sorted by name.
    pub fn branches(&self) -> Result<Vec<Branch>, Error> {
        let head = self.head_branch()?;
        let refs = self.repo.references().map_err(read_err)?;
        let mut branches = Vec::new();
        for r in refs.local_branches().map_err(read_err)? {
            let r = r.map_err(read_err)?;
            let name = r.name().shorten().to_string();
            let is_head = head.as_deref() == Some(name.as_str());
            branches.push(Branch { name, is_head });
        }
        branches.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(branches)
    }

    /// Up to `limit` commits reachable from HEAD, newest first. Empty for a repository with no
    /// commits yet.
    pub fn log(&self, limit: usize) -> Result<Vec<CommitSummary>, Error> {
        let Some(head) = self.repo.head_id().ok() else { return Ok(Vec::new()) };
        let walk = head
            .ancestors()
            .sorting(gix::revision::walk::Sorting::ByCommitTime(Default::default()))
            .all()
            .map_err(read_err)?;
        let mut commits = Vec::new();
        for info in walk.take(limit) {
            let info = info.map_err(read_err)?;
            let commit = info.object().map_err(read_err)?;
            let message = commit.message().map_err(read_err)?;
            let author = commit.author().map_err(read_err)?;
            commits.push(CommitSummary {
                id: info.id.to_string(),
                summary: message.summary().to_string(),
                author: author.name.to_string(),
                time: author.time().map_err(read_err)?.seconds,
            });
        }
        Ok(commits)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::process::Command;

    /// A throwaway repository built with the git CLI, removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gitux-test-{name}-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            std::fs::create_dir_all(&dir).unwrap();
            let s = Scratch(dir);
            s.git(&["init", "-q", "-b", "main"]);
            s
        }

        fn git(&self, args: &[&str]) {
            let ok = Command::new("git")
                .args(["-c", "user.name=Tester", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"])
                .args(args)
                .current_dir(&self.0)
                .status()
                .unwrap()
                .success();
            assert!(ok, "git {args:?} failed");
        }

        fn commit(&self, msg: &str) {
            self.git(&["commit", "-q", "--allow-empty", "-m", msg]);
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    #[test]
    fn discovers_the_repo_from_a_subdirectory() {
        let s = Scratch::new("discover");
        let sub = s.0.join("a/b");
        std::fs::create_dir_all(&sub).unwrap();
        let repo = Repo::discover(&sub).unwrap();
        assert_eq!(repo.root().canonicalize().unwrap(), s.0.canonicalize().unwrap());
    }

    #[test]
    fn an_empty_repo_has_no_log_or_branches() {
        let s = Scratch::new("empty");
        let repo = Repo::discover(&s.0).unwrap();
        assert_eq!(repo.head_branch().unwrap().as_deref(), Some("main"));
        assert!(repo.log(10).unwrap().is_empty());
        assert!(repo.branches().unwrap().is_empty());
    }

    #[test]
    fn lists_branches_and_history_newest_first() {
        let s = Scratch::new("history");
        s.commit("first");
        s.commit("second\n\nbody text");
        s.git(&["branch", "feature/x"]);

        let repo = Repo::discover(&s.0).unwrap();
        let log = repo.log(10).unwrap();
        let summaries: Vec<_> = log.iter().map(|c| c.summary.as_str()).collect();
        assert_eq!(summaries, ["second", "first"]);
        assert_eq!(log[0].author, "Tester");
        assert_eq!(log[0].short_id().len(), 7);
        assert_eq!(repo.log(1).unwrap().len(), 1);

        let branches = repo.branches().unwrap();
        assert_eq!(
            branches,
            [
                Branch { name: "feature/x".into(), is_head: false },
                Branch { name: "main".into(), is_head: true },
            ]
        );
    }
}
