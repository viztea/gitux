//! GitHub for gitux: pull requests, issues and CI checks for a repository whose
//! remote is on github.com or a GitHub Enterprise host.
//!
//! - [`remote`] reads `owner/repo` from a remote URL, ssh or https.
//! - [`auth`] finds a token without storing one: `gh auth token`, else
//!   `GH_TOKEN`/`GITHUB_TOKEN`.
//! - [`GitHub`] talks to the API over a [`Transport`]: [`HttpTransport`]
//!   (blocking ureq; call it off the UI thread) or, in tests,
//!   [`FixtureTransport`] with recorded JSON from [`fixtures`].
//! - [`checkout`] fetches and checks out a pull request's head with the git
//!   CLI.
//!
//! The types in [`types`] and the [`Forge`] trait are deliberately
//! forge-neutral: they are meant to merge with the GitLab integration's into a
//! shared `gitux-forge` crate, where `Forge` becomes the one trait both
//! implement (a pull request is GitLab's merge request, a check run its
//! pipeline job, `pull/N/head` its `merge-requests/N/head`).

pub mod account;
pub mod auth;
pub mod checkout;
pub mod fixtures;
mod github;
pub mod remote;
mod transport;
pub mod types;

use std::sync::Arc;

pub use account::{Account, CreatedRepository, NewRepository, Owner, account, prefers_ssh};
pub use auth::{Token, TokenSource, find_token};
pub use checkout::checkout_pull_request;
pub use github::{GitHub, web_url};
pub use remote::{ForgeRemote, detect, gh_hosts, parse_remote};
pub use transport::{FixtureTransport, HttpTransport, Method, Transport};
pub use types::*;

/// Something a forge request can fail with. None of them carries the token.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
  #[error("GitHub turned the token down. Sign in again with `gh auth login`.")]
  Unauthorized,
  #[error("{0} isn't on GitHub, or this account can't see it")]
  NotFound(String),
  #[error("GitHub: {message}")]
  Http { status: u16, message: String },
  #[error("Can't reach GitHub: {0}")]
  Network(String),
  #[error("Unexpected reply from GitHub ({0})")]
  Json(String),
  #[error("{0}")]
  Git(String)
}

impl Error {
  /// The error for a failed response: its `message`, and the first of its
  /// `errors` when GitHub explains (a 422 says "A pull request already exists
  /// for …" there).
  pub fn from_status(status: u16, body: &str) -> Error {
    if status == 401 {
      return Error::Unauthorized;
    }
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    let mut message = v
      .get("message")
      .and_then(|m| m.as_str())
      .unwrap_or("request failed")
      .to_string();
    if let Some(detail) = v
      .get("errors")
      .and_then(|e| e.get(0))
      .and_then(|e| e.get("message"))
      .and_then(|m| m.as_str())
    {
      message = format!("{message}: {detail}");
    }
    Error::Http { status, message: format!("{message} ({status})") }
  }
}

/// The open pull requests, and the branch new ones go into by default.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Listing {
  pub default_branch: Option<String>,
  pub pull_requests: Vec<PullRequest>
}

/// What gitux asks of a forge. Every call blocks on the network: run it off the
/// UI thread.
///
/// Meant to become the shared `gitux-forge` trait, implemented by GitLab's
/// client too.
pub trait Forge: Send + Sync {
  /// The forge's name as menus say it: "Open on GitHub".
  fn name(&self) -> &'static str;
  fn remote(&self) -> &ForgeRemote;
  fn listing(&self) -> Result<Listing, Error>;
  fn pull_request(&self, number: u64) -> Result<PullRequestDetail, Error>;
  fn issues(&self) -> Result<Vec<Issue>, Error>;
  /// CI rollups for the latest commits reachable from `rev` (a branch or
  /// commit).
  fn commit_checks(&self, rev: &str) -> Result<CommitChecks, Error>;
  /// Every check run and status on commit `sha`, with timings.
  fn commit_runs(&self, sha: &str) -> Result<Vec<CheckRun>, Error>;
  /// Opens a pull request. This acts on the real repository: only call it from
  /// a dialog the user confirmed.
  fn create_pull_request(&self, new: &NewPullRequest) -> Result<PullRequest, Error>;
  fn web_url(&self, target: &WebTarget) -> String;
  /// The ref a pull request's head can be fetched from on the forge's remote.
  fn head_ref(&self, number: u64) -> String;
}

/// A client for `remote` with the signed-in user's token, or `None` with no
/// token. Runs `gh`: call it off the UI thread.
pub fn connect(remote: ForgeRemote) -> Option<(Arc<dyn Forge>, TokenSource)> {
  let (token, source) = find_token(&remote.host)?;
  Some((
    Arc::new(GitHub::new(
      remote.clone(),
      HttpTransport::new(remote, token)
    )),
    source
  ))
}
