//! A token borrowed from the `glab` CLI, or `GITLAB_TOKEN`. gitux stores none,
//! and never logs or shows one: [`Token`]'s `Debug` prints a placeholder and it
//! has no `Display`.

use std::path::PathBuf;
use std::process::{Command, Stdio};

use gitux_log::Logged;

/// An API token. Read it only to put it in a request header.
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl Token {
  pub fn new(s: impl Into<String>) -> Self {
    Token(s.into())
  }

  /// The secret itself, for the `Authorization` header.
  pub fn expose(&self) -> &str {
    &self.0
  }
}

impl std::fmt::Debug for Token {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.write_str("Token(<redacted>)")
  }
}

/// The token for `host` (without a port): `glab config get token --host`,
/// which every glab answers (from its keyring too), then `glab auth token`,
/// which only some versions have, then `GITLAB_TOKEN`. Blocks while `glab`
/// runs.
pub fn token(host: &str) -> Option<Token> {
  let tries: [&[&str]; 2] = [
    &["config", "get", "token", "--host", host],
    &["auth", "token", "--hostname", host]
  ];
  for args in tries {
    if let Some(t) = run_glab(args) {
      return Some(t);
    }
  }
  std::env::var("GITLAB_TOKEN")
    .ok()
    .map(|t| t.trim().to_string())
    .filter(|t| !t.is_empty())
    .map(Token)
}

/// `glab`'s answer, when it ran, succeeded and printed something. Its stderr is
/// dropped: it can echo configuration.
fn run_glab(args: &[&str]) -> Option<Token> {
  let out = Command::new("glab")
    .args(args)
    .stdin(Stdio::null())
    .stderr(Stdio::null())
    .logged_output(gitux_log::Kind::Cli)
    .ok()?;
  if !out.status.success() {
    return None;
  }
  let t = String::from_utf8(out.stdout).ok()?;
  let t = t.trim();
  // An answer with spaces is a message, not a token.
  (!t.is_empty() && !t.contains(char::is_whitespace)).then(|| Token(t.to_string()))
}

/// Where `glab` keeps its configuration: `$GLAB_CONFIG_DIR`, else
/// `$XDG_CONFIG_HOME/glab-cli`, else `~/.config/glab-cli` (`%APPDATA%\glab-cli`
/// on Windows).
pub fn glab_config_path() -> Option<PathBuf> {
  if let Some(d) = std::env::var_os("GLAB_CONFIG_DIR") {
    return Some(PathBuf::from(d).join("config.yml"));
  }
  // glab uses the system's config folder: `%AppData%` on Windows.
  let base = if cfg!(windows) {
    std::env::var_os("APPDATA").map(PathBuf::from)?
  } else {
    std::env::var_os("XDG_CONFIG_HOME")
      .map(PathBuf::from)
      .or_else(|| std::env::home_dir().map(|h| h.join(".config")))?
  };
  Some(base.join("glab-cli").join("config.yml"))
}

/// The hosts `glab` is configured for, so self-hosted GitLabs are recognised.
/// Empty when there is no configuration. Reads a file; no tokens leave this
/// function.
pub fn glab_hosts() -> Vec<String> {
  glab_config_path()
    .and_then(|p| std::fs::read_to_string(p).ok())
    .map(|t| hosts_in_config(&t))
    .unwrap_or_default()
}

/// The servers whose SSH hostname `glab` was told differs from their own
/// (its per-host `ssh_host`), as (SSH host, host) pairs. Reads a file; no
/// tokens leave this function.
pub fn glab_ssh_hosts() -> Vec<(String, String)> {
  glab_config_path()
    .and_then(|p| std::fs::read_to_string(p).ok())
    .map(|t| ssh_hosts_in_config(&t))
    .unwrap_or_default()
}

/// The per-host `ssh_host` values under `hosts:` in a glab config.yml, as (SSH
/// host, host); hosts that leave it empty or name themselves are skipped.
pub fn ssh_hosts_in_config(yaml: &str) -> Vec<(String, String)> {
  let mut out = Vec::new();
  let mut inside = false;
  let mut level: Option<usize> = None;
  let mut host: Option<String> = None;
  for line in yaml.lines() {
    let body = line.trim_start();
    if body.is_empty() || body.starts_with('#') {
      continue;
    }
    let indent = line.len() - body.len();
    if indent == 0 {
      inside = body.trim_end() == "hosts:";
      level = None;
      host = None;
      continue;
    }
    if !inside {
      continue;
    }
    let at = *level.get_or_insert(indent);
    let unquote = |s: &str| s.trim().trim_matches(|c| c == '"' || c == '\'').to_string();
    if indent == at {
      host = body.trim_end().strip_suffix(':').map(unquote);
    } else if indent > at &&
      let (Some(h), Some(v)) = (&host, body.strip_prefix("ssh_host:"))
    {
      let v = unquote(v.split(" #").next().unwrap_or_default());
      if !v.is_empty() && !v.eq_ignore_ascii_case(h) {
        out.push((v.to_lowercase(), h.to_lowercase()));
      }
    }
  }
  out
}

/// The keys under `hosts:` in a `glab` config.yml, read without a YAML parser:
/// the lines one level in under `hosts:` that end in a colon.
pub fn hosts_in_config(yaml: &str) -> Vec<String> {
  let mut out = Vec::new();
  let mut inside = false;
  let mut level: Option<usize> = None;
  for line in yaml.lines() {
    let body = line.trim_start();
    if body.is_empty() || body.starts_with('#') {
      continue;
    }
    let indent = line.len() - body.len();
    if indent == 0 {
      inside = body.trim_end() == "hosts:";
      level = None;
      continue;
    }
    if !inside {
      continue;
    }
    let level = *level.get_or_insert(indent);
    if indent == level &&
      let Some(key) = body.trim_end().strip_suffix(':')
    {
      let key = key.trim().trim_matches(|c| c == '"' || c == '\'');
      if !key.is_empty() {
        out.push(key.to_string());
      }
    }
  }
  out
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn ssh_hosts_come_from_glab_s_config() {
    let yaml = "git_protocol: ssh\nhosts:\n    gitlab.com:\n        api_host: gitlab.com\n        \
                # Alternate hostname\n        ssh_host:\n    lab.vzt.gay:\n        ssh_host: \
                git.vzt.gay\n        user: me\n    self.example:\n        ssh_host: self.example\n";
    assert_eq!(
      ssh_hosts_in_config(yaml),
      [("git.vzt.gay".to_string(), "lab.vzt.gay".to_string())]
    );
  }

  #[test]
  fn tokens_never_print() {
    let t = Token::new("glpat-secret");
    assert_eq!(format!("{t:?}"), "Token(<redacted>)");
    assert_eq!(t.expose(), "glpat-secret");
  }

  #[test]
  fn reads_the_hosts_glab_knows() {
    let yaml = "\
git_protocol: ssh
editor:
hosts:
    gitlab.com:
        token: glpat-aaa
        api_host: gitlab.com
        user: me
    \"code.corp.example\":
        token: glpat-bbb
        api_protocol: https
    # a comment
    git.lab.internal:
        user: me
no_prompt: false
aliases:
    ci:
        x: y
";
    assert_eq!(
      hosts_in_config(yaml),
      ["gitlab.com", "code.corp.example", "git.lab.internal"]
    );
    assert!(hosts_in_config("editor: vim\n").is_empty());
  }
}
