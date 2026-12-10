//! Finding a token without storing one: `gh`'s, else `GH_TOKEN` or
//! `GITHUB_TOKEN`.

use std::fmt;
use std::process::{Command, Stdio};

use gitux_log::Logged;

/// An API token. It never prints: `Debug` and `Display` show a placeholder, and
/// the only way to the value is [`Token::secret`], which the transport calls to
/// set the header.
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl Token {
  pub fn new(value: impl Into<String>) -> Option<Token> {
    let v = value.into().trim().to_string();
    (!v.is_empty()).then_some(Token(v))
  }

  /// The token itself, for the `Authorization` header and nothing else.
  pub(crate) fn secret(&self) -> &str {
    &self.0
  }
}

impl fmt::Debug for Token {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str("Token(…)")
  }
}

impl fmt::Display for Token {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str("…")
  }
}

/// Where a token came from, for the status line ("Signed in with gh").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenSource {
  Gh,
  Env(&'static str)
}

/// The token for `host`: `gh auth token --hostname host` when `gh` is installed
/// and signed in, else `GH_TOKEN`, else `GITHUB_TOKEN` (the variables only for
/// github.com, or for an Enterprise host when
/// `GH_ENTERPRISE_TOKEN`/`GITHUB_ENTERPRISE_TOKEN` is unset, as `gh`
/// reads them). `None` when there's none: the caller shows "Sign in with `gh
/// auth login`".
pub fn find_token(host: &str) -> Option<(Token, TokenSource)> {
  if let Some(t) = gh_token(host) {
    return Some((t, TokenSource::Gh));
  }
  let names: &[&'static str] = if host == "github.com" {
    &["GH_TOKEN", "GITHUB_TOKEN"]
  } else {
    &[
      "GH_ENTERPRISE_TOKEN",
      "GITHUB_ENTERPRISE_TOKEN",
      "GH_TOKEN",
      "GITHUB_TOKEN"
    ]
  };
  names.iter().find_map(|&n| {
    std::env::var(n)
      .ok()
      .and_then(Token::new)
      .map(|t| (t, TokenSource::Env(n)))
  })
}

fn gh_token(host: &str) -> Option<Token> {
  let out = Command::new("gh")
    .args(["auth", "token", "--hostname", host])
    .stdin(Stdio::null())
    .stderr(Stdio::null())
    .logged_output(gitux_log::Kind::Cli)
    .ok()?;
  if !out.status.success() {
    return None;
  }
  Token::new(String::from_utf8(out.stdout).ok()?)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn a_token_never_prints() {
    let t = Token::new("  ghp_abcdef123456\n").unwrap_or_else(|| unreachable!());
    assert_eq!(t.secret(), "ghp_abcdef123456");
    let shown = format!("{t} {t:?} {:?}", Some(&t));
    assert!(!shown.contains("ghp_"), "{shown}");
    assert!(Token::new("  \n").is_none());
  }
}
