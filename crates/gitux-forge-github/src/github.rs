//! The GitHub client: GraphQL for the lists (one request brings every open pull
//! request with its CI and review rollups), REST for one pull request's details
//! and for creating one.

use serde::Deserialize;
use serde_json::json;

use crate::transport::{Method, Transport};
use crate::types::*;
use crate::{Error, Forge, ForgeRemote, Listing};

/// GitHub, for one repository, over `T`.
pub struct GitHub<T: Transport> {
  remote: ForgeRemote,
  transport: T
}

impl<T: Transport> GitHub<T> {
  pub fn new(remote: ForgeRemote, transport: T) -> Self {
    GitHub { remote, transport }
  }

  pub fn transport(&self) -> &T {
    &self.transport
  }

  fn repo_path(&self) -> String {
    format!("/repos/{}/{}", self.remote.owner, self.remote.repo)
  }

  fn get<D: for<'de> Deserialize<'de>>(&self, path: &str) -> Result<D, Error> {
    let text = self.transport.send(Method::Get, path, None)?;
    serde_json::from_str(&text).map_err(|e| Error::Json(format!("{path}: {e}")))
  }

  /// Runs a GraphQL query with `owner` and `repo` set, plus `extra` variables,
  /// and returns its `data.repository`.
  fn graphql<D: for<'de> Deserialize<'de>>(
    &self, query: &str, extra: serde_json::Value
  ) -> Result<D, Error> {
    let mut vars = json!({ "owner": self.remote.owner, "repo": self.remote.repo });
    if let (Some(v), serde_json::Value::Object(more)) = (vars.as_object_mut(), extra) {
      v.extend(more);
    }
    let body = json!({ "query": query, "variables": vars }).to_string();
    let text = self.transport.send(Method::Post, "graphql", Some(&body))?;
    let reply: GqlReply<D> =
      serde_json::from_str(&text).map_err(|e| Error::Json(format!("graphql: {e}")))?;
    if let Some(e) = reply.errors.and_then(|es| es.into_iter().next()) {
      return Err(Error::Http { status: 200, message: e.message });
    }
    reply
      .data
      .and_then(|d| d.repository)
      .ok_or(Error::NotFound(self.remote.slug()))
  }
}

const LIST_QUERY: &str = "query PullRequests($owner: String!, $repo: String!) {
  repository(owner: $owner, name: $repo) {
    defaultBranchRef { name }
    pullRequests(states: OPEN, first: 50, orderBy: {field: UPDATED_AT, direction: DESC}) {
      nodes {
        number title url isDraft state updatedAt
        author { login }
        headRefName headRefOid baseRefName
        headRepository { nameWithOwner }
        reviewDecision
        commits(last: 1) { nodes { commit { statusCheckRollup { state } } } }
      }
    }
  }
}";

const CHECKS_QUERY: &str = "query CommitChecks($owner: String!, $repo: String!, $rev: String!) {
  repository(owner: $owner, name: $repo) {
    object(expression: $rev) {
      ... on Commit { history(first: 100) { nodes { oid statusCheckRollup { state } } } }
    }
  }
}";

