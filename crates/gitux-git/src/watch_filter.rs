//! Deciding which file events matter, cheaply enough to run on every event a build tool or
//! another checkout floods the working tree with.
//!
//! A [`ChangeFilter`] lives on the watcher's thread. It answers from the paths alone for the git
//! directory, and for the working tree asks `git check-ignore` once per directory: an ignored
//! directory (such as `target/`) is remembered, so later events under it are dropped without
//! running git again. Changing a `.gitignore` or `info/exclude` forgets what it learnt.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::Repo;

/// How many directory levels under the root are learnt as ignored or not.
const DEPTH: usize = 4;
/// At most this many paths go to one `git check-ignore`; the rest of a flood waits for the
/// directories learnt from these.
const BATCH: usize = 512;

pub struct ChangeFilter {
    root: PathBuf,
    git_dir: PathBuf,
    git_dir_canon: PathBuf,
    /// Working-tree directories (relative, no trailing slash) and whether git ignores them.
    dirs: HashMap<PathBuf, bool>,
}

impl ChangeFilter {
    pub fn new(repo: &Repo) -> ChangeFilter {
        let git_dir = repo.repo.git_dir().to_path_buf();
        ChangeFilter {
            root: repo.root().to_path_buf(),
            git_dir_canon: git_dir.canonicalize().unwrap_or_else(|_| git_dir.clone()),
            git_dir,
            dirs: HashMap::new(),
        }
    }

    /// Whether any of `paths` changes what gitux shows: the index, refs, HEAD and the like in
    /// the git directory, or a working-tree file git doesn't ignore.
    pub fn relevant(&mut self, paths: &[PathBuf]) -> bool {
        let mut files: Vec<PathBuf> = Vec::new();
        for p in paths {
            if let Ok(inner) = p.strip_prefix(&self.git_dir_canon).or_else(|_| p.strip_prefix(&self.git_dir)) {
                if inner.starts_with("info/exclude") {
                    self.dirs.clear();
                }
                let lock = inner.extension().is_some_and(|e| e == "lock");
                let noise = ["objects", "logs", "hooks", "lfs"].iter().any(|d| inner.starts_with(d));
                if !lock && !noise && !inner.as_os_str().is_empty() {
                    return true;
                }
                continue;
            }
            let Ok(rel) = p.strip_prefix(&self.root) else { continue };
            if rel.as_os_str().is_empty() {
                continue;
            }
            if rel.file_name().is_some_and(|n| n == ".gitignore") {
                self.dirs.clear();
                return true;
            }
            if self.under_ignored(rel) {
                continue;
            }
            if !files.iter().any(|f| f == rel) {
                files.push(rel.to_path_buf());
            }
            if files.len() >= BATCH {
                break;
            }
        }
        if files.is_empty() {
            return false;
        }
        self.learn(&files)
    }

    fn under_ignored(&self, rel: &Path) -> bool {
        rel.ancestors().skip(1).any(|a| self.dirs.get(a) == Some(&true))
    }

    /// Asks git about `files` and the directories above them it hasn't seen yet, records the
    /// directories, and returns whether any file isn't ignored.
    fn learn(&mut self, files: &[PathBuf]) -> bool {
        let mut new_dirs: Vec<PathBuf> = Vec::new();
        for f in files {
            let mut ancestors: Vec<&Path> = f.ancestors().skip(1).filter(|a| !a.as_os_str().is_empty()).collect();
            ancestors.reverse();
            for a in ancestors.into_iter().take(DEPTH) {
                if !self.dirs.contains_key(a) && !new_dirs.iter().any(|d| d == a) {
                    new_dirs.push(a.to_path_buf());
                }
            }
        }
        let mut input = Vec::new();
        for d in &new_dirs {
            input.extend_from_slice(d.as_os_str().as_encoded_bytes());
            input.extend_from_slice(b"/\0");
        }
        for f in files {
            input.extend_from_slice(f.as_os_str().as_encoded_bytes());
            input.push(0);
        }
        let Some(ignored) = check_ignore(&self.root, &input) else { return true };
        for d in new_dirs {
            let mut key = d.as_os_str().to_owned();
            key.push("/");
            let is = ignored.iter().any(|i| i.as_os_str() == key);
            self.dirs.insert(d, is);
        }
        files.iter().any(|f| !self.under_ignored(f) && !ignored.iter().any(|i| i == f))
    }
}

/// The directories directly in `dir` (under working tree `root`) worth watching: every one git
/// doesn't ignore, and the git directory. Symlinks aren't followed.
pub fn watchable_dirs(root: &Path, dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let dirs: Vec<PathBuf> = entries.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect();
    let mut input = Vec::new();
    for d in &dirs {
        if d.file_name().is_some_and(|n| n != ".git")
            && let Ok(rel) = d.strip_prefix(root)
        {
            input.extend_from_slice(rel.as_os_str().as_encoded_bytes());
            input.push(0);
        }
    }
    let ignored = if input.is_empty() { Vec::new() } else { check_ignore(root, &input).unwrap_or_default() };
    dirs.into_iter().filter(|d| d.strip_prefix(root).is_ok_and(|rel| !ignored.iter().any(|i| i == rel))).collect()
}

/// `git check-ignore --stdin -z`: the paths git ignores, or `None` if git failed.
fn check_ignore(root: &Path, input: &[u8]) -> Option<Vec<PathBuf>> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["check-ignore", "--stdin", "-z"])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .and_then(|mut child| {
            if let Some(mut pipe) = child.stdin.take() {
                pipe.write_all(input)?;
            }
            child.wait_with_output()
        })
        .ok()?;
    // Exit status 1 means nothing was ignored; anything else but 0 is a failure.
    match out.status.code() {
        Some(0) | Some(1) => Some(
            out.stdout
                .split(|b| *b == 0)
                .filter(|f| !f.is_empty())
                .map(|f| PathBuf::from(String::from_utf8_lossy(f).into_owned()))
                .collect(),
        ),
        _ => None,
    }
}
