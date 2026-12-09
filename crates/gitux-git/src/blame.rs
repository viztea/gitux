//! One file through time: the commits that touched it, following renames, and who last
//! changed each of its lines. Both shell out to `git log --follow` and `git blame
//! --porcelain`, which already handle renames, copies and the working tree's edits.

use std::collections::HashMap;
use std::ops::Range;

use crate::worktree::run_git;
use crate::{ChangeKind, CommitSummary, Error, FileChange, Repo};

/// A commit that touched a file, and how it changed it there. `change.path` is the file's path
/// in that commit, which differs from today's path before a rename.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRevision {
    /// The commit, without labels.
    pub commit: CommitSummary,
    pub change: FileChange,
}

/// One line of a file and the commit that last changed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlameLine {
    /// The full hex id; all zeros for a line not committed yet.
    pub id: String,
    pub author: String,
    /// Author time, in seconds since the Unix epoch.
    pub time: i64,
    /// The commit's first message line.
    pub summary: String,
    /// The line's number in the file, from 1.
    pub line_no: u32,
    /// The line, without its newline.
    pub text: String,
}

impl BlameLine {
    /// Whether the line is an edit in the working tree, not in any commit.
    pub fn uncommitted(&self) -> bool {
        self.id.bytes().all(|b| b == b'0')
    }
}

/// Splits `lines` into runs of consecutive lines from the same commit, as ranges of indexes.
pub fn blame_groups(lines: &[BlameLine]) -> Vec<Range<usize>> {
    let mut groups: Vec<Range<usize>> = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        match groups.last_mut() {
            Some(g) if lines[g.start].id == l.id => g.end = i + 1,
            _ => groups.push(i..i + 1),
        }
    }
    groups
}

/// Field and record separators for `git log --format`, which never appear in what they split.
const FS: char = '\x1f';
const RS: char = '\x1e';

