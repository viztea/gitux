//! The REST API v4 client, over a [`Transport`] so tests answer from fixtures.

use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::auth::Token;
use crate::types::*;
use crate::{Error, Project};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Method {
  Get,
  Post
}

/// Sends one request and returns the body of a successful answer. `path` starts
/// at the API root: `/projects/group%2Fapp/merge_requests?state=opened`.
pub trait Transport: Send + Sync {
  fn request(&self, method: Method, path: &str, body: Option<&str>) -> Result<String, Error>;
}

/// The real thing: HTTPS to `host/api/v4` with the token as `Authorization:
/// Bearer`, which GitLab takes for personal access and OAuth tokens alike.
pub struct HttpTransport {
  base: String,
  token: Token,
  agent: ureq::Agent
}

impl HttpTransport {
  pub fn new(project: &Project, token: Token) -> Self {
    let config = ureq::Agent::config_builder()
      .timeout_global(Some(Duration::from_secs(20)))
      .http_status_as_error(false)
      .user_agent("gitux")
      .build();
    HttpTransport {
      base: project.api_url(),
      token,
      agent: config.into()
    }
  }
}

impl Transport for HttpTransport {
  fn request(&self, method: Method, path: &str, body: Option<&str>) -> Result<String, Error> {
    let url = format!("{}{path}", self.base);
    let started = std::time::Instant::now();
    let verb = match method {
      Method::Get => "GET",
      Method::Post => "POST"
    };
    let result = match method {
      Method::Get => self
        .agent
        .get(&url)
        .header("Authorization", format!("Bearer {}", self.token.expose()))
        .call(),
      Method::Post => self
        .agent
        .post(&url)
        .header("Authorization", format!("Bearer {}", self.token.expose()))
        .header("Content-Type", "application/json")
        .send(body.unwrap_or("{}"))
    };
    // ureq's errors name the URL, never the headers.
    let mut resp = result.map_err(|e| {
      gitux_log::http(verb, &url, started, Err(e.to_string()), "");
      Error::Network(e.to_string())
    })?;
    let status = resp.status().as_u16();
    let text = resp.body_mut().read_to_string().map_err(|e| {
      gitux_log::http(verb, &url, started, Err(e.to_string()), "");
      Error::Network(e.to_string())
    })?;
    if !(200..300).contains(&status) {
      let message = api_message(&text);
      gitux_log::http(verb, &url, started, Ok(status), &message);
      return Err(Error::Http { status, message });
    }
    gitux_log::http(verb, &url, started, Ok(status), "");
    Ok(text)
  }
}

/// The `message` or `error` GitLab puts in an error body, or the body cut
/// short.
fn api_message(body: &str) -> String {
  let v: serde_json::Value = serde_json::from_str(body).unwrap_or(serde_json::Value::Null);
  let m = v
    .get("message")
    .or_else(|| v.get("error"))
    .cloned()
    .unwrap_or(serde_json::Value::Null);
  match m {
    serde_json::Value::String(s) => s,
    serde_json::Value::Null => body.chars().take(200).collect(),
    other => other.to_string()
  }
}

/// A GitLab project's API.
#[derive(Clone)]
pub struct Client {
  project: Project,
  transport: Arc<dyn Transport>
}

impl Client {
  pub fn new(project: Project, transport: Arc<dyn Transport>) -> Self {
    Client { project, transport }
  }

  /// A client with the token `glab` or `GITLAB_TOKEN` has for the project's
  /// host; `Error::SignedOut` when there is none. Blocks while `glab` runs.
  pub fn connect(project: Project) -> Result<Self, Error> {
    let token = crate::auth::token(project.hostname())
      .ok_or_else(|| Error::SignedOut(project.hostname().to_string()))?;
    let transport = Arc::new(HttpTransport::new(&project, token));
    Ok(Client { project, transport })
  }

  pub fn project(&self) -> &Project {
    &self.project
  }

  fn get<T: DeserializeOwned>(&self, rest: &str) -> Result<T, Error> {
    let path = format!("/projects/{}{rest}", self.project.api_id());
    let body = self.transport.request(Method::Get, &path, None)?;
    serde_json::from_str(&body).map_err(|e| Error::Decode(e.to_string()))
  }

  pub fn project_info(&self) -> Result<ProjectInfo, Error> {
    let raw: RawProject = self.get("")?;
    Ok(ProjectInfo {
      id: raw.id,
      default_branch: raw.default_branch.unwrap_or_default(),
      web_url: raw.web_url
    })
  }

