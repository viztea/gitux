//! The activity log: every git command, other program and HTTP request gitux
//! makes, newest last, so the Log window can show what it is doing and why
//! something failed.
//!
//! It keeps the command line (with any password in a URL hidden), the folder,
//! how long it took, how it ended and what it wrote to stderr. It never keeps
//! stdout or request headers and bodies: those can hold tokens.

use std::process::{Command, Output};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How many entries are kept; older ones drop off.
pub const KEEP: usize = 1000;
/// How much of a command's stderr is kept.
const OUTPUT_MAX: usize = 8 * 1024;

/// What made an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
  /// A git command.
  Git,
  /// Another program: `gh`, `glab`, `ssh-keygen`, an editor.
  Cli,
  /// A request to GitHub's or GitLab's API.
  Http
}

impl Kind {
  pub fn label(self) -> &'static str {
    match self {
      Kind::Git => "git",
      Kind::Cli => "cli",
      Kind::Http => "net"
    }
  }
}

/// How an entry ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
  Ok,
  /// It ran and failed: `exit 128`, `HTTP 404`.
  Failed(String),
  /// It couldn't run at all: the program is missing, the host unreachable.
  Error(String)
}

impl Outcome {
  pub fn ok(&self) -> bool {
    matches!(self, Outcome::Ok)
  }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
  /// Counts up from 1 over the whole run.
  pub id: u64,
  pub kind: Kind,
  /// When it started, in Unix milliseconds.
  pub at_ms: i64,
  /// The command line or `METHOD url`.
  pub command: String,
  /// The folder it ran in, when that isn't obvious from the command.
  pub cwd: Option<String>,
  pub took: Duration,
  pub outcome: Outcome,
  /// What it said on stderr (or why it couldn't run), trimmed.
  pub output: String
}

static LOG: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(1);
/// Bumped on every change, so a view can tell when to look again.
static VERSION: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> i64 {
  SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .map(|d| d.as_millis() as i64)
    .unwrap_or_default()
}

fn trimmed(text: &str) -> String {
  let t = text.trim();
  if t.len() <= OUTPUT_MAX {
    return t.to_string();
  }
  let mut end = OUTPUT_MAX;
  while !t.is_char_boundary(end) {
    end -= 1;
  }
  format!("{}\n…", &t[..end])
}

/// Adds an entry that started at `started`.
pub fn record(
  kind: Kind, command: String, cwd: Option<String>, started: Instant, outcome: Outcome,
  output: &str
) {
  let took = started.elapsed();
  let at_ms = now_ms() - took.as_millis() as i64;
  let entry = Entry {
    id: NEXT.fetch_add(1, Ordering::Relaxed),
    kind,
    at_ms,
    command,
    cwd,
    took,
    outcome,
    output: trimmed(output)
  };
  if let Ok(mut log) = LOG.lock() {
    if log.len() >= KEEP {
      let extra = log.len() + 1 - KEEP;
      log.drain(..extra);
    }
    log.push(entry);
  }
  VERSION.fetch_add(1, Ordering::Relaxed);
}

/// Every kept entry, oldest first.
pub fn entries() -> Vec<Entry> {
  LOG.lock().map(|l| l.clone()).unwrap_or_default()
}

/// Changes whenever an entry is added or the log is cleared.
pub fn version() -> u64 {
  VERSION.load(Ordering::Relaxed)
}

pub fn clear() {
  if let Ok(mut log) = LOG.lock() {
    log.clear();
  }
  VERSION.fetch_add(1, Ordering::Relaxed);
}

/// `url` with any user and password left out: `https://***@host/path`.
pub fn redact(url: &str) -> String {
  let Some((scheme, rest)) = url.split_once("://") else {
    return url.to_string();
  };
  let end = rest.find('/').unwrap_or(rest.len());
  match rest[..end].rfind('@') {
    Some(at) => format!("{scheme}://***@{}", &rest[at + 1..]),
    None => url.to_string()
  }
}

/// `arg` quoted for a shell when it needs it.
fn quote(arg: &str) -> String {
  let plain = !arg.is_empty() &&
    arg
      .chars()
      .all(|c| c.is_ascii_alphanumeric() || "-_./:=@,+%^~".contains(c));
  if plain {
    arg.to_string()
  } else {
    format!("'{}'", arg.replace('\'', r"'\''"))
  }
}

