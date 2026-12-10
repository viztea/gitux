//! A [`Transport`] that answers from JSON recorded from GitLab's API, for
//! tests: it never touches the network, and it keeps every request so a test
//! can check what would have been sent.

use std::collections::HashMap;
use std::sync::Mutex;

use crate::client::{Method, Transport};
use crate::{Error, Project};

/// The project the fixtures were recorded for:
/// `gitlab.example.com/group/sub/app`.
pub fn project() -> Project {
  Project::new("gitlab.example.com", "group/sub/app")
}

/// The fixtures, by method and the path after `/projects/:id`, query left off.
const RECORDED: &[(Method, &str, &str)] = &[
  (Method::Get, "", include_str!("../fixtures/project.json")),
  (
    Method::Get,
    "/merge_requests",
    include_str!("../fixtures/merge_requests.json")
  ),
  (
    Method::Get,
    "/merge_requests/7",
    include_str!("../fixtures/merge_request_7.json")
  ),
  (
    Method::Get,
    "/merge_requests/7/approvals",
    include_str!("../fixtures/merge_request_7_approvals.json")
  ),
  (
    Method::Get,
    "/merge_requests/7/commits",
    include_str!("../fixtures/merge_request_7_commits.json")
  ),
  (
    Method::Get,
    "/pipelines/901/jobs",
    include_str!("../fixtures/pipeline_901_jobs.json")
  ),
  (
    Method::Get,
    "/pipelines",
    include_str!("../fixtures/pipelines.json")
  ),
  (
    Method::Get,
    "/issues",
    include_str!("../fixtures/issues.json")
  ),
  (
    Method::Post,
    "/merge_requests",
    include_str!("../fixtures/created_merge_request.json")
  )
];

/// One request as the fake saw it: method, full path, body.
pub type Request = (Method, String, Option<String>);

pub struct FakeTransport {
  answers: HashMap<(Method, String), String>,
  seen: Mutex<Vec<Request>>
}

impl FakeTransport {
  /// Answers with the recorded fixtures; anything else is a 404.
  pub fn recorded() -> Self {
    let answers = RECORDED
      .iter()
      .map(|(m, p, body)| ((*m, (*p).to_string()), (*body).to_string()))
      .collect();
    FakeTransport { answers, seen: Mutex::new(Vec::new()) }
  }

  /// Answers `path` (after `/projects/:id`, without query) with `body` instead.
  pub fn with(mut self, method: Method, path: &str, body: &str) -> Self {
    self
      .answers
      .insert((method, path.to_string()), body.to_string());
    self
  }

  /// Every request so far, in order.
  pub fn requests(&self) -> Vec<Request> {
    self.seen.lock().map(|v| v.clone()).unwrap_or_default()
  }
}

impl Transport for FakeTransport {
  fn request(&self, method: Method, path: &str, body: Option<&str>) -> Result<String, Error> {
    if let Ok(mut seen) = self.seen.lock() {
      seen.push((method, path.to_string(), body.map(str::to_string)));
    }
    let bare = path.split('?').next().unwrap_or(path);
    let rest = bare
      .strip_prefix("/projects/")
      .map(|r| r.find('/').map_or("", |i| &r[i..]))
      .unwrap_or(bare);
    self
      .answers
      .get(&(method, rest.to_string()))
      .cloned()
      .ok_or_else(|| Error::Http { status: 404, message: "404 Not Found".into() })
  }
}