  /// Open merge requests, most recently updated first.
  pub fn merge_requests(&self) -> Result<Vec<MergeRequest>, Error> {
    let raw: Vec<RawMr> =
      self.get("/merge_requests?state=opened&order_by=updated_at&per_page=50")?;
    Ok(raw.into_iter().map(RawMr::into_plain).collect())
  }

  /// Merge request `iid` with its head pipeline (without jobs).
  pub fn merge_request(&self, iid: u64) -> Result<MergeRequest, Error> {
    let raw: RawMr = self.get(&format!("/merge_requests/{iid}"))?;
    Ok(raw.into_plain())
  }

  pub fn approvals(&self, iid: u64) -> Result<Approvals, Error> {
    let raw: RawApprovals = self.get(&format!("/merge_requests/{iid}/approvals"))?;
    Ok(Approvals {
      approved: raw.approved,
      required: raw.approvals_required,
      left: raw.approvals_left,
      by: raw
        .approved_by
        .into_iter()
        .map(|a| a.user.into_plain())
        .collect()
    })
  }

  /// The merge request's commits, newest first as GitLab lists them.
  pub fn commits(&self, iid: u64) -> Result<Vec<CommitRef>, Error> {
    let raw: Vec<RawCommit> = self.get(&format!("/merge_requests/{iid}/commits?per_page=100"))?;
    Ok(
      raw
        .into_iter()
        .map(|c| CommitRef {
          id: c.id,
          title: c.title,
          author: c.author_name,
          created: seconds(&c.created_at)
        })
        .collect()
    )
  }

  pub fn jobs(&self, pipeline: u64) -> Result<Vec<Job>, Error> {
    let raw: Vec<RawJob> = self.get(&format!("/pipelines/{pipeline}/jobs?per_page=100"))?;
    Ok(
      raw
        .into_iter()
        .map(|j| Job {
          id: j.id,
          name: j.name,
          stage: j.stage,
          status: Status::parse(&j.status),
          web_url: j.web_url,
          duration: j.duration,
          allow_failure: j.allow_failure
        })
        .collect()
    )
  }

  /// The project's recent pipelines, newest first, without jobs.
  pub fn pipelines(&self) -> Result<Vec<Pipeline>, Error> {
    let raw: Vec<RawPipeline> = self.get("/pipelines?per_page=100")?;
    Ok(raw.into_iter().map(RawPipeline::into_plain).collect())
  }

  pub fn issues(&self) -> Result<Vec<Issue>, Error> {
    let raw: Vec<RawIssue> = self.get("/issues?state=opened&order_by=updated_at&per_page=50")?;
    Ok(
      raw
        .into_iter()
        .map(|i| Issue {
          iid: i.iid,
          title: i.title,
          author: i.author.into_plain(),
          open: i.state == "opened",
          labels: i.labels,
          web_url: i.web_url,
          updated: seconds(&i.updated_at)
        })
        .collect()
    )
  }

  /// The project, its open merge requests (each with its newest pipeline), open
  /// issues and recent pipelines.
  pub fn overview(&self) -> Result<Overview, Error> {
    let project = self.project_info()?;
    let pipelines = self.pipelines()?;
    let mut merge_requests = self.merge_requests()?;
    for mr in &mut merge_requests {
      mr.pipeline = pipelines
        .iter()
        .find(|p| !mr.sha.is_empty() && p.sha == mr.sha)
        .or_else(|| {
          pipelines
            .iter()
            .find(|p| p.ref_name == mr.source && !mr.from_fork)
        })
        .cloned();
    }
    let issues = self.issues()?;
    Ok(Overview { project, merge_requests, issues, pipelines })
  }

  /// Merge request `iid` with its pipeline's jobs, its approvals and its
  /// commits.
  pub fn detail(&self, iid: u64) -> Result<MergeRequestDetail, Error> {
    let mut mr = self.merge_request(iid)?;
    if let Some(p) = &mut mr.pipeline {
      p.jobs = self.jobs(p.id)?;
    }
    // Approvals need a paid tier on some instances; without them the rest still
    // shows.
    mr.approvals = self.approvals(iid).ok();
    let commits = self.commits(iid)?;
    Ok(MergeRequestDetail { mr, commits })
  }

  /// Creates a merge request. An outward action: call it only once the user
  /// confirmed.
  pub fn create_merge_request(&self, new: &NewMergeRequest) -> Result<MergeRequest, Error> {
    let body = serde_json::json!({
        "source_branch": new.source,
        "target_branch": new.target,
        "title": new.sent_title(),
        "description": new.description,
        "remove_source_branch": false,
    })
    .to_string();
    let path = format!("/projects/{}/merge_requests", self.project.api_id());
    let answer = self.transport.request(Method::Post, &path, Some(&body))?;
    let raw: RawMr = serde_json::from_str(&answer).map_err(|e| Error::Decode(e.to_string()))?;
    Ok(raw.into_plain())
  }
}

