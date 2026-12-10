//! Plain, forge-neutral types: what a pull request, an issue or a CI check is,
//! with nothing GitHub-specific in them but the words GitHub uses.
//!
//! These are meant to merge with the GitLab integration's (merge requests,
//! pipelines and jobs) into a shared `gitux-forge` crate behind one `Forge`
//! trait (see [`crate::Forge`]); until then each forge crate carries its own
//! copy of the same shapes.

use std::collections::HashMap;

/// Whether a pull request is still open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrState {
  Open,
  Closed,
  Merged
}

/// A CI rollup: the worst state of every check on a commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CheckState {
  /// Every check passed (or was skipped or neutral).
  Success,
  /// Something is queued or still running, and nothing has failed yet.
  Pending,
  /// A check failed, errored, timed out or was cancelled.
  Failure
}

impl CheckState {
  /// Folds many states into one: any failure fails, else anything pending is
  /// pending.
  pub fn rollup(states: impl IntoIterator<Item = CheckState>) -> Option<CheckState> {
    states.into_iter().max()
  }

  pub fn label(self) -> &'static str {
    match self {
      CheckState::Success => "Checks passed",
      CheckState::Pending => "Checks running",
      CheckState::Failure => "Checks failed"
    }
  }
}

/// Where a pull request's review stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewState {
  Approved,
  ChangesRequested,
  /// Reviews are required and none approve it yet.
  ReviewRequired,
  /// One reviewer left comments without a verdict.
  Commented
}

impl ReviewState {
  pub fn label(self) -> &'static str {
    match self {
      ReviewState::Approved => "Approved",
      ReviewState::ChangesRequested => "Changes requested",
      ReviewState::ReviewRequired => "Review required",
      ReviewState::Commented => "Commented"
    }
  }
}

/// A pull request as lists show it. GitLab's merge request maps field for
/// field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequest {
  pub number: u64,
  pub title: String,
  /// The author's login.
  pub author: String,
  pub state: PrState,
  pub draft: bool,
  /// The branch it brings in, as named on its own repository.
  pub head: String,
  /// The commit the branch points at, when known.
  pub head_sha: Option<String>,
  /// `owner/repo` the head branch lives on, when it's a fork.
  pub head_repo: Option<String>,
  /// The branch it merges into.
  pub base: String,
  /// The pull request's page.
  pub url: String,
  /// Its head commit's CI rollup; `None` when it has no checks.
  pub checks: Option<CheckState>,
  pub review_state: Option<ReviewState>,
  /// When it last changed, as an RFC 3339 timestamp.
  pub updated: String
}

/// One CI check on a commit: a check run or a commit status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckRun {
  pub name: String,
  pub state: CheckState,
  /// How it ended (`success`, `failure`, `skipped`…) or where it is (`queued`,
  /// `in_progress`).
  pub detail: String,
  pub url: Option<String>,
  /// When it started and finished, in Unix seconds; a status (rather than a
  /// check run) has neither.
  pub started: Option<i64>,
  pub finished: Option<i64>
}

impl CheckRun {
  /// How long it ran, or has been running by `now` (Unix seconds).
  pub fn elapsed(&self, now: i64) -> Option<i64> {
    let start = self.started?;
    Some((self.finished.unwrap_or(now) - start).max(0))
  }
}

/// One reviewer's latest verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
  pub author: String,
  pub state: ReviewState,
  pub submitted: String
}

/// A commit in a pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrCommit {
  pub sha: String,
  pub summary: String,
  pub author: String
}

/// Everything the detail pane shows about one pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestDetail {
  pub pr: PullRequest,
  /// The description, as Markdown source.
  pub body: String,
  pub checks: Vec<CheckRun>,
  pub reviews: Vec<Review>,
  pub commits: Vec<PrCommit>
}

/// An open issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
  pub number: u64,
  pub title: String,
  pub author: String,
  pub labels: Vec<String>,
  pub url: String,
  pub updated: String
}

/// What a new pull request is made from.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NewPullRequest {
  pub title: String,
  pub body: String,
  /// The branch on the remote to merge from.
  pub head: String,
  pub base: String,
  pub draft: bool
}

/// CI rollups for commits, by full id.
pub type CommitChecks = HashMap<String, CheckState>;

/// Something on the forge's website.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebTarget<'a> {
  Repository,
  Commit(&'a str),
  Branch(&'a str),
  /// A file at a revision (a branch or commit id).
  File {
    rev: &'a str,
    path: &'a str
  },
  PullRequest(u64),
  /// The page that starts a pull request from `head` into `base`.
  Compare {
    base: &'a str,
    head: &'a str
  }
}
