//! How requests reach GitHub: over HTTPS with a token, or, in tests, from
//! recorded fixtures.

use std::sync::Mutex;
use std::time::Duration;

use crate::Error;
use crate::auth::Token;
use crate::remote::ForgeRemote;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
  Get,
  Post
}

/// Sends one API request and returns the response body. `path` is a REST path
/// under the API base (`/repos/o/r/pulls?state=open`) or `graphql` for the
/// GraphQL endpoint.
pub trait Transport: Send + Sync {
  fn send(&self, method: Method, path: &str, body: Option<&str>) -> Result<String, Error>;
}

/// The real thing: blocking HTTPS with ureq, a token in the `Authorization`
/// header. Call it off the UI thread.
pub struct HttpTransport {
  agent: ureq::Agent,
  remote: ForgeRemote,
  token: Token
}

impl HttpTransport {
  pub fn new(remote: ForgeRemote, token: Token) -> Self {
    let config = ureq::Agent::config_builder()
      .timeout_global(Some(Duration::from_secs(20)))
      .http_status_as_error(false)
      .user_agent("gitux")
      .build();
    HttpTransport {
      agent: ureq::Agent::new_with_config(config),
      remote,
      token
    }
  }
}

impl Transport for HttpTransport {
  fn send(&self, method: Method, path: &str, body: Option<&str>) -> Result<String, Error> {
    let url = if path == "graphql" {
      self.remote.graphql_url()
    } else {
      format!("{}{path}", self.remote.api_base())
    };
    let auth = format!("Bearer {}", self.token.secret());
    let started = std::time::Instant::now();
    let (verb, shown) = match method {
      Method::Get => ("GET", url.clone()),
      // A GraphQL request reads by its operation's name.
      Method::Post => match body.and_then(gitux_log::graphql_operation) {
        Some(op) if path == "graphql" => ("POST", format!("{url} ({op})")),
        _ => ("POST", url.clone())
      }
    };
    let response = match method {
      Method::Get => self
        .agent
        .get(&url)
        .header("Authorization", &auth)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .call(),
      Method::Post => self
        .agent
        .post(&url)
        .header("Authorization", &auth)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header("Content-Type", "application/json")
        .send(body.unwrap_or("{}"))
    };
    // ureq's errors name the URL at most, never the headers, so they're safe to
    // show.
    let mut response = response.map_err(|e| {
      gitux_log::http(verb, &shown, started, Err(e.to_string()), "");
      Error::Network(e.to_string())
    })?;
    let status = response.status().as_u16();
    let text = response.body_mut().read_to_string().map_err(|e| {
      gitux_log::http(verb, &shown, started, Err(e.to_string()), "");
      Error::Network(e.to_string())
    })?;
    if !(200..300).contains(&status) {
      let err = Error::from_status(status, &text);
      gitux_log::http(verb, &shown, started, Ok(status), &err.to_string());
      return Err(err);
    }
    gitux_log::http(verb, &shown, started, Ok(status), "");
    Ok(text)
  }
}

/// A transport answering from recorded JSON, for tests: no network. Each route
/// is a request line, `GET /repos/o/r/pulls` (the query string is ignored) or
/// `POST graphql Name` for the GraphQL operation `Name`. Every request is kept
/// in [`FixtureTransport::sent`].
#[derive(Default)]
pub struct FixtureTransport {
  routes: Vec<(String, String)>,
  sent: Mutex<Vec<(String, Option<String>)>>
}

impl FixtureTransport {
  pub fn new() -> Self {
    Self::default()
  }

  /// The routes and their bodies, in the order added.
  pub fn routes(&self) -> Vec<(String, String)> {
    self.routes.clone()
  }

  /// Answers `route` with `body`; a later route for the same request wins.
  pub fn route(mut self, route: &str, body: &str) -> Self {
    self.routes.push((route.to_string(), body.to_string()));
    self
  }

  /// The requests made so far, as route lines and their bodies.
  pub fn sent(&self) -> Vec<(String, Option<String>)> {
    self.sent.lock().map(|s| s.clone()).unwrap_or_default()
  }

  fn line(method: Method, path: &str, body: Option<&str>) -> String {
    let m = match method {
      Method::Get => "GET",
      Method::Post => "POST"
    };
    if path == "graphql" {
      let name = body.and_then(operation_name).unwrap_or_default();
      return format!("{m} graphql {name}");
    }
    let path = path.split_once('?').map_or(path, |(p, _)| p);
    format!("{m} {path}")
  }
}

/// The operation name in a GraphQL request body: `query Name(` or `mutation
/// Name {`.
fn operation_name(body: &str) -> Option<String> {
  let v: serde_json::Value = serde_json::from_str(body).ok()?;
  let q = v.get("query")?.as_str()?.trim_start();
  let rest = q
    .strip_prefix("query")
    .or_else(|| q.strip_prefix("mutation"))?;
  let name: String = rest
    .trim_start()
    .chars()
    .take_while(|c| c.is_alphanumeric() || *c == '_')
    .collect();
  (!name.is_empty()).then_some(name)
}

impl Transport for FixtureTransport {
  fn send(&self, method: Method, path: &str, body: Option<&str>) -> Result<String, Error> {
    let line = Self::line(method, path, body);
    if let Ok(mut s) = self.sent.lock() {
      s.push((line.clone(), body.map(str::to_string)));
    }
    self
      .routes
      .iter()
      .rev()
      .find(|(r, _)| *r == line)
      .map(|(_, b)| b.clone())
      .ok_or(Error::Http {
        status: 404,
        message: format!("no fixture for {line}")
      })
  }
}