/// An ISO 8601 time as Unix seconds; 0 when it doesn't parse.
fn seconds(iso: &str) -> i64 {
  iso
    .parse::<jiff::Timestamp>()
    .map(|t| t.as_second())
    .unwrap_or(0)
}

#[derive(Deserialize)]
struct RawProject {
  id: u64,
  default_branch: Option<String>,
  #[serde(default)]
  web_url: String
}

#[derive(Deserialize, Default)]
struct RawUser {
  #[serde(default)]
  username: String,
  #[serde(default)]
  name: String
}

impl RawUser {
  fn into_plain(self) -> User {
    User { username: self.username, name: self.name }
  }
}

#[derive(Deserialize)]
struct RawPipeline {
  id: u64,
  #[serde(default)]
  status: String,
  #[serde(default, rename = "ref")]
  ref_name: String,
  #[serde(default)]
  sha: String,
  #[serde(default)]
  web_url: String
}

impl RawPipeline {
  fn into_plain(self) -> Pipeline {
    Pipeline {
      id: self.id,
      status: Status::parse(&self.status),
      ref_name: self.ref_name,
      sha: self.sha,
      web_url: self.web_url,
      jobs: Vec::new()
    }
  }
}

#[derive(Deserialize)]
struct RawMr {
  iid: u64,
  title: String,
  #[serde(default)]
  description: Option<String>,
  #[serde(default)]
  author: RawUser,
  state: String,
  #[serde(default)]
  draft: bool,
  #[serde(default)]
  work_in_progress: bool,
  source_branch: String,
  target_branch: String,
  #[serde(default)]
  sha: Option<String>,
  #[serde(default)]
  source_project_id: Option<u64>,
  #[serde(default)]
  target_project_id: Option<u64>,
  #[serde(default)]
  web_url: String,
  #[serde(default)]
  head_pipeline: Option<RawPipeline>,
  #[serde(default)]
  updated_at: String
}

impl RawMr {
  fn into_plain(self) -> MergeRequest {
    MergeRequest {
      iid: self.iid,
      title: self.title,
      description: self.description.unwrap_or_default(),
      author: self.author.into_plain(),
      state: MrState::parse(&self.state),
      draft: self.draft || self.work_in_progress,
      source: self.source_branch,
      target: self.target_branch,
      sha: self.sha.unwrap_or_default(),
      from_fork: matches!((self.source_project_id, self.target_project_id), (Some(a), Some(b)) if a != b),
      web_url: self.web_url,
      pipeline: self.head_pipeline.map(RawPipeline::into_plain),
      approvals: None,
      updated: seconds(&self.updated_at)
    }
  }
}

#[derive(Deserialize)]
struct RawApprovedBy {
  user: RawUser
}

#[derive(Deserialize)]
struct RawApprovals {
  #[serde(default)]
  approved: bool,
  #[serde(default)]
  approvals_required: u32,
  #[serde(default)]
  approvals_left: u32,
  #[serde(default)]
  approved_by: Vec<RawApprovedBy>
}

#[derive(Deserialize)]
struct RawCommit {
  id: String,
  #[serde(default)]
  title: String,
  #[serde(default)]
  author_name: String,
  #[serde(default)]
  created_at: String
}

#[derive(Deserialize)]
struct RawJob {
  id: u64,
  #[serde(default)]
  name: String,
  #[serde(default)]
  stage: String,
  #[serde(default)]
  status: String,
  #[serde(default)]
  web_url: String,
  #[serde(default)]
  duration: Option<f64>,
  #[serde(default)]
  allow_failure: bool
}

#[derive(Deserialize)]
struct RawIssue {
  iid: u64,
  title: String,
  #[serde(default)]
  author: RawUser,
  state: String,
  #[serde(default)]
  labels: Vec<String>,
  #[serde(default)]
  web_url: String,
  #[serde(default)]
  updated_at: String
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::fake::FakeTransport;

  fn client() -> (Client, Arc<FakeTransport>) {
    let fake = Arc::new(FakeTransport::recorded());
    (Client::new(crate::fake::project(), fake.clone()), fake)
  }