impl<T: Transport> Forge for GitHub<T> {
  fn name(&self) -> &'static str {
    "GitHub"
  }

  fn remote(&self) -> &ForgeRemote {
    &self.remote
  }

  fn listing(&self) -> Result<Listing, Error> {
    let repo: GqlListRepo = self.graphql(LIST_QUERY, json!({}))?;
    let slug = self.remote.slug();
    let pull_requests = repo
      .pull_requests
      .nodes
      .into_iter()
      .map(|n| n.into_pr(&slug))
      .collect();
    Ok(Listing {
      default_branch: repo.default_branch_ref.map(|r| r.name),
      pull_requests
    })
  }

  fn pull_request(&self, number: u64) -> Result<PullRequestDetail, Error> {
    let base = self.repo_path();
    let raw: RestPull = self.get(&format!("{base}/pulls/{number}"))?;
    let sha = raw.head.sha.clone();
    let checks = self.commit_runs(&sha)?;
    let reviews: Vec<RestReview> =
      self.get(&format!("{base}/pulls/{number}/reviews?per_page=100"))?;
    let commits: Vec<RestPrCommit> =
      self.get(&format!("{base}/pulls/{number}/commits?per_page=100"))?;

    let reviews = latest_reviews(reviews);
    let body = raw.body.clone().unwrap_or_default();
    let mut pr = raw.into_pr(&self.remote.slug());
    pr.checks = CheckState::rollup(checks.iter().map(|c| c.state));
    pr.review_state = review_rollup(&reviews);
    let commits = commits
      .into_iter()
      .map(|c| PrCommit {
        summary: c
          .commit
          .message
          .lines()
          .next()
          .unwrap_or_default()
          .to_string(),
        author: c.author.map(|a| a.login).unwrap_or(c.commit.author.name),
        sha: c.sha
      })
      .collect();
    Ok(PullRequestDetail { pr, body, checks, reviews, commits })
  }

  fn issues(&self) -> Result<Vec<Issue>, Error> {
    let raw: Vec<RestIssue> = self.get(&format!(
      "{}/issues?state=open&per_page=50",
      self.repo_path()
    ))?;
    // The issues endpoint lists pull requests too; they carry a `pull_request`
    // key.
    Ok(
      raw
        .into_iter()
        .filter(|i| i.pull_request.is_none())
        .map(|i| Issue {
          number: i.number,
          title: i.title,
          author: i.user.login,
          labels: i.labels.into_iter().map(|l| l.name).collect(),
          url: i.html_url,
          updated: i.updated_at
        })
        .collect()
    )
  }

  fn commit_checks(&self, rev: &str) -> Result<CommitChecks, Error> {
    let repo: GqlChecksRepo = self.graphql(CHECKS_QUERY, json!({ "rev": rev }))?;
    let nodes = repo
      .object
      .and_then(|o| o.history)
      .map(|h| h.nodes)
      .unwrap_or_default();
    Ok(
      nodes
        .into_iter()
        .filter_map(|n| Some((n.oid, rollup_state(&n.status_check_rollup?.state))))
        .collect()
    )
  }

  fn commit_runs(&self, sha: &str) -> Result<Vec<CheckRun>, Error> {
    let base = self.repo_path();
    let runs: RestCheckRuns = self.get(&format!("{base}/commits/{sha}/check-runs?per_page=100"))?;
    let statuses: RestCombinedStatus = self.get(&format!("{base}/commits/{sha}/status"))?;
    let mut checks: Vec<CheckRun> = runs
      .check_runs
      .into_iter()
      .map(RestCheckRun::into_check)
      .collect();
    checks.extend(statuses.statuses.into_iter().map(RestStatus::into_check));
    Ok(checks)
  }

  fn create_pull_request(&self, new: &NewPullRequest) -> Result<PullRequest, Error> {
    let body = json!({
        "title": new.title,
        "body": new.body,
        "head": new.head,
        "base": new.base,
        "draft": new.draft,
    })
    .to_string();
    let text = self.transport.send(
      Method::Post,
      &format!("{}/pulls", self.repo_path()),
      Some(&body)
    )?;
    let raw: RestPull =
      serde_json::from_str(&text).map_err(|e| Error::Json(format!("create: {e}")))?;
    Ok(raw.into_pr(&self.remote.slug()))
  }

  fn web_url(&self, target: &WebTarget) -> String {
    web_url(&self.remote, target)
  }

  fn head_ref(&self, number: u64) -> String {
    format!("pull/{number}/head")
  }
}

/// `target`'s page on `remote`'s website. Needs no token, so it works signed
/// out.
pub fn web_url(remote: &ForgeRemote, target: &WebTarget) -> String {
  let base = remote.web_url();
  match target {
    WebTarget::Repository => base,
    WebTarget::Commit(id) => format!("{base}/commit/{id}"),
    WebTarget::Branch(b) => format!("{base}/tree/{}", encode_path(b)),
    WebTarget::File { rev, path } => {
      format!("{base}/blob/{}/{}", encode_path(rev), encode_path(path))
    }
    WebTarget::PullRequest(n) => format!("{base}/pull/{n}"),
    WebTarget::Compare { base: b, head } => format!(
      "{base}/compare/{}...{}?expand=1",
      encode_path(b),
      encode_path(head)
    )
  }
}

