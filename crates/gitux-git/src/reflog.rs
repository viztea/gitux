//! The reflog: where HEAD, or a branch, has pointed lately, newest first. It is how lost work
//! comes back after a hard reset, a rebase or a deleted branch.

use crate::worktree::run_git;
use crate::{Error, Repo};

/// One move of a ref.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReflogEntry {
    /// Its selector: `HEAD@{3}`.
    pub selector: String,
    /// The commit the ref pointed at after the move.
    pub id: String,
    /// What moved it, the reflog message's lead: `commit`, `checkout`, `reset`,
    /// `rebase (finish)`, `commit (amend)`.
    pub action: String,
    /// The rest of the reflog message: `moving from main to topic`, a commit's summary.
    pub message: String,
    /// When the ref moved, in seconds since the Unix epoch.
    pub time: i64,
    /// The commit's own summary line.
    pub summary: String,
}

impl ReflogEntry {
    pub fn short_id(&self) -> &str {
        &self.id[..self.id.len().min(7)]
    }
}

/// Splits a reflog subject, `checkout: moving from a to b`, into its action and the rest.
fn split_subject(subject: &str) -> (String, String) {
    match subject.split_once(": ") {
        Some((a, m)) => (a.to_string(), m.to_string()),
        None => (subject.to_string(), String::new()),
    }
}

impl Repo {
    /// Up to `limit` moves of `refname` (`HEAD`, or a branch such as `main`), newest first;
    /// empty when it has no reflog.
    pub fn reflog(&self, refname: &str, limit: usize) -> Result<Vec<ReflogEntry>, Error> {
        let n = format!("-n{limit}");
        // %gd with --date=unix puts the move's time in the selector: HEAD@{1700000000}.
        let out = match run_git(
            self.root(),
            &["log", "-g", "--date=unix", "--format=%H%x00%gd%x00%gs%x00%s", &n, refname, "--"],
            None,
        ) {
            Ok(o) => o,
            // A ref with no log yet (a fresh repository) has no entries.
            Err(Error::Git(e)) if e.contains("does not have any commits") || e.contains("unknown revision") || e.contains("bad revision") => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let text = String::from_utf8_lossy(&out);
        let mut entries = Vec::new();
        for (i, line) in text.lines().filter(|l| !l.is_empty()).enumerate() {
            let mut f = line.split('\0');
            let (Some(id), Some(dated), Some(subject)) = (f.next(), f.next(), f.next()) else { continue };
            let summary = f.next().unwrap_or_default().to_string();
            let time = dated.rsplit_once("@{").and_then(|(_, t)| t.trim_end_matches('}').parse().ok()).unwrap_or(0);
            let name = dated.rsplit_once("@{").map_or(refname, |(n, _)| n);
            let (action, message) = split_subject(subject);
            entries.push(ReflogEntry { selector: format!("{name}@{{{i}}}"), id: id.to_string(), action, message, time, summary });
        }
        Ok(entries)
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
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gitux-reflog-{name}-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            std::fs::create_dir_all(&dir).unwrap();
            let s = Scratch(dir);
            s.git(&["init", "-q", "-b", "main"]);
            for (k, v) in [("user.name", "Tester"), ("user.email", "t@example.com"), ("commit.gpgsign", "false")] {
                s.git(&["config", k, v]);
            }
            s
        }

        fn git(&self, args: &[&str]) -> String {
            let out = Command::new("git").args(args).current_dir(&self.0).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    #[test]
    fn lists_moves_newest_first_including_a_commit_lost_to_reset() {
        let s = Scratch::new("moves");
        let repo = Repo::discover(&s.0).unwrap();
        assert!(repo.reflog("HEAD", 50).unwrap().is_empty(), "nothing before the first commit");

        s.git(&["commit", "-q", "--allow-empty", "-m", "first"]);
        s.git(&["commit", "-q", "--allow-empty", "-m", "second"]);
        let lost = s.git(&["rev-parse", "HEAD"]);
        s.git(&["switch", "-q", "-c", "topic"]);
        s.git(&["reset", "-q", "--hard", "HEAD~1"]);

        let log = repo.reflog("HEAD", 50).unwrap();
        let actions: Vec<&str> = log.iter().map(|e| e.action.as_str()).collect();
        assert_eq!(actions, ["reset", "checkout", "commit", "commit (initial)"]);
        assert_eq!(log[0].selector, "HEAD@{0}");
        assert_eq!(log[1].message, "moving from main to topic");
        assert_eq!(log[2].id, lost, "the commit reset away is still listed");
        assert_eq!(log[2].summary, "second");
        assert!(log[0].time > 1_600_000_000, "{}", log[0].time);

        let main = repo.reflog("main", 1).unwrap();
        assert_eq!(main.len(), 1);
        assert_eq!(main[0].selector, "main@{0}");
        assert_eq!(main[0].id, lost);
    }
}
