//! Telling a hook's refusal from git's own errors.
//!
//! `git commit` runs `pre-commit`, `prepare-commit-msg` and `commit-msg` and fails quietly when
//! one of them exits non-zero: what the hook printed is all there is. [`run_watching_hooks`]
//! runs git with a trace2 event log and reads from it which hook, if any, exited with an error,
//! so the caller can say "the pre-commit hook failed" and show the hook's whole output rather
//! than a bare error.

use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::Error;

/// Runs `git` in `root` like `run_git`, and when it fails because a hook did, returns
/// [`Error::Hook`] naming the hook, with everything git and the hook printed.
pub(crate) fn run_watching_hooks(root: &Path, args: &[&str], stdin: Option<&[u8]>) -> Result<Vec<u8>, Error> {
    static N: AtomicUsize = AtomicUsize::new(0);
    let log = std::env::temp_dir().join(format!("gitux-trace2-{}-{}.json", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let mut cmd = crate::config::git_command();
    cmd.arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TRACE2_EVENT", &log)
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| Error::Git(format!("running git: {e}")))?;
    if let (Some(input), Some(mut pipe)) = (stdin, child.stdin.take()) {
        use std::io::Write;
        pipe.write_all(input).map_err(|e| Error::Git(format!("writing to git: {e}")))?;
    }
    let out = child.wait_with_output().map_err(|e| Error::Git(format!("running git: {e}")));
    let trace = std::fs::read_to_string(&log).unwrap_or_default();
    std::fs::remove_file(&log).ok();
    let out = out?;
    if out.status.success() {
        return Ok(out.stdout);
    }
    // Hooks' stdout goes to git's stderr; keep both, stderr first.
    let mut output = String::from_utf8_lossy(&out.stderr).trim_end().to_string();
    let stdout = String::from_utf8_lossy(&out.stdout);
    if !stdout.trim().is_empty() {
        if !output.is_empty() {
            output.push('\n');
        }
        output.push_str(stdout.trim_end());
    }
    if let Some(hook) = failed_hook(&trace) {
        return Err(Error::Hook { hook, output });
    }
    Err(Error::Git(if output.is_empty() { format!("git {} failed", args.join(" ")) } else { output }))
}

/// The string value of `"key":"..."` in one trace2 JSON line.
fn string_field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let at = line.find(&format!("\"{key}\":\""))? + key.len() + 4;
    let rest = &line[at..];
    Some(&rest[..rest.find('"')?])
}

/// The number value of `"key":N` in one trace2 JSON line.
fn number_field(line: &str, key: &str) -> Option<i64> {
    let at = line.find(&format!("\"{key}\":"))? + key.len() + 3;
    let rest = &line[at..];
    let end = rest.find(|c: char| c != '-' && !c.is_ascii_digit()).unwrap_or(rest.len());
    rest[..end].parse().ok()
}

/// The hook that exited non-zero in a trace2 event log, by name, if one did.
fn failed_hook(trace: &str) -> Option<String> {
    let mut hooks: Vec<(i64, String)> = Vec::new();
    for line in trace.lines() {
        match string_field(line, "event") {
            Some("child_start") if string_field(line, "child_class") == Some("hook") => {
                if let (Some(id), Some(name)) = (number_field(line, "child_id"), string_field(line, "hook_name")) {
                    hooks.push((id, name.to_string()));
                }
            }
            Some("child_exit") => {
                let id = number_field(line, "child_id");
                let code = number_field(line, "code");
                if let (Some(id), Some(code)) = (id, code)
                    && code != 0
                    && let Some((_, name)) = hooks.iter().find(|(h, _)| *h == id)
                {
                    return Some(name.clone());
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use std::process::Command;
    use crate::Repo;
    use std::path::PathBuf;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gitux-hooks-{name}-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            std::fs::create_dir_all(&dir).unwrap();
            let s = Scratch(dir);
            s.git(&["init", "-q", "-b", "main"]);
            for (k, v) in [("user.name", "Tester"), ("user.email", "t@example.com"), ("commit.gpgsign", "false"), ("core.hooksPath", ".git/hooks")] {
                s.git(&["config", k, v]);
            }
            std::fs::write(s.0.join("a.txt"), "a\n").unwrap();
            s.git(&["add", "a.txt"]);
            s
        }

        fn git(&self, args: &[&str]) -> String {
            let out = Command::new("git").args(args).current_dir(&self.0).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        }

        fn hook(&self, name: &str, body: &str) {
            let p = self.0.join(".git/hooks").join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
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
    fn a_failing_pre_commit_hook_is_named_with_its_output() {
        let s = Scratch::new("pre-commit");
        s.hook("pre-commit", "echo 'lint: 3 problems'\necho 'a.txt:1 trailing space' >&2\nexit 1");
        let err = s.repo().create_commit("Add a", false).unwrap_err();
        let Error::Hook { hook, output } = &err else { panic!("not a hook error: {err:?}") };
        assert_eq!(hook, "pre-commit");
        assert!(output.contains("lint: 3 problems"), "{output}");
        assert!(output.contains("a.txt:1 trailing space"), "{output}");
        assert!(err.to_string().starts_with("The pre-commit hook failed"));
    }

    #[test]
    fn commit_msg_is_named_once_pre_commit_passes() {
        let s = Scratch::new("commit-msg");
        s.hook("pre-commit", "echo 'all clean'\nexit 0");
        s.hook("commit-msg", "grep -q '^JIRA-' \"$1\" || { echo 'Start the message with a ticket'; exit 1; }");
        let err = s.repo().create_commit("Add a", false).unwrap_err();
        assert!(matches!(&err, Error::Hook { hook, output } if hook == "commit-msg" && output.contains("ticket")), "{err:?}");
        s.repo().create_commit("JIRA-1 Add a", false).unwrap();
        assert_eq!(s.git(&["log", "-1", "--format=%s"]), "JIRA-1 Add a");
    }

    #[test]
    fn other_failures_stay_plain_git_errors() {
        let s = Scratch::new("plain");
        s.hook("pre-commit", "exit 0");
        s.git(&["reset", "-q"]);
        let err = s.repo().create_commit("Nothing staged", false).unwrap_err();
        assert!(matches!(err, Error::Git(_)), "{err:?}");
    }

    #[test]
    fn reads_failed_hooks_from_a_trace() {
        let trace = concat!(
            r#"{"event":"child_start","child_id":0,"child_class":"hook","hook_name":"pre-commit","argv":["x"]}"#, "\n",
            r#"{"event":"child_exit","child_id":0,"pid":1,"code":0}"#, "\n",
            r#"{"event":"child_start","child_id":1,"child_class":"hook","hook_name":"commit-msg","argv":["y"]}"#, "\n",
            r#"{"event":"child_exit","child_id":1,"pid":2,"code":1}"#, "\n",
        );
        assert_eq!(failed_hook(trace).as_deref(), Some("commit-msg"));
        assert_eq!(failed_hook(""), None);
    }
}