/// `cmd` as a shell line, its folder (from `-C dir` or the working directory)
/// apart, and URLs redacted.
pub fn describe(cmd: &Command) -> (String, Option<String>) {
  let program = cmd.get_program().to_string_lossy().into_owned();
  // A git program given as a path reads as `git`.
  let shown = std::path::Path::new(&program)
    .file_name()
    .map_or(program.clone(), |n| n.to_string_lossy().into_owned());
  let mut parts = vec![quote(&shown)];
  let mut cwd = cmd.get_current_dir().map(|d| d.display().to_string());
  let mut args = cmd.get_args().map(|a| a.to_string_lossy().into_owned());
  while let Some(a) = args.next() {
    if a == "-C" && parts.len() == 1 {
      cwd = args.next();
      continue;
    }
    parts.push(quote(&redact(&a)));
  }
  (parts.join(" "), cwd)
}

/// Records `cmd`, started at `started`, from its result: a non-zero exit
/// fails with its stderr.
pub fn command(kind: Kind, cmd: &Command, started: Instant, result: &std::io::Result<Output>) {
  let (line, cwd) = describe(cmd);
  match result {
    Ok(out) => {
      let outcome = if out.status.success() || answers_no(&line, out.status.code()) {
        Outcome::Ok
      } else {
        Outcome::Failed(match out.status.code() {
          Some(c) => format!("exit {c}"),
          None => "killed".into()
        })
      };
      record(
        kind,
        line,
        cwd,
        started,
        outcome,
        &String::from_utf8_lossy(&out.stderr)
      );
    }
    Err(e) => record(
      kind,
      line,
      cwd,
      started,
      Outcome::Error(e.to_string()),
      &e.to_string()
    )
  }
}

/// Git commands whose exit 1 is an answer, not a failure: `config --get` of a
/// key that isn't set, `check-ignore` of nothing ignored, `diff --quiet` with
/// changes.
fn answers_no(line: &str, code: Option<i32>) -> bool {
  code == Some(1) &&
    line.starts_with("git ") &&
    [
      " config --get",
      " config get",
      " check-ignore",
      " --quiet",
      " --exit-code",
      " merge-base --is-ancestor"
    ]
    .iter()
    .any(|w| line.contains(w))
}

static SEARCH_PATH: std::sync::OnceLock<std::ffi::OsString> = std::sync::OnceLock::new();

/// The `PATH` every command run through this crate gets, so programs in tool
/// managers' folders (mise, asdf, `~/.local/bin`) are found even when gitux was
/// started from a desktop launcher. Set once, at startup; later calls are
/// ignored.
pub fn set_search_path(path: std::ffi::OsString) {
  SEARCH_PATH.set(path).ok();
}

/// Gives `cmd` the search path, unless it sets its own `PATH`. On Unix the
/// program itself is then looked up on it too.
fn prepare(cmd: &mut Command) {
  let own = cmd.get_envs().any(|(k, _)| k == "PATH");
  if let (Some(p), false) = (SEARCH_PATH.get(), own) {
    cmd.env("PATH", p);
  }
}

/// Runs `cmd` to completion like [`Command::output`], recording it.
pub fn output(kind: Kind, cmd: &mut Command) -> std::io::Result<Output> {
  prepare(cmd);
  let started = Instant::now();
  let result = cmd.output();
  command(kind, cmd, started, &result);
  result
}

/// Spawns `cmd`, writes `input` to its stdin (piped by the caller) and waits
/// for it, recording it like [`output`].
pub fn output_with_input(
  kind: Kind, cmd: &mut Command, input: Option<&[u8]>
) -> std::io::Result<Output> {
  use std::io::Write;
  prepare(cmd);
  let started = Instant::now();
  let result = cmd.spawn().and_then(|mut child| {
    if let (Some(bytes), Some(mut pipe)) = (input, child.stdin.take()) {
      pipe.write_all(bytes)?;
    }
    child.wait_with_output()
  });
  command(kind, cmd, started, &result);
  result
}

/// Starts `cmd` without waiting for it (an editor, a browser), recording
/// whether it started.
pub fn launch(kind: Kind, cmd: &mut Command) -> std::io::Result<()> {
  prepare(cmd);
  let started = Instant::now();
  let (line, cwd) = describe(cmd);
  match cmd.spawn() {
    Ok(_) => {
      record(kind, line, cwd, started, Outcome::Ok, "");
      Ok(())
    }
    Err(e) => {
      record(
        kind,
        line,
        cwd,
        started,
        Outcome::Error(e.to_string()),
        &e.to_string()
      );
      Err(e)
    }
  }
}