/// Percent-encodes what can't stand in a URL path, keeping the slashes.
fn encode_path(s: &str) -> String {
  let mut out = String::with_capacity(s.len());
  for b in s.bytes() {
    if b.is_ascii_alphanumeric() || b"/-_.~+@".contains(&b) {
      out.push(b as char);
    } else {
      out.push_str(&format!("%{b:02X}"));
    }
  }
  out
}

fn rollup_state(s: &str) -> CheckState {
  match s {
    "SUCCESS" => CheckState::Success,
    "PENDING" | "EXPECTED" => CheckState::Pending,
    _ => CheckState::Failure
  }
}

fn review_decision(s: &str) -> Option<ReviewState> {
  match s {
    "APPROVED" => Some(ReviewState::Approved),
    "CHANGES_REQUESTED" => Some(ReviewState::ChangesRequested),
    "REVIEW_REQUIRED" => Some(ReviewState::ReviewRequired),
    _ => None
  }
}

/// Each reviewer's last verdict, in the order they first reviewed. A plain
/// comment after an approval doesn't take the approval back, as on GitHub.
fn latest_reviews(raw: Vec<RestReview>) -> Vec<Review> {
  let mut out: Vec<Review> = Vec::new();
  for r in raw {
    let state = match r.state.as_str() {
      "APPROVED" => ReviewState::Approved,
      "CHANGES_REQUESTED" => ReviewState::ChangesRequested,
      "COMMENTED" => ReviewState::Commented,
      _ => continue
    };
    let author = r.user.map(|u| u.login).unwrap_or_default();
    let review = Review {
      author: author.clone(),
      state,
      submitted: r.submitted_at.unwrap_or_default()
    };
    match out.iter_mut().find(|x| x.author == author) {
      Some(x) if state != ReviewState::Commented => *x = review,
      Some(_) => {}
      None => out.push(review)
    }
  }
  out
}

fn review_rollup(reviews: &[Review]) -> Option<ReviewState> {
  [
    ReviewState::ChangesRequested,
    ReviewState::Approved,
    ReviewState::Commented
  ]
  .into_iter()
  .find(|s| reviews.iter().any(|r| r.state == *s))
}

// The wire formats, only the fields gitux reads.

#[derive(Deserialize)]
struct GqlReply<D> {
  data: Option<GqlData<D>>,
  errors: Option<Vec<GqlError>>
}

#[derive(Deserialize)]
struct GqlData<D> {
  repository: Option<D>
}

