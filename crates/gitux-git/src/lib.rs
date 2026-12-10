//! Git access for gitux, kept free of any UI so it can be tested on its own.
//!
//! Reads go through gix. What the views need is copied out into plain structs, so the UI
//! never holds a gix handle.

#![forbid(unsafe_code)]

pub mod graph;
pub mod operation;
pub mod partial;
mod watch_filter;
pub mod rebase;
mod rewrite;
pub mod blame;
pub mod refs_ops;
pub mod git_config;
pub mod bisect;
pub mod reflog;
pub mod patches;
pub mod setup;
pub mod signature;
pub mod lfs;
mod worktree;
mod commit_ops;
mod config;
mod hooks;

pub use watch_filter::{ChangeFilter, watchable_dirs};
pub use worktree::{RemoteOp, Side, Stash, Status, Worktree, display_name};
pub use commit_ops::ResetMode;
pub use operation::{ConflictVersions, Operation, OperationKind, Take};
pub use refs_ops::{RefsInfo, Remote, RemoteJob, Tracking};
pub use config::{ConfigScope, config_get, config_set, git_program, git_version, set_git_program};

use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{} is not inside a git repository: {reason}", path.display())]
    NotARepo { path: PathBuf, reason: String },
    #[error("reading the repository: {0}")]
    Read(String),
    /// A `git` command failed; holds what it printed to stderr.
    #[error("{0}")]
    Git(String),
    /// A hook (`pre-commit`, `commit-msg`, ...) exited with an error and stopped the command;
    /// `output` is everything it and git printed.
    #[error("The {hook} hook failed.\n{output}")]
    Hook { hook: String, output: String },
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

/// What kind of ref points at a commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabelKind {
    /// A local branch; `head` when HEAD points at it.
    Branch { head: bool },
    /// A remote-tracking branch, such as `origin/main`.
    Remote,
    Tag,
}

/// A ref pointing at a commit, as the history shows it beside the message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Label {
    /// The short name: `main`, `origin/main`, `v1.0`.
    pub name: String,
    pub kind: LabelKind,
}

/// One commit as a history list shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitSummary {
    /// The full hex object id.
    pub id: String,
    /// Full hex ids of its parents, first parent first.
    pub parents: Vec<String>,
    /// Branches and tags pointing at it: HEAD's branch first, then local branches, remote
    /// branches and tags, each by name.
    pub labels: Vec<Label>,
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
    /// Unmerged: both sides changed it and the merge stopped for a person to resolve it.
    Conflicted,
}

/// A submodule: where it sits in the working tree, the commit it is at, and how that
/// compares with the commit the superproject records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Submodule {
    pub path: String,
    pub id: String,
    pub state: SubmoduleState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmoduleState {
    /// Checked out at the recorded commit.
    Current,
    /// Checked out at another commit than the one recorded.
    Moved,
    /// Not cloned yet (`git submodule update --init`).
    Uninitialized,
    /// In a merge conflict.
    Conflicted,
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
    /// Lines added and removed per file, by new path; a binary file has none. Empty when git
    /// couldn't count them.
    pub stats: std::collections::HashMap<String, (u32, u32)>,
}

/// A changed file's contents on each side of a commit; `None` where the file doesn't exist
/// (an added file has no old side, a deleted one no new side).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FileVersions {
    pub old: Option<Vec<u8>>,
    pub new: Option<Vec<u8>>,
}

fn signature(sig: gix::actor::SignatureRef<'_>) -> Result<Signature, Error> {
    Ok(Signature {
        name: sig.name.to_string(),
        email: sig.email.to_string(),
        time: sig.time().map_err(read_err)?.seconds,
    })
}