  #[test]
  fn overview_reads_merge_requests_issues_and_pipelines() {
    let (c, fake) = client();
    let o = c.overview().unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(o.project.default_branch, "main");
    assert_eq!(o.merge_requests.len(), 3);
    let mr = &o.merge_requests[0];
    assert_eq!(
      (
        mr.iid,
        mr.title.as_str(),
        mr.source.as_str(),
        mr.target.as_str()
      ),
      (7, "Add the login form", "feature/login", "main")
    );
    assert_eq!(mr.author.username, "ada");
    assert!(!mr.draft && !mr.from_fork);
    assert_eq!(
      mr.pipeline.as_ref().map(|p| (p.id, p.status)),
      Some((901, Status::Failed)),
      "matched by sha"
    );
    assert!(o.merge_requests[1].draft, "the draft flag");
    assert!(o.merge_requests[2].from_fork, "a fork's merge request");
    assert_eq!(
      o.merge_request_for_branch("feature/login").map(|m| m.iid),
      Some(7)
    );
    assert_eq!(
      o.merge_request_for_branch("patch-1"),
      None,
      "a fork's branch isn't ours"
    );
    assert_eq!(o.issues.len(), 2);
    assert_eq!(o.issues[0].labels, ["bug"]);
    assert_eq!(
      o.pipeline_for_branch("main").map(|p| p.status),
      Some(Status::Success)
    );
    assert_eq!(
      o.pipeline_for_commit("b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5")
        .map(|p| p.id),
      Some(900)
    );
    assert!(mr.updated > 1_700_000_000);
    let paths = fake.requests();
    assert!(
      paths
        .iter()
        .all(|(m, p, _)| *m == Method::Get && p.starts_with("/projects/group%2Fsub%2Fapp")),
      "{paths:?}"
    );
  }

  #[test]
  fn detail_has_jobs_approvals_and_commits() {
    let (c, _) = client();
    let d = c.detail(7).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
      d.mr.description.lines().next(),
      Some("Adds a login form to the start page.")
    );
    let p = d.mr.pipeline.as_ref().unwrap_or_else(|| panic!("pipeline"));
    assert_eq!(p.status, Status::Failed);
    assert_eq!(
      p.jobs
        .iter()
        .map(|j| (j.stage.as_str(), j.name.as_str(), j.status))
        .collect::<Vec<_>>(),
      [
        ("build", "build", Status::Success),
        ("test", "test:unit", Status::Success),
        ("test", "test:ui", Status::Failed),
        ("deploy", "review", Status::Manual),
      ]
    );
    let a = d
      .mr
      .approvals
      .as_ref()
      .unwrap_or_else(|| panic!("approvals"));
    assert_eq!((a.approved, a.required, a.left), (false, 2, 1));
    assert_eq!(
      a.by.iter().map(|u| u.name.as_str()).collect::<Vec<_>>(),
      ["Grace Hopper"]
    );
    assert_eq!(d.commits.len(), 2);
    assert_eq!(d.commits[0].title, "Validate the password field");
  }

  #[test]
  fn creating_posts_the_fields_and_reads_the_answer() {
    let (c, fake) = client();
    let new = NewMergeRequest {
      source: "feature/search".into(),
      target: "main".into(),
      title: "Search the history".into(),
      description: "- Add a search field".into(),
      draft: true
    };
    let mr = c
      .create_merge_request(&new)
      .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(mr.iid, 12);
    assert!(mr.draft);
    let posts: Vec<_> = fake
      .requests()
      .into_iter()
      .filter(|(m, ..)| *m == Method::Post)
      .collect();
    assert_eq!(posts.len(), 1);
    let body: serde_json::Value =
      serde_json::from_str(posts[0].2.as_deref().unwrap_or("")).unwrap_or_default();
    assert_eq!(body["source_branch"], "feature/search");
    assert_eq!(body["target_branch"], "main");
    assert_eq!(body["title"], "Draft: Search the history");
    assert_eq!(body["description"], "- Add a search field");
  }

  #[test]
  fn errors_say_what_gitlab_said() {
    let (c, _) = client();
    let e = c.merge_request(404).err();
    assert!(matches!(e, Some(Error::Http { status: 404, .. })), "{e:?}");
    assert_eq!(
      api_message(r#"{"message":"401 Unauthorized"}"#),
      "401 Unauthorized"
    );
    assert_eq!(
      api_message(r#"{"message":{"title":["is too long"]}}"#),
      r#"{"title":["is too long"]}"#
    );
    assert_eq!(api_message("oops"), "oops");
  }

  #[test]
  fn draft_titles() {
    let mut n = NewMergeRequest {
      title: "Fix it".into(),
      draft: true,
      ..Default::default()
    };
    assert_eq!(n.sent_title(), "Draft: Fix it");
    n.title = "Draft: Fix it".into();
    assert_eq!(n.sent_title(), "Draft: Fix it");
    n.draft = false;
    n.title = " Fix it ".into();
    assert_eq!(n.sent_title(), "Fix it");
  }
}