#[derive(Deserialize)]
struct GqlError {
  message: String
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlListRepo {
  default_branch_ref: Option<GqlName>,
  pull_requests: GqlNodes<GqlPull>
}

#[derive(Deserialize)]
struct GqlName {
  name: String
}

#[derive(Deserialize)]
struct GqlNodes<N> {
  nodes: Vec<N>
}

#[derive(Deserialize)]
struct GqlLogin {
  login: String
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlPull {
  number: u64,
  title: String,
  url: String,
  is_draft: bool,
  state: String,
  updated_at: String,
  author: Option<GqlLogin>,
  head_ref_name: String,
  head_ref_oid: Option<String>,
  base_ref_name: String,
  head_repository: Option<GqlNameWithOwner>,
  review_decision: Option<String>,
  commits: GqlNodes<GqlPullCommit>
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlNameWithOwner {
  name_with_owner: String
}

#[derive(Deserialize)]
struct GqlPullCommit {
  commit: GqlRollupHolder
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlRollupHolder {
  status_check_rollup: Option<GqlRollup>
}

#[derive(Deserialize)]
struct GqlRollup {
  state: String
}

impl GqlPull {
  fn into_pr(self, slug: &str) -> PullRequest {
    let checks = self
      .commits
      .nodes
      .last()
      .and_then(|c| c.commit.status_check_rollup.as_ref())
      .map(|r| rollup_state(&r.state));
    PullRequest {
      number: self.number,
      title: self.title,
      author: self
        .author
        .map(|a| a.login)
        .unwrap_or_else(|| "ghost".into()),
      state: match self.state.as_str() {
        "MERGED" => PrState::Merged,
        "CLOSED" => PrState::Closed,
        _ => PrState::Open
      },
      draft: self.is_draft,
      head: self.head_ref_name,
      head_sha: self.head_ref_oid,
      head_repo: self
        .head_repository
        .map(|r| r.name_with_owner)
        .filter(|r| !r.eq_ignore_ascii_case(slug)),
      base: self.base_ref_name,
      url: self.url,
      checks,
      review_state: self.review_decision.as_deref().and_then(review_decision),
      updated: self.updated_at
    }
  }
}

#[derive(Deserialize)]
struct GqlChecksRepo {
  object: Option<GqlCommitObject>
}

#[derive(Deserialize)]
struct GqlCommitObject {
  history: Option<GqlNodes<GqlHistoryNode>>
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlHistoryNode {
  oid: String,
  status_check_rollup: Option<GqlRollup>
}

#[derive(Deserialize)]
struct RestUser {
  login: String
}

#[derive(Deserialize)]
struct RestRef {
  #[serde(rename = "ref")]
  name: String,
  sha: String,
  repo: Option<RestRepo>
}

#[derive(Deserialize)]
struct RestRepo {
  full_name: String
}

#[derive(Deserialize)]
struct RestPull {
  number: u64,
  title: String,
  body: Option<String>,
  state: String,
  #[serde(default)]
  draft: bool,
  #[serde(default)]
  merged_at: Option<String>,
  user: Option<RestUser>,
  head: RestRef,
  base: RestRef,
  html_url: String,
  updated_at: String
}

impl RestPull {
  fn into_pr(self, slug: &str) -> PullRequest {
    PullRequest {
      number: self.number,
      title: self.title,
      author: self.user.map(|u| u.login).unwrap_or_else(|| "ghost".into()),
      state: match (self.state.as_str(), self.merged_at.is_some()) {
        (_, true) => PrState::Merged,
        ("closed", _) => PrState::Closed,
        _ => PrState::Open
      },
      draft: self.draft,
      head: self.head.name,
      head_sha: Some(self.head.sha),
      head_repo: self
        .head
        .repo
        .map(|r| r.full_name)
        .filter(|r| !r.eq_ignore_ascii_case(slug)),
      base: self.base.name,
      url: self.html_url,
      checks: None,
      review_state: None,
      updated: self.updated_at
    }
  }
}

#[derive(Deserialize)]
struct RestCheckRuns {
  check_runs: Vec<RestCheckRun>
}

#[derive(Deserialize)]
struct RestCheckRun {
  name: String,
  status: String,
  conclusion: Option<String>,
  html_url: Option<String>,
  #[serde(default)]
  started_at: Option<String>,
  #[serde(default)]
  completed_at: Option<String>
}

/// An RFC 3339 time in Unix seconds.
fn unix(t: Option<&str>) -> Option<i64> {
  t?.parse::<jiff::Timestamp>().ok().map(|t| t.as_second())
}

impl RestCheckRun {
  fn into_check(self) -> CheckRun {
    let (state, detail) = match (self.status.as_str(), self.conclusion.as_deref()) {
      ("completed", Some(c @ ("success" | "neutral" | "skipped"))) => {
        (CheckState::Success, c.to_string())
      }
      ("completed", Some(c)) => (CheckState::Failure, c.to_string()),
      (s, _) => (CheckState::Pending, s.to_string())
    };
    CheckRun {
      name: self.name,
      state,
      detail: detail.replace('_', " "),
      url: self.html_url,
      started: unix(self.started_at.as_deref()),
      finished: unix(self.completed_at.as_deref())
    }
  }
}

#[derive(Deserialize)]
struct RestCombinedStatus {
  #[serde(default)]
  statuses: Vec<RestStatus>
}

#[derive(Deserialize)]
struct RestStatus {
  context: String,
  state: String,
  target_url: Option<String>
}

impl RestStatus {
  fn into_check(self) -> CheckRun {
    let state = match self.state.as_str() {
      "success" => CheckState::Success,
      "pending" => CheckState::Pending,
      _ => CheckState::Failure
    };
    CheckRun {
      name: self.context,
      state,
      detail: self.state,
      url: self.target_url.filter(|u| !u.is_empty()),
      started: None,
      finished: None
    }
  }
}

#[derive(Deserialize)]
struct RestReview {
  user: Option<RestUser>,
  state: String,
  submitted_at: Option<String>
}

#[derive(Deserialize)]
struct RestPrCommit {
  sha: String,
  commit: RestCommitInner,
  author: Option<RestUser>
}

#[derive(Deserialize)]
struct RestCommitInner {
  message: String,
  author: RestGitAuthor
}

#[derive(Deserialize)]
struct RestGitAuthor {
  name: String
}

#[derive(Deserialize)]
struct RestIssue {
  number: u64,
  title: String,
  user: RestUser,
  #[serde(default)]
  labels: Vec<RestLabel>,
  html_url: String,
  updated_at: String,
  pull_request: Option<serde_json::Value>
}

#[derive(Deserialize)]
struct RestLabel {
  name: String
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
  use super::*;
  use crate::fixtures;

  fn client() -> GitHub<crate::FixtureTransport> {
    fixtures::client()
  }

  #[test]
  fn the_listing_reads_every_open_pull_request_with_its_rollups() {
    let l = client().listing().unwrap();
    assert_eq!(l.default_branch.as_deref(), Some("main"));
    assert_eq!(l.pull_requests.len(), 3);
    let p = &l.pull_requests[0];
    assert_eq!(
      (p.number, p.title.as_str(), p.author.as_str()),
      (42, "Draw the graph with fewer lanes", "octocat")
    );
    assert_eq!((p.head.as_str(), p.base.as_str()), ("graph-lanes", "main"));
    assert_eq!(p.checks, Some(CheckState::Success));
    assert_eq!(p.review_state, Some(ReviewState::Approved));
    assert!(!p.draft && p.head_repo.is_none());
    assert_eq!(p.url, "https://github.com/anomalyco/gitux/pull/42");

    let draft = &l.pull_requests[1];
    assert!(draft.draft);
    assert_eq!(draft.checks, Some(CheckState::Failure));
    assert_eq!(draft.review_state, Some(ReviewState::ReviewRequired));
    // A fork's branch, and a pull request with no CI at all.
    let fork = &l.pull_requests[2];
    assert_eq!(fork.head_repo.as_deref(), Some("someone/gitux"));
    assert_eq!((fork.checks, fork.review_state), (None, None));
    assert_eq!(fork.author, "ghost", "a deleted account");
  }

  #[test]
  fn a_commits_runs_carry_their_timings() {
    let runs = client()
      .commit_runs("4242424242424242424242424242424242424242")
      .unwrap();
    let build = runs
      .iter()
      .find(|r| r.name == "build (ubuntu-latest)")
      .unwrap();
    assert_eq!(build.elapsed(0), Some(150));
    let bench = runs.iter().find(|r| r.name == "bench").unwrap();
    assert_eq!(bench.finished, None);
    assert_eq!(bench.elapsed(bench.started.unwrap() + 30), Some(30));
    let docs = runs.iter().find(|r| r.name == "docs").unwrap();
    assert_eq!(docs.elapsed(0), None, "skipped: never started");
    // Statuses come after check runs, with no timings.
    assert!(runs.last().unwrap().started.is_none());
  }

  #[test]
  fn a_pull_requests_details_bring_checks_reviews_and_commits() {
    let d = client().pull_request(42).unwrap();
    assert_eq!(d.pr.number, 42);
    assert!(d.body.contains("fewer lanes"));
    let names: Vec<_> = d
      .checks
      .iter()
      .map(|c| (c.name.as_str(), c.state))
      .collect();
    assert_eq!(
      names,
      vec![
        ("build (ubuntu-latest)", CheckState::Success),
        ("clippy", CheckState::Success),
        ("docs", CheckState::Success),
        ("bench", CheckState::Pending),
        ("ci/circleci: test", CheckState::Success),
      ]
    );
    assert_eq!(d.checks[2].detail, "skipped");
    assert_eq!(d.checks[3].detail, "in progress");
    assert_eq!(d.pr.checks, Some(CheckState::Pending));
    // Alice's comment after her approval leaves the approval; Bob changed his
    // mind.
    let reviews: Vec<_> = d
      .reviews
      .iter()
      .map(|r| (r.author.as_str(), r.state))
      .collect();
    assert_eq!(
      reviews,
      vec![
        ("alice", ReviewState::Approved),
        ("bob", ReviewState::Approved)
      ]
    );
    assert_eq!(d.pr.review_state, Some(ReviewState::Approved));
    assert_eq!(d.commits.len(), 2);
    assert_eq!(d.commits[0].summary, "Count lanes before drawing");
    assert_eq!(
      d.commits[1].author, "Mona Lisa",
      "no GitHub account: the git author's name"
    );
  }

  #[test]
  fn issues_leave_out_pull_requests() {
    let issues = client().issues().unwrap();
    assert_eq!(issues.len(), 2);
    assert_eq!(issues[0].number, 50);
    assert_eq!(
      issues[0].labels,
      vec!["bug".to_string(), "graph".to_string()]
    );
  }

  #[test]
  fn commit_checks_map_ids_to_rollups() {
    let c = client().commit_checks("main").unwrap();
    assert_eq!(c.len(), 3, "a commit without checks is left out");
    assert_eq!(
      c.get("1111111111111111111111111111111111111111"),
      Some(&CheckState::Success)
    );
    assert_eq!(
      c.get("2222222222222222222222222222222222222222"),
      Some(&CheckState::Failure)
    );
    assert_eq!(
      c.get("3333333333333333333333333333333333333333"),
      Some(&CheckState::Pending)
    );
    let sent = client().transport().sent();
    assert!(sent.is_empty(), "a fresh client has sent nothing");
  }

  #[test]
  fn creating_a_pull_request_posts_once_to_the_fake_with_every_field() {
    let gh = client();
    let new = NewPullRequest {
      title: "Add GitHub".into(),
      body: "Lists pull requests.".into(),
      head: "forge".into(),
      base: "main".into(),
      draft: true
    };
    let pr = gh.create_pull_request(&new).unwrap();
    assert_eq!(pr.number, 77);
    assert!(pr.draft);
    let sent = gh.transport().sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, "POST /repos/anomalyco/gitux/pulls");
    let body: serde_json::Value = serde_json::from_str(sent[0].1.as_deref().unwrap()).unwrap();
    assert_eq!(
      body,
      json!({"title": "Add GitHub", "body": "Lists pull requests.", "head": "forge", "base": "main", "draft": true})
    );
  }

  #[test]
  fn graphql_errors_and_http_failures_come_back_as_errors() {
    let gh = GitHub::new(
      fixtures::remote(),
      crate::FixtureTransport::new().route(
        "POST graphql PullRequests",
        r#"{"data":null,"errors":[{"message":"Could not resolve to a Repository"}]}"#
      )
    );
    let e = gh.listing().unwrap_err();
    assert!(e.to_string().contains("Could not resolve"), "{e}");
    assert!(matches!(gh.issues(), Err(Error::Http { status: 404, .. })));
    assert_eq!(
      Error::from_status(401, r#"{"message":"Bad credentials"}"#),
      Error::Unauthorized
    );
  }

  #[test]
  fn web_urls_point_at_the_right_pages() {
    let gh = client();
    assert_eq!(
      gh.web_url(&WebTarget::Repository),
      "https://github.com/anomalyco/gitux"
    );
    assert_eq!(
      gh.web_url(&WebTarget::Commit("abc123")),
      "https://github.com/anomalyco/gitux/commit/abc123"
    );
    assert_eq!(
      gh.web_url(&WebTarget::Branch("feature/a b")),
      "https://github.com/anomalyco/gitux/tree/feature/a%20b"
    );
    assert_eq!(
      gh.web_url(&WebTarget::File { rev: "main", path: "src/#1.rs" }),
      "https://github.com/anomalyco/gitux/blob/main/src/%231.rs"
    );
    assert_eq!(
      gh.web_url(&WebTarget::PullRequest(42)),
      "https://github.com/anomalyco/gitux/pull/42"
    );
    assert_eq!(
      gh.web_url(&WebTarget::Compare { base: "main", head: "forge" }),
      "https://github.com/anomalyco/gitux/compare/main...forge?expand=1"
    );
    assert_eq!(gh.head_ref(42), "pull/42/head");
  }
}