/// Reorders `commits` (newest first by time) so every commit comes before its parents, keeping
/// time order wherever that already holds. Commit times can tie or run backwards (rebases,
/// skewed clocks); the history and its graph need children first regardless.
fn children_first(commits: Vec<CommitSummary>) -> Vec<CommitSummary> {
    use std::cmp::Reverse;
    use std::collections::BinaryHeap;

    let index: HashMap<&str, usize> = commits.iter().enumerate().map(|(i, c)| (c.id.as_str(), i)).collect();
    let mut waiting_children = vec![0usize; commits.len()];
    for c in &commits {
        for p in &c.parents {
            if let Some(&j) = index.get(p.as_str()) {
                waiting_children[j] += 1;
            }
        }
    }
    // Among the commits whose children are all out, take the one earliest in time order.
    let mut ready: BinaryHeap<Reverse<usize>> =
        (0..commits.len()).filter(|&i| waiting_children[i] == 0).map(Reverse).collect();
    let mut order = Vec::with_capacity(commits.len());
    while let Some(Reverse(i)) = ready.pop() {
        order.push(i);
        for p in &commits[i].parents {
            if let Some(&j) = index.get(p.as_str()) {
                waiting_children[j] -= 1;
                if waiting_children[j] == 0 {
                    ready.push(Reverse(j));
                }
            }
        }
    }
    drop(index);
    let mut slots: Vec<Option<CommitSummary>> = commits.into_iter().map(Some).collect();
    order.into_iter().filter_map(|i| slots[i].take()).collect()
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
    /// The folder's name, or for a linked worktree `repo · worktree`.
    pub fn name(&self) -> String {
        display_name(self.root())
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

    /// Every branch and tag that points at a commit, keyed by the commit's hex id. Symbolic
    /// refs such as `origin/HEAD` are left out.
    fn labels(&self) -> Result<HashMap<gix::ObjectId, Vec<Label>>, Error> {
        use gix::refs::Category;

        let head = self.head_branch()?;
        let mut out: HashMap<gix::ObjectId, Vec<Label>> = HashMap::new();
        for r in self.repo.references().map_err(read_err)?.all().map_err(read_err)? {
            let mut r = r.map_err(read_err)?;
            if matches!(r.target(), gix::refs::TargetRef::Symbolic(_)) {
                continue;
            }
            let kind = match r.name().category() {
                Some(Category::LocalBranch) => {
                    let name = r.name().shorten().to_string();
                    LabelKind::Branch { head: head.as_deref() == Some(name.as_str()) }
                }
                Some(Category::RemoteBranch) => LabelKind::Remote,
                Some(Category::Tag) => LabelKind::Tag,
                _ => continue,
            };
            let name = r.name().shorten().to_string();
            // A tag may point at a tag object; peel to the commit it names. Skip refs that don't
            // reach a commit (a tag of a tree or blob).
            let Ok(id) = r.peel_to_commit().map(|c| c.id) else { continue };
            out.entry(id).or_default().push(Label { name, kind });
        }
        for labels in out.values_mut() {
            let rank = |l: &Label| match l.kind {
                LabelKind::Branch { head: true } => 0,
                LabelKind::Branch { head: false } => 1,
                LabelKind::Remote => 2,
                LabelKind::Tag => 3,
            };
            labels.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.name.cmp(&b.name)));
        }
        Ok(out)
    }

    /// Remote-tracking branches (`origin/main`), sorted, without symbolic ones like `origin/HEAD`.
    pub fn remote_branches(&self) -> Result<Vec<String>, Error> {
        let refs = self.repo.references().map_err(read_err)?;
        let mut out = Vec::new();
        for r in refs.remote_branches().map_err(read_err)? {
            let r = r.map_err(read_err)?;
            if matches!(r.target(), gix::refs::TargetRef::Symbolic(_)) {
                continue;
            }
            out.push(r.name().shorten().to_string());
        }
        out.sort();
        Ok(out)
    }

    /// Tag names, sorted.
    pub fn tags(&self) -> Result<Vec<String>, Error> {
        let refs = self.repo.references().map_err(read_err)?;
        let mut out = Vec::new();
        for r in refs.tags().map_err(read_err)? {
            out.push(r.map_err(read_err)?.name().shorten().to_string());
        }
        out.sort();
        Ok(out)
    }

    /// Up to `limit` commits reachable from HEAD or any branch, local or remote, newest first.
    /// Empty for a repository with no commits yet.
    pub fn log(&self, limit: usize) -> Result<Vec<CommitSummary>, Error> {
        let mut labels = self.labels()?;
        let mut tips: Vec<gix::ObjectId> = labels
            .iter()
            .filter(|(_, ls)| ls.iter().any(|l| l.kind != LabelKind::Tag))
            .map(|(id, _)| *id)
            .collect();
        if let Ok(head) = self.repo.head_id() {
            tips.push(head.detach());
        }
        if tips.is_empty() {
            return Ok(Vec::new());
        }
        tips.sort();
        tips.dedup();
        let walk = self
            .repo
            .rev_walk(tips)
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
                parents: info.parent_ids.iter().map(ToString::to_string).collect(),
                labels: labels.remove(&info.id).unwrap_or_default(),
                summary: message.summary().to_string(),
                author: author.name.to_string(),
                time: author.time().map_err(read_err)?.seconds,
            });
        }
        Ok(children_first(commits))
    }

    /// The full id of the commit `spec` names: a ref, `stash@{1}`, a short hash.
    pub fn resolve(&self, spec: &str) -> Result<String, Error> {
        let id = self.repo.rev_parse_single(spec).map_err(read_err)?;
        Ok(id.detach().to_string())
    }

    fn find_commit(&self, id: &str) -> Result<gix::Commit<'_>, Error> {
        let oid = gix::ObjectId::from_hex(id.as_bytes()).map_err(read_err)?;
        self.repo.find_commit(oid).map_err(read_err)
    }

    /// The bytes of `path` in `tree`, or `None` when it isn't there.
    fn blob_at(&self, tree: &gix::Tree<'_>, path: &str) -> Result<Option<Vec<u8>>, Error> {
        let Some(entry) = tree.lookup_entry_by_path(path).map_err(read_err)? else { return Ok(None) };
        if !entry.mode().is_blob_or_symlink() {
            return Ok(None);
        }
        let blob = entry.object().map_err(read_err)?;
        Ok(Some(blob.detach().data))
    }

    /// Both sides of `change`, a file the commit `id` touched: its contents in the first parent
    /// (at `change.from` for a rename or copy) and in the commit. Git LFS pointers come back as
    /// the content they point at when it is downloaded ([`Repo::resolve_lfs`]).
    pub fn file_versions(&self, id: &str, change: &FileChange) -> Result<FileVersions, Error> {
        let commit = self.find_commit(id)?;
        let new = match change.kind {
            ChangeKind::Deleted => None,
            _ => self.blob_at(&commit.tree().map_err(read_err)?, &change.path)?,
        };
        let old = match (change.kind, commit.parent_ids().next()) {
            (ChangeKind::Added, _) | (_, None) => None,
            (_, Some(p)) => {
                let parent = self.repo.find_commit(p.detach()).map_err(read_err)?;
                let path = change.from.as_deref().unwrap_or(&change.path);
                self.blob_at(&parent.tree().map_err(read_err)?, path)?
            }
        };
        Ok(self.resolve_lfs(FileVersions { old, new }))
    }

    /// The details of the commit with full hex id `id`.
    pub fn commit(&self, id: &str) -> Result<CommitDetail, Error> {
        use gix::object::tree::diff::ChangeDetached as C;

        let commit = self.find_commit(id)?;
        let oid = commit.id;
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
        let stats = self.line_stats(&oid.to_string(), parents.first().map(ToString::to_string).as_deref()).unwrap_or_default();
        Ok(CommitDetail {
            id: oid.to_string(),
            parents: parents.iter().map(ToString::to_string).collect(),
            author: signature(commit.author().map_err(read_err)?)?,
            committer: signature(commit.committer().map_err(read_err)?)?,
            message: message.trim_end().to_string(),
            files,
            stats,
        })
    }

    /// `git diff-tree --numstat` between `parent` (or nothing) and `id`, by new path.
    fn line_stats(&self, id: &str, parent: Option<&str>) -> Result<std::collections::HashMap<String, (u32, u32)>, Error> {
        let mut args = vec!["diff-tree", "-r", "-M", "--numstat", "-z", "--root", "--no-commit-id"];
        args.extend(parent);
        args.push(id);
        let out = worktree::run_git(self.root(), &args, None)?;
        Ok(parse_numstat(&String::from_utf8_lossy(&out)))
    }
}