/// [`output`] as a method, for the end of a `Command` builder chain.
pub trait Logged {
  fn logged_output(&mut self, kind: Kind) -> std::io::Result<Output>;
}

impl Logged for Command {
  fn logged_output(&mut self, kind: Kind) -> std::io::Result<Output> {
    output(kind, self)
  }
}

/// Records an HTTP request: `status` is its HTTP status, or `Err` with why it
/// got none; `detail` is what a failed one said (never the body of a good one).
pub fn http(method: &str, url: &str, started: Instant, status: Result<u16, String>, detail: &str) {
  let line = format!("{method} {}", redact(url));
  match status {
    Ok(code) if (200..400).contains(&code) => {
      record(Kind::Http, line, None, started, Outcome::Ok, "")
    }
    Ok(code) => record(
      Kind::Http,
      line,
      None,
      started,
      Outcome::Failed(format!("HTTP {code}")),
      detail
    ),
    Err(e) => record(
      Kind::Http,
      line,
      None,
      started,
      Outcome::Error(e.clone()),
      &e
    )
  }
}

/// The operation a GraphQL request body names: `query PullRequests(` gives
/// `PullRequests`.
pub fn graphql_operation(body: &str) -> Option<&str> {
  let at = body.find("query ").or_else(|| body.find("mutation "))?;
  let rest = &body[at..];
  let rest = &rest[rest.find(' ')? + 1..];
  let name = rest
    .split(|c: char| !(c.is_alphanumeric() || c == '_'))
    .next()?;
  (!name.is_empty()).then_some(name)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
  use super::*;

  #[cfg(unix)]
  #[test]
  fn programs_in_the_search_path_are_found() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("gitux-log-shims-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let tool = dir.join("gitux-fake-tool");
    std::fs::write(&tool, "#!/bin/sh\necho found\n").unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut dirs: Vec<_> = std::env::var_os("PATH")
      .map(|p| std::env::split_paths(&p).collect())
      .unwrap_or_default();
    dirs.push(dir.clone());
    set_search_path(std::env::join_paths(dirs).unwrap());
    let out = output(Kind::Cli, &mut Command::new("gitux-fake-tool")).unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "found");
    std::fs::remove_dir_all(dir).ok();
  }

  #[test]
  fn urls_lose_their_password() {
    assert_eq!(
      redact("https://me:ghp_secret@github.com/a/b.git"),
      "https://***@github.com/a/b.git"
    );
    assert_eq!(redact("https://github.com/a/b"), "https://github.com/a/b");
    assert_eq!(redact("git@github.com:a/b.git"), "git@github.com:a/b.git");
  }

  #[test]
  fn commands_read_as_shell_lines_with_their_folder_apart() {
    let mut cmd = Command::new("/usr/bin/git");
    cmd.args([
      "-C",
      "/work/app",
      "commit",
      "-m",
      "it's done",
      "https://u:p@h/x"
    ]);
    let (line, cwd) = describe(&cmd);
    assert_eq!(line, r"git commit -m 'it'\''s done' 'https://***@h/x'");
    assert_eq!(cwd.as_deref(), Some("/work/app"));
  }

  #[test]
  fn records_exits_and_failures_and_keeps_the_newest() {
    let before = version();
    let mut ok = Command::new("sh");
    ok.args(["-c", "echo out; echo note >&2"]);
    output(Kind::Cli, &mut ok).unwrap();
    let mut bad = Command::new("sh");
    bad.args(["-c", "echo nope >&2; exit 3"]);
    output(Kind::Cli, &mut bad).unwrap();
    assert!(version() > before);
    let log = entries();
    let ok = log
      .iter()
      .rev()
      .find(|e| e.command.contains("echo out"))
      .unwrap();
    assert_eq!(
      (&ok.outcome, ok.output.as_str()),
      (&Outcome::Ok, "note"),
      "stderr only"
    );
    assert!(answers_no("git config --get core.sshCommand", Some(1)));
    assert!(!answers_no("git config --get core.sshCommand", Some(128)));
    assert!(!answers_no("git push", Some(1)));
    let bad = log
      .iter()
      .rev()
      .find(|e| e.command.contains("exit 3"))
      .unwrap();
    assert_eq!(bad.outcome, Outcome::Failed("exit 3".into()));
    assert_eq!(bad.output, "nope");
  }
}