impl Repo {
    /// Up to `limit` commits reachable from HEAD that changed `path`, newest first, following
    /// it back through renames. Each carries the file's change in that commit; a merge, which
    /// `git log` shows no changes for, counts as a modification.
    pub fn file_history(&self, path: &str, limit: usize) -> Result<Vec<FileRevision>, Error> {
        let format = format!("--format={RS}%H{FS}%P{FS}%an{FS}%at{FS}%s");
        let limit = format!("-n{limit}");
        let args =
            ["-c", "core.quotePath=false", "log", "--follow", "-M", "--name-status", &format, &limit, "HEAD", "--", path];
        let out = match run_git(self.root(), &args, None) {
            Ok(out) => out,
            // No commits yet: HEAD names nothing, so neither does the file's history.
            Err(_) if self.repo.head_id().is_err() => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        Ok(parse_file_log(&String::from_utf8_lossy(&out), path))
    }

    /// Who last changed each line of `path`: as of commit `at` (any revision git understands),
    /// or in the working tree, uncommitted edits included, when `at` is `None`.
    pub fn blame(&self, path: &str, at: Option<&str>) -> Result<Vec<BlameLine>, Error> {
        let mut args = vec!["blame", "--porcelain"];
        args.extend(at);
        args.extend(["--", path]);
        let out = run_git(self.root(), &args, None)?;
        Ok(parse_porcelain(&String::from_utf8_lossy(&out)))
    }
}

/// Parses `git log --name-status` in [`Repo::file_history`]'s format; `path` is the file's
/// path at the newest commit, carried back through each rename.
fn parse_file_log(out: &str, path: &str) -> Vec<FileRevision> {
    let mut current = path.to_owned();
    let mut revisions = Vec::new();
    for record in out.split(RS).filter(|r| !r.trim().is_empty()) {
        let mut lines = record.lines();
        let Some(head) = lines.next() else { continue };
        let f: Vec<&str> = head.split(FS).collect();
        let [id, parents, author, time, summary] = f[..] else { continue };
        let commit = CommitSummary {
            id: id.to_owned(),
            parents: parents.split_whitespace().map(str::to_owned).collect(),
            labels: Vec::new(),
            summary: summary.to_owned(),
            author: author.to_owned(),
            time: time.parse().unwrap_or_default(),
        };
        let status = lines.map(|l| l.split('\t').collect::<Vec<_>>()).find(|p| p.len() >= 2);
        let change = match status.as_deref() {
            Some([s, from, to, ..]) if s.starts_with('R') || s.starts_with('C') => {
                let kind = if s.starts_with('R') { ChangeKind::Renamed } else { ChangeKind::Copied };
                FileChange { path: (*to).to_owned(), from: Some((*from).to_owned()), kind }
            }
            Some([s, p, ..]) => {
                let kind = match s.as_bytes().first() {
                    Some(b'A') => ChangeKind::Added,
                    Some(b'D') => ChangeKind::Deleted,
                    _ => ChangeKind::Modified,
                };
                FileChange { path: (*p).to_owned(), from: None, kind }
            }
            _ => FileChange { path: current.clone(), from: None, kind: ChangeKind::Modified },
        };
        // Older commits knew the file by the name it was renamed from.
        current = change.from.clone().filter(|_| change.kind == ChangeKind::Renamed).unwrap_or_else(|| change.path.clone());
        revisions.push(FileRevision { commit, change });
    }
    revisions
}

/// What `--porcelain` says about a commit the first time it names it.
#[derive(Default, Clone)]
struct CommitInfo {
    author: String,
    time: i64,
    summary: String,
}

/// Parses `git blame --porcelain`: per line, a header `<id> <orig> <final> [<count>]`, then
/// the commit's fields the first time that commit appears, then the line after a tab.
fn parse_porcelain(out: &str) -> Vec<BlameLine> {
    let mut commits: HashMap<String, CommitInfo> = HashMap::new();
    let mut lines = Vec::new();
    let mut at: Option<(String, u32)> = None;
    for l in out.lines() {
        if let Some(content) = l.strip_prefix('\t') {
            let Some((id, line_no)) = at.take() else { continue };
            let info = commits.get(&id).cloned().unwrap_or_default();
            lines.push(BlameLine {
                id,
                author: info.author,
                time: info.time,
                summary: info.summary,
                line_no,
                text: content.to_owned(),
            });
            continue;
        }
        let (word, rest) = l.split_once(' ').unwrap_or((l, ""));
        if word.len() >= 40 && word.bytes().all(|b| b.is_ascii_hexdigit()) {
            let final_line = rest.split(' ').nth(1).and_then(|n| n.parse().ok()).unwrap_or_default();
            commits.entry(word.to_owned()).or_default();
            at = Some((word.to_owned(), final_line));
            continue;
        }
        let Some(info) = at.as_ref().and_then(|(id, _)| commits.get_mut(id)) else { continue };
        match word {
            "author" => info.author = rest.to_owned(),
            "author-time" => info.time = rest.parse().unwrap_or_default(),
            "summary" => info.summary = rest.to_owned(),
            _ => {}
        }
    }
    lines
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gitux-blame-{name}-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            std::fs::create_dir_all(&dir).unwrap();
            let s = Scratch(dir);
            s.git("Tester", &["init", "-q", "-b", "main"]);
            s
        }

        fn git(&self, who: &str, args: &[&str]) {
            let name = format!("user.name={who}");
            let ok = Command::new("git")
                .args(["-c", &name, "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"])
                .args(args)
                .current_dir(&self.0)
                .status()
                .unwrap()
                .success();
            assert!(ok, "git {args:?} failed");
        }