/// Parses `--numstat -z`: `adds\tdels\tpath\0`, or for a rename `adds\tdels\t\0old\0new\0`.
/// Binary files (`-\t-`) are left out.
fn parse_numstat(out: &str) -> std::collections::HashMap<String, (u32, u32)> {
    let mut stats = std::collections::HashMap::new();
    let mut parts = out.split('\0');
    while let Some(head) = parts.next() {
        let mut f = head.splitn(3, '\t');
        let (Some(a), Some(d), Some(path)) = (f.next(), f.next(), f.next()) else { continue };
        let path = if path.is_empty() {
            parts.next();
            parts.next().unwrap_or_default()
        } else {
            path
        };
        if let (Ok(a), Ok(d)) = (a.parse(), d.parse()) {
            stats.insert(path.to_owned(), (a, d));
        }
    }
    stats
}

#[cfg(test)]
#[test]
fn numstat_reads_plain_renamed_and_binary_files() {
    let s = parse_numstat("3\t1\tsrc/a.rs\0-\t-\tlogo.png\0\x35\t0\t\0old.rs\0new.rs\0");
    assert_eq!(s.get("src/a.rs"), Some(&(3, 1)));
    assert_eq!(s.get("new.rs"), Some(&(5, 0)));
    assert!(!s.contains_key("logo.png") && !s.contains_key("old.rs"));
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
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

    #[test]
    fn file_versions_give_each_side_of_a_change() {
        let s = Scratch::new("versions");
        s.write("edit.txt", "one\n");
        s.write("gone.txt", "bye\n");
        s.write("old.txt", "a file long enough that git sees the move as a rename\n");
        s.git(&["add", "-A"]);
        s.commit("root");
        s.write("edit.txt", "two\n");
        s.write("new.txt", "hi\n");
        s.git(&["rm", "-q", "gone.txt"]);
        s.git(&["mv", "old.txt", "moved.txt"]);
        s.git(&["add", "-A"]);
        s.commit("change");

        let repo = Repo::discover(&s.0).unwrap();
        let id = repo.log(1).unwrap()[0].id.clone();
        let d = repo.commit(&id).unwrap();
        let at = |p: &str| repo.file_versions(&id, d.files.iter().find(|f| f.path == p).unwrap()).unwrap();
        let v = |b: &[u8]| Some(b.to_vec());

        assert_eq!(at("edit.txt"), FileVersions { old: v(b"one\n"), new: v(b"two\n") });
        assert_eq!(at("new.txt"), FileVersions { old: None, new: v(b"hi\n") });
        assert_eq!(at("gone.txt"), FileVersions { old: v(b"bye\n"), new: None });
        let moved = at("moved.txt");
        assert_eq!(moved.old, moved.new, "a pure rename reads the old path from the parent");
        assert!(moved.old.is_some());
    }

    #[test]
    fn log_walks_every_branch_and_labels_tips() {
        let s = Scratch::new("labels");
        s.commit("base");
        s.git(&["tag", "-a", "v1", "-m", "release"]);
        s.git(&["checkout", "-q", "-b", "side"]);
        s.commit("on side");
        s.git(&["checkout", "-q", "main"]);
        s.commit("on main");

        let repo = Repo::discover(&s.0).unwrap();
        let log = repo.log(10).unwrap();
        let by_summary = |m: &str| log.iter().find(|c| c.summary == m).unwrap();
        assert_eq!(log.len(), 3, "the side branch is walked though HEAD is on main");

        let names = |m: &str| by_summary(m).labels.iter().map(|l| (l.name.clone(), l.kind)).collect::<Vec<_>>();
        assert_eq!(names("on main"), [("main".into(), LabelKind::Branch { head: true })]);
        assert_eq!(names("on side"), [("side".into(), LabelKind::Branch { head: false })]);
        assert_eq!(names("base"), [("v1".into(), LabelKind::Tag)], "an annotated tag peels to its commit");

        let base = by_summary("base").id.clone();
        assert_eq!(by_summary("on main").parents, std::slice::from_ref(&base));
        assert_eq!(by_summary("on side").parents, [base]);
        assert!(by_summary("base").parents.is_empty());
    }

    #[test]
    fn submodules_list_with_their_state() {
        let lib = Scratch::new("sublib");
        std::fs::write(lib.0.join("lib.txt"), "x").unwrap();
        lib.git(&["add", "-A"]);
        lib.git(&["commit", "-qm", "lib"]);
        let s = Scratch::new("super");
        std::fs::write(s.0.join("a"), "x").unwrap();
        s.git(&["add", "-A"]);
        s.git(&["commit", "-qm", "one"]);
        let repo = Repo::discover(&s.0).unwrap();
        assert!(repo.submodules().unwrap().is_empty());
        let url = lib.0.to_string_lossy().into_owned();
        s.git(&["-c", "protocol.file.allow=always", "submodule", "add", "-q", &url, "vendor/lib"]);
        s.git(&["commit", "-qm", "add lib"]);
        let subs = repo.submodules().unwrap();
        assert_eq!(subs.len(), 1);
        assert_eq!(subs[0].path, "vendor/lib");
        assert_eq!(subs[0].state, SubmoduleState::Current);
    }

    #[test]
    fn a_commits_tree_lists_its_files_and_reads_them() {
        let s = Scratch::new("tree");
        std::fs::create_dir_all(s.0.join("src")).unwrap();
        std::fs::write(s.0.join("src/lib.rs"), "one").unwrap();
        std::fs::write(s.0.join("README"), "hi").unwrap();
        s.git(&["add", "-A"]);
        s.git(&["commit", "-qm", "one"]);
        std::fs::write(s.0.join("src/lib.rs"), "two").unwrap();
        s.git(&["commit", "-qam", "two"]);
        let repo = Repo::discover(&s.0).unwrap();
        assert_eq!(repo.tree_paths("HEAD").unwrap(), ["README", "src/lib.rs"]);
        assert_eq!(repo.file_at("HEAD~1", "src/lib.rs").unwrap(), b"one");
        assert_eq!(repo.file_at("HEAD", "src/lib.rs").unwrap(), b"two");
    }

    #[test]
    fn ignore_patterns_preview_and_append_once() {
        let s = Scratch::new("ignore");
        std::fs::write(s.0.join("kept.rs"), "x").unwrap();
        s.git(&["add", "-A"]);
        s.git(&["commit", "-qm", "one"]);
        std::fs::create_dir_all(s.0.join("build/out")).unwrap();
        std::fs::write(s.0.join("build/out/a.o"), "x").unwrap();
        std::fs::write(s.0.join("notes.log"), "x").unwrap();
        let repo = Repo::discover(&s.0).unwrap();
        let (untracked, tracked) = repo.ignore_preview("*.log", 100).unwrap();
        assert_eq!(untracked, ["notes.log"]);
        assert!(tracked.is_empty());
        let (untracked, _) = repo.ignore_preview("/build/", 100).unwrap();
        assert_eq!(untracked, ["build/"]);
        let (_, tracked) = repo.ignore_preview("*.rs", 100).unwrap();
        assert_eq!(tracked, ["kept.rs"], "a tracked match is reported apart");

        repo.add_ignore("*.log", false).unwrap();
        repo.add_ignore("*.log", false).unwrap();
        assert_eq!(std::fs::read_to_string(s.0.join(".gitignore")).unwrap(), "*.log\n", "added once");
        repo.add_ignore("/build/", true).unwrap();
        assert!(std::fs::read_to_string(s.0.join(".git/info/exclude")).unwrap().ends_with("/build/\n"));
        let status = repo.status().unwrap();
        assert!(status.unstaged.iter().all(|f| f.path != "notes.log" && !f.path.starts_with("build")));
    }

    #[test]
    fn linked_worktrees_list_and_name_themselves_after_the_repository() {
        let s = Scratch::new("wtlist");
        std::fs::write(s.0.as_path().join("f"), "x").unwrap();
        s.git(&["add", "-A"]);
        s.git(&["commit", "-qm", "one"]);
        let wt = s.0.as_path().parent().unwrap().join(format!("gitux-wt-{}", std::process::id()));
        std::fs::remove_dir_all(&wt).ok();
        s.git(&["worktree", "add", "-q", "-b", "fix", wt.to_str().unwrap()]);
        let repo = Repo::discover(&s.0).unwrap();
        let list = repo.worktrees().unwrap();
        assert_eq!(list.len(), 2);
        assert!(list[0].main && !list[1].main);
        assert_eq!(list[1].branch.as_deref(), Some("fix"));
        let main_name = s.0.as_path().file_name().unwrap().to_string_lossy().into_owned();
        let wt_name = wt.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(display_name(&wt), format!("{main_name} · {wt_name}"));
        assert_eq!(display_name(s.0.as_path()), main_name);
        assert!(!list[1].dirty, "a fresh worktree is clean");
        // A change in the linked worktree shows from the main one, untracked files too.
        std::fs::write(wt.join("new.txt"), "hi").unwrap();
        std::fs::write(s.0.as_path().join("f"), "changed").unwrap();
        let list = repo.worktrees().unwrap();
        assert!(list[1].dirty);
        assert!(!list[0].dirty, "the one opened isn't read: its own status says");
        std::fs::remove_dir_all(&wt).ok();
    }

    #[test]
    fn stage_unstage_and_commit_move_changes_through_the_index() {
        let s = Scratch::new("worktree");
        s.write("a.txt", "one\n");
        let repo = Repo::discover(&s.0).unwrap();

        // A fresh repository: no HEAD yet, so unstaging falls back to `git rm --cached`.
        let st = repo.status().unwrap();
        assert_eq!(st.unstaged.len(), 1);
        assert_eq!(st.unstaged[0].kind, ChangeKind::Added);
        repo.stage(&["a.txt"]).unwrap();
        assert_eq!(repo.status().unwrap().staged.len(), 1);
        repo.unstage(&["a.txt"]).unwrap();
        assert!(repo.status().unwrap().staged.is_empty());

        repo.stage(&["a.txt"]).unwrap();
        let v = repo.working_versions(Side::Staged, &repo.status().unwrap().staged[0]).unwrap();
        assert_eq!(v, FileVersions { old: None, new: Some(b"one\n".to_vec()) });
        s.git(&["config", "user.name", "Tester"]);
        s.git(&["config", "user.email", "t@example.com"]);
        s.git(&["config", "commit.gpgsign", "false"]);
        repo.create_commit("first\n\nbody", false).unwrap();
        assert!(repo.status().unwrap().is_clean());

        s.write("a.txt", "two\n");
        let st = repo.status().unwrap();
        assert_eq!(st.unstaged[0].kind, ChangeKind::Modified);
        let v = repo.working_versions(Side::Unstaged, &st.unstaged[0]).unwrap();
        assert_eq!(v, FileVersions { old: Some(b"one\n".to_vec()), new: Some(b"two\n".to_vec()) });

        repo.stage(&["a.txt"]).unwrap();
        repo.unstage(&["a.txt"]).unwrap();
        assert!(repo.status().unwrap().staged.is_empty(), "unstaging with a HEAD resets the index entry");

        let err = repo.create_commit("nothing staged", false).unwrap_err();
        assert!(matches!(err, Error::Git(_)), "{err}");
    }

    #[test]
    fn checkout_switches_branches_and_reports_why_it_cannot() {
        let s = Scratch::new("checkout");
        s.write("f.txt", "base\n");
        s.git(&["add", "-A"]);
        s.commit("base");
        s.git(&["branch", "other"]);
        let repo = Repo::discover(&s.0).unwrap();
        repo.checkout("other").unwrap();
        assert_eq!(Repo::discover(&s.0).unwrap().head_branch().unwrap().as_deref(), Some("other"));
        assert!(matches!(repo.checkout("missing"), Err(Error::Git(_))));
    }

    #[test]
    fn only_changes_that_show_up_in_the_view_count() {
        let s = Scratch::new("affects");
        s.write(".gitignore", "target/\n");
        let repo = Repo::discover(&s.0).unwrap();
        let root = repo.root().canonicalize().unwrap();
        let git = root.join(".git");
        let yes = |p: PathBuf| assert!(repo.affects_view(std::slice::from_ref(&p)), "{p:?} should count");
        let no = |p: PathBuf| assert!(!repo.affects_view(std::slice::from_ref(&p)), "{p:?} should not count");

        yes(root.join("src/main.rs"));
        no(root.join("target/debug/out.o"));
        yes(git.join("HEAD"));
        yes(git.join("index"));
        yes(git.join("refs/heads/main"));
        no(git.join("index.lock"));
        no(git.join("objects/ab/cdef"));
        no(git.join("logs/HEAD"));
        assert!(repo.affects_view(&[root.join("target/x"), root.join("README.md")]));
        assert!(!repo.affects_view(&[]));
    }

    #[test]
    fn a_build_flood_is_dropped_after_its_directory_is_learnt() {
        let s = Scratch::new("flood");
        s.write(".gitignore", "target/\n");
        let repo = Repo::discover(&s.0).unwrap();
        let root = repo.root().canonicalize().unwrap();
        let mut filter = ChangeFilter::new(&repo);
        let flood = |n: usize| (0..n).map(|i| root.join(format!("target/debug/deps/f{i}.o"))).collect::<Vec<_>>();
        assert!(!filter.relevant(&flood(10)), "build output doesn't count");
        let t = std::time::Instant::now();
        assert!(!filter.relevant(&flood(20_000)));
        assert!(t.elapsed() < std::time::Duration::from_millis(50), "a learnt directory needs no git: {:?}", t.elapsed());
        assert!(filter.relevant(&[root.join("target/debug/x.o"), root.join("src/lib.rs")]));
        s.write(".gitignore", "");
        assert!(filter.relevant(&[root.join(".gitignore")]), "a .gitignore edit counts");
        assert!(filter.relevant(&[root.join("target/debug/y.o")]), "and what was ignored is asked again");
    }

    #[test]
    fn children_come_before_parents_even_when_times_say_otherwise() {
        let c = |id: &str, parents: &[&str], time: i64| CommitSummary {
            id: id.into(),
            parents: parents.iter().map(|p| p.to_string()).collect(),
            labels: Vec::new(),
            summary: id.into(),
            author: String::new(),
            time,
        };
        // "a" claims to be newer than its child "b" (a skewed clock); "x" is unrelated.
        let got = children_first(vec![c("a", &[], 30), c("x", &[], 20), c("b", &["a"], 10)]);
        let ids: Vec<_> = got.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["x", "b", "a"]);

        let same = children_first(vec![c("c", &["b"], 5), c("b", &["a"], 5), c("a", &[], 5)]);
        assert_eq!(same.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["c", "b", "a"]);
    }

    #[test]
    fn fetch_pull_push_and_branch_commands_against_a_local_remote() {
        // origin: a bare repository seeded from `seed`; work: a clone of it.
        let seed = Scratch::new("remote-seed");
        seed.write("a.txt", "one\n");
        seed.git(&["add", "-A"]);
        seed.commit("first");
        let bare = seed.0.with_extension("bare");
        std::fs::remove_dir_all(&bare).ok();
        let ok = Command::new("git").args(["clone", "-q", "--bare"]).arg(&seed.0).arg(&bare).status().unwrap();
        assert!(ok.success());
        let work = seed.0.with_extension("work");
        std::fs::remove_dir_all(&work).ok();
        let ok = Command::new("git").args(["clone", "-q"]).arg(&bare).arg(&work).status().unwrap();
        assert!(ok.success());
        let w = Scratch(work.clone());
        for (k, v) in [("user.name", "Tester"), ("user.email", "t@example.com"), ("commit.gpgsign", "false")] {
            w.git(&["config", k, v]);
        }

        let repo = Repo::discover(&work).unwrap();
        assert_eq!(repo.remote_branches().unwrap(), ["origin/main"]);

        // A new branch has no upstream: the first push sets one on origin.
        repo.create_branch("topic", true).unwrap();
        w.commit("on topic");
        RemoteOp::Push.run(&work).unwrap();
        RemoteOp::Fetch.run(&work).unwrap();
        let repo = Repo::discover(&work).unwrap();
        assert_eq!(repo.remote_branches().unwrap(), ["origin/main", "origin/topic"]);

        // Someone else pushes to main; pull brings it in.
        seed.git(&["remote", "add", "origin", bare.to_str().unwrap()]);
        seed.commit("from elsewhere");
        seed.git(&["push", "-q", "origin", "main"]);
        repo.checkout("main").unwrap();
        RemoteOp::Pull.run(&work).unwrap();
        let repo = Repo::discover(&work).unwrap();
        let log = repo.log(10).unwrap();
        let pulled = log.iter().find(|c| c.summary == "from elsewhere").expect("pulled commit in the log");
        assert!(pulled.labels.iter().any(|l| l.name == "main" && l.kind == LabelKind::Branch { head: true }));

        // An unpushed, unmerged branch: a safe delete refuses.
        repo.create_branch("wip", true).unwrap();
        w.commit("unfinished");
        repo.checkout("main").unwrap();
        assert!(matches!(repo.delete_branch("wip"), Err(Error::Git(_))));

        repo.merge("topic").unwrap();
        repo.delete_branch("topic").unwrap();
        repo.checkout_remote("origin/topic").unwrap();
        assert_eq!(Repo::discover(&work).unwrap().head_branch().unwrap().as_deref(), Some("topic"));

        s_tag(&w);
        assert_eq!(Repo::discover(&work).unwrap().tags().unwrap(), ["v1"]);
        std::fs::remove_dir_all(&bare).ok();
    }

    fn s_tag(s: &Scratch) {
        s.git(&["tag", "v1"]);
    }

    #[test]
    fn stash_save_apply_pop_and_drop() {
        let s = Scratch::new("stash");
        s.write("a.txt", "one\n");
        s.git(&["add", "-A"]);
        s.commit("first");
        let repo = Repo::discover(&s.0).unwrap();

        s.write("a.txt", "two\n");
        s.write("new.txt", "untracked\n");
        repo.stash_save("halfway").unwrap();
        assert!(repo.status().unwrap().is_clean(), "untracked files go into the stash too");
        let list = repo.stashes().unwrap();
        assert_eq!(list.len(), 1);
        assert!(list[0].message.ends_with("halfway"), "{list:?}");
        assert_eq!(list[0].refname(), "stash@{0}");

        repo.stash_apply(0).unwrap();
        assert_eq!(repo.status().unwrap().unstaged.len(), 2);
        assert_eq!(repo.stashes().unwrap().len(), 1, "apply keeps the stash");

        s.git(&["checkout", "-q", "--", "a.txt"]);
        std::fs::remove_file(s.0.join("new.txt")).unwrap();
        repo.stash_pop(0).unwrap();
        assert!(repo.stashes().unwrap().is_empty(), "pop removes it");
        assert_eq!(std::fs::read_to_string(s.0.join("a.txt")).unwrap(), "two\n");

        repo.stash_save("").unwrap();
        repo.stash_drop(0).unwrap();
        assert!(repo.stashes().unwrap().is_empty());
        assert!(matches!(repo.stash_drop(0), Err(Error::Git(_))));
    }

    #[test]
    fn discard_restores_tracked_files_and_deletes_untracked_ones() {
        let s = Scratch::new("discard");
        s.write("a.txt", "one\n");
        s.write("b.txt", "keep\n");
        s.git(&["add", "-A"]);
        s.commit("first");
        let repo = Repo::discover(&s.0).unwrap();

        s.write("a.txt", "edited\n");
        s.write("b.txt", "staged edit\n");
        s.git(&["add", "b.txt"]);
        s.write("b.txt", "staged edit, then more\n");
        s.write("junk.txt", "x\n");
        let st = repo.status().unwrap();
        repo.discard(&st.unstaged).unwrap();

        assert_eq!(std::fs::read_to_string(s.0.join("a.txt")).unwrap(), "one\n");
        assert_eq!(std::fs::read_to_string(s.0.join("b.txt")).unwrap(), "staged edit\n", "back to the staged text, not HEAD");
        assert!(!s.0.join("junk.txt").exists());
        let st = repo.status().unwrap();
        assert!(st.unstaged.is_empty());
        assert_eq!(st.staged.len(), 1, "staged changes stay");
    }

    #[test]
    fn amend_rewrites_the_last_commit() {
        let s = Scratch::new("amend");
        s.write("a.txt", "one\n");
        s.git(&["add", "-A"]);
        s.commit("frist");
        let repo = Repo::discover(&s.0).unwrap();
        assert_eq!(repo.head_message().as_deref(), Some("frist"));
        s.write("b.txt", "forgot this\n");
        repo.stage(&["b.txt"]).unwrap();
        repo.create_commit("first", true).unwrap();

        let repo = Repo::discover(&s.0).unwrap();
        let log = repo.log(10).unwrap();
        assert_eq!(log.len(), 1, "amended, not added");
        assert_eq!(log[0].summary, "first");
        assert_eq!(repo.commit(&log[0].id).unwrap().files.len(), 2);
    }

    #[test]
    fn stage_content_writes_the_index_and_keeps_the_working_file() {
        let s = Scratch::new("partial");
        s.write("a.txt", "a\nb\nc\n");
        s.git(&["add", "-A"]);
        s.commit("first");
        let repo = Repo::discover(&s.0).unwrap();
        s.write("a.txt", "a\nB\nc\nd\n");

        repo.stage_content("a.txt", b"a\nB\nc\n", true).unwrap();
        assert_eq!(repo.index_blob("a.txt").unwrap().as_deref(), Some(&b"a\nB\nc\n"[..]));
        let st = repo.status().unwrap();
        assert_eq!((st.staged.len(), st.unstaged.len()), (1, 1), "the rest stays unstaged");

        repo.write_working_file("a.txt", b"a\nB\nc\n").unwrap();
        assert!(repo.status().unwrap().unstaged.is_empty());

        s.write("new.txt", "x\ny\n");
        repo.stage_content("new.txt", b"x\n", true).unwrap();
        assert_eq!(repo.index_blob("new.txt").unwrap().as_deref(), Some(&b"x\n"[..]), "untracked files can be part-staged");
    }
}
