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

/// How a commit changed one file, relative to its first parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
    /// Moved from another path, maybe with edits.
    Renamed,
    /// Copied from another path, maybe with edits.
    Copied,
}

/// One file a commit touched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    /// The path it came from, for a rename or copy.
    pub from: Option<String>,
    pub kind: ChangeKind,
}

/// A person and moment, as recorded for a commit's author or committer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    pub name: String,
    pub email: String,
    /// Seconds since the Unix epoch.
    pub time: i64,
}

/// Everything the detail pane shows for one commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitDetail {
    pub id: String,
    pub parents: Vec<String>,
    pub author: Signature,
    pub committer: Signature,
    /// The whole message, trailing newline removed.
    pub message: String,
    /// Files changed against the first parent (against nothing for a root commit), by path.
    pub files: Vec<FileChange>,
}

fn signature(sig: gix::actor::SignatureRef<'_>) -> Result<Signature, Error> {
    Ok(Signature {
        name: sig.name.to_string(),
        email: sig.email.to_string(),
        time: sig.time().map_err(read_err)?.seconds,
    })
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

    /// The details of the commit with full hex id `id`.
    pub fn commit(&self, id: &str) -> Result<CommitDetail, Error> {
        use gix::object::tree::diff::ChangeDetached as C;

        let oid = gix::ObjectId::from_hex(id.as_bytes()).map_err(read_err)?;
        let commit = self.repo.find_commit(oid).map_err(read_err)?;
        let parents: Vec<gix::ObjectId> = commit.parent_ids().map(|p| p.detach()).collect();

        let tree = commit.tree().map_err(read_err)?;
        let parent_tree = match parents.first() {
            Some(p) => Some(self.repo.find_commit(*p).map_err(read_err)?.tree().map_err(read_err)?),
            None => None,
        };
        let changes = self.repo.diff_tree_to_tree(parent_tree.as_ref(), Some(&tree), None).map_err(read_err)?;

        let mut files = Vec::new();
        for change in changes {
            if change.entry_mode().is_tree() {
                continue;
            }
            let (path, from, kind) = match change {
                C::Addition { location, .. } => (location, None, ChangeKind::Added),
                C::Deletion { location, .. } => (location, None, ChangeKind::Deleted),
                C::Modification { location, .. } => (location, None, ChangeKind::Modified),
                C::Rewrite { location, source_location, copy, .. } => (
                    location,
                    Some(source_location.to_string()),
                    if copy { ChangeKind::Copied } else { ChangeKind::Renamed },
                ),
            };
            files.push(FileChange { path: path.to_string(), from, kind });
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));

        let message = commit.message_raw_sloppy().to_string();
        Ok(CommitDetail {
            id: oid.to_string(),
            parents: parents.iter().map(ToString::to_string).collect(),
            author: signature(commit.author().map_err(read_err)?)?,
            committer: signature(commit.committer().map_err(read_err)?)?,
            message: message.trim_end().to_string(),
            files,
        })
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

        fn write(&self, path: &str, contents: &str) {
            let p = self.0.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, contents).unwrap();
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

    #[test]
    fn commit_detail_lists_files_changed_against_the_first_parent() {
        let s = Scratch::new("detail");
        s.write("keep.txt", "same\n");
        s.write("edit.txt", "one\n");
        s.write("gone.txt", "bye\n");
        s.write("old/name.txt", "a file long enough that git sees the move as a rename\n");
        s.git(&["add", "-A"]);
        s.commit("root");

        s.write("edit.txt", "two\n");
        s.write("src/new.rs", "fn main() {}\n");
        s.git(&["rm", "-q", "gone.txt"]);
        s.git(&["mv", "old/name.txt", "renamed.txt"]);
        s.git(&["add", "-A"]);
        s.commit("change things\n\nWith a body.");

        let repo = Repo::discover(&s.0).unwrap();
        let log = repo.log(2).unwrap();
        let d = repo.commit(&log[0].id).unwrap();
        assert_eq!(d.id, log[0].id);
        assert_eq!(d.parents, [log[1].id.clone()]);
        assert_eq!(d.message, "change things\n\nWith a body.");
        assert_eq!(d.author.name, "Tester");
        assert_eq!(d.author.email, "t@example.com");

        let got: Vec<_> = d.files.iter().map(|f| (f.path.as_str(), f.kind, f.from.as_deref())).collect();
        assert_eq!(
            got,
            [
                ("edit.txt", ChangeKind::Modified, None),
                ("gone.txt", ChangeKind::Deleted, None),
                ("renamed.txt", ChangeKind::Renamed, Some("old/name.txt")),
                ("src/new.rs", ChangeKind::Added, None),
            ]
        );

        let root = repo.commit(&log[1].id).unwrap();
        assert!(root.parents.is_empty());
        assert!(root.files.iter().all(|f| f.kind == ChangeKind::Added));
        assert_eq!(root.files.len(), 4);
    }
}