        fn commit(&self, who: &str, path: &str, contents: &str, msg: &str) {
            std::fs::write(self.0.join(path), contents).unwrap();
            self.git(who, &["add", "-A"]);
            self.git(who, &["commit", "-q", "-m", msg]);
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    const BODY: &str = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\n";

    /// a.txt by Alice, line 2 changed by Bob, renamed to b.txt, then line 8 changed by Carol;
    /// plus an unrelated file.
    fn history(name: &str) -> Scratch {
        let s = Scratch::new(name);
        s.commit("Alice", "a.txt", BODY, "Add a");
        s.commit("Alice", "other.txt", "x\n", "Unrelated");
        s.commit("Bob", "a.txt", &BODY.replace("two", "TWO"), "Shout two");
        s.git("Bob", &["mv", "a.txt", "b.txt"]);
        s.git("Bob", &["commit", "-q", "-m", "Rename a to b"]);
        s.commit("Carol", "b.txt", &BODY.replace("two", "TWO").replace("eight", "EIGHT"), "Shout eight");
        s
    }

    #[test]
    fn file_history_follows_a_rename() {
        let s = history("follow");
        let repo = Repo::discover(&s.0).unwrap();
        let h = repo.file_history("b.txt", 100).unwrap();
        let got: Vec<_> = h.iter().map(|r| (r.commit.summary.as_str(), r.change.kind, r.change.path.as_str())).collect();
        assert_eq!(
            got,
            [
                ("Shout eight", ChangeKind::Modified, "b.txt"),
                ("Rename a to b", ChangeKind::Renamed, "b.txt"),
                ("Shout two", ChangeKind::Modified, "a.txt"),
                ("Add a", ChangeKind::Added, "a.txt"),
            ]
        );
        assert_eq!(h[1].change.from.as_deref(), Some("a.txt"));
        assert_eq!(h[0].commit.author, "Carol");
        assert_eq!(h[0].commit.parents, [h[1].commit.id.clone()]);
        assert!(h[0].commit.time > 0);
        assert_eq!(repo.file_history("b.txt", 2).unwrap().len(), 2, "limited");

        // The diff of the rename's commit reads the old name from its parent.
        let v = repo.file_versions(&h[2].commit.id, &h[2].change).unwrap();
        assert!(v.old.is_some() && v.new.is_some());
    }

    #[test]
    fn file_history_of_an_empty_repo_is_empty() {
        let s = Scratch::new("empty");
        let repo = Repo::discover(&s.0).unwrap();
        assert!(repo.file_history("a.txt", 10).unwrap().is_empty());
    }

    #[test]
    fn blame_names_each_lines_commit_across_the_rename() {
        let s = history("names");
        let repo = Repo::discover(&s.0).unwrap();
        let lines = repo.blame("b.txt", None).unwrap();
        assert_eq!(lines.len(), 8);
        let who: Vec<_> = lines.iter().map(|l| l.author.as_str()).collect();
        assert_eq!(who, ["Alice", "Bob", "Alice", "Alice", "Alice", "Alice", "Alice", "Carol"]);
        assert_eq!(lines[1].text, "TWO");
        assert_eq!(lines[1].summary, "Shout two");
        assert_eq!(lines.iter().map(|l| l.line_no).collect::<Vec<_>>(), (1..=8).collect::<Vec<_>>());
        assert_eq!(lines[0].id, lines[2].id, "Alice's lines share her commit");
        assert!(lines[0].time > 0);

        let groups = blame_groups(&lines);
        assert_eq!(groups, [0..1, 1..2, 2..7, 7..8]);

        // As of the first commit, under the old name, everything is Alice's.
        let first = &repo.file_history("b.txt", 100).unwrap()[3].commit.id;
        let old = repo.blame("a.txt", Some(first)).unwrap();
        assert_eq!(blame_groups(&old), vec![0..8]);
        assert_eq!(old[1].text, "two");
    }

    #[test]
    fn blame_marks_uncommitted_lines() {
        let s = history("uncommitted");
        std::fs::write(s.0.join("b.txt"), "zero\n".to_owned() + &BODY.replace("two", "TWO").replace("eight", "EIGHT")).unwrap();
        let repo = Repo::discover(&s.0).unwrap();
        let lines = repo.blame("b.txt", None).unwrap();
        assert_eq!(lines.len(), 9);
        assert!(lines[0].uncommitted());
        assert!(!lines[1].uncommitted());
        assert!(repo.blame("missing.txt", None).is_err());
    }
}
