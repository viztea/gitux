//! Which GitLab project a remote points at, and the project's web pages.

/// A GitLab project: the host it lives on and its full path, nested groups
/// included (`group/sub/project`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Project {
  /// `http` or `https`; ssh remotes are served over https.
  pub scheme: String,
  /// The web host, with a port when an http(s) remote names one.
  pub host: String,
  /// The namespace and project, without `.git`.
  pub path: String
}

impl Project {
  pub fn new(host: &str, path: &str) -> Self {
    Project {
      scheme: "https".into(),
      host: host.into(),
      path: path.into()
    }
  }

  /// The host without a port, as `glab` keys its configuration.
  pub fn hostname(&self) -> &str {
    self.host.split(':').next().unwrap_or(&self.host)
  }

  /// The project's home page.
  pub fn web_url(&self) -> String {
    format!("{}://{}/{}", self.scheme, self.host, self.path)
  }

  /// The API's root, `https://host/api/v4`.
  pub fn api_url(&self) -> String {
    format!("{}://{}/api/v4", self.scheme, self.host)
  }

  /// The project's id in API paths: its path, URL-encoded.
  pub fn api_id(&self) -> String {
    encode(&self.path, false)
  }

  pub fn commit_url(&self, sha: &str) -> String {
    format!("{}/-/commit/{}", self.web_url(), encode(sha, true))
  }

  pub fn branch_url(&self, branch: &str) -> String {
    format!("{}/-/tree/{}", self.web_url(), encode(branch, true))
  }

  /// File `path` at `rev`, a commit or branch.
  pub fn file_url(&self, rev: &str, path: &str) -> String {
    format!(
      "{}/-/blob/{}/{}",
      self.web_url(),
      encode(rev, true),
      encode(path, true)
    )
  }

  pub fn merge_request_url(&self, iid: u64) -> String {
    format!("{}/-/merge_requests/{iid}", self.web_url())
  }
}

/// Percent-encodes everything but unreserved characters, and `/` when
/// `keep_slash`.
pub fn encode(s: &str, keep_slash: bool) -> String {
  let mut out = String::with_capacity(s.len());
  for b in s.bytes() {
    match b {
      b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
      b'/' if keep_slash => out.push('/'),
      _ => out.push_str(&format!("%{b:02X}"))
    }
  }
  out
}

/// The host and project path of a remote URL in any form git takes:
/// `git@host:a/b.git`, `ssh://git@host:2222/a/b.git`, `https://user@host:8443/a/b/c.git`. `None` for a local
/// path or a URL with fewer than two path segments.
pub fn parse_remote(url: &str) -> Option<Project> {
  let url = url.trim();
  let (scheme, host, path) = if let Some((scheme, rest)) = url.split_once("://") {
    let (authority, path) = rest.split_once('/')?;
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let scheme = scheme.to_ascii_lowercase();
    match scheme.as_str() {
      // The ssh port isn't the web's.
      "ssh" | "git+ssh" | "ssh+git" | "git" => {
        ("https", host.split(':').next().unwrap_or(host), path)
      }
      "https" | "http" => (if scheme == "http" { "http" } else { "https" }, host, path),
      _ => return None
    }
  } else {
    // scp-like: [user@]host:path. A path with a slash before the colon is
    // local.
    let (authority, path) = url.split_once(':')?;
    if authority.contains('/') || authority.is_empty() {
      return None;
    }
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    ("https", host, path)
  };
  let path = path.trim_matches('/');
  let path = path.strip_suffix(".git").unwrap_or(path).trim_matches('/');
  if host.is_empty() || path.split('/').filter(|p| !p.is_empty()).count() < 2 {
    return None;
  }
  Some(Project {
    scheme: scheme.into(),
    host: host.to_ascii_lowercase(),
    path: path.to_string()
  })
}

/// Whether `host` (with or without a port) is a GitLab: gitlab.com, a host
/// `glab` is configured for (`known`), or one with `gitlab` in its name.
pub fn is_gitlab(host: &str, known: &[String]) -> bool {
  let bare = host.split(':').next().unwrap_or(host);
  bare == "gitlab.com" ||
    known
      .iter()
      .any(|k| k.eq_ignore_ascii_case(bare) || k.eq_ignore_ascii_case(host)) ||
    bare.contains("gitlab")
}

/// The GitLab project among `remotes` (name, URL): `origin` first, then
/// `upstream`, then the rest in order. Returns the remote's name with it.
pub fn detect<'a>(
  remotes: impl IntoIterator<Item = (&'a str, &'a str)>, known: &[String]
) -> Option<(String, Project)> {
  detect_aliased(remotes, known, &[])
}

/// [`detect`], with `aliases` naming servers whose remotes use another
/// hostname than their web pages (`git.example.com` for SSH,
/// `lab.example.com` for the web): a remote on the first is a project on the
/// second.
pub fn detect_aliased<'a>(
  remotes: impl IntoIterator<Item = (&'a str, &'a str)>, known: &[String],
  aliases: &[(String, String)]
) -> Option<(String, Project)> {
  let mut found: Vec<(&str, Project)> = remotes
    .into_iter()
    .filter_map(|(name, url)| {
      let mut p = parse_remote(url)?;
      let alias = aliases.iter().find(|(from, _)| {
        from.eq_ignore_ascii_case(p.hostname()) || from.eq_ignore_ascii_case(&p.host)
      });
      if let Some((_, to)) = alias {
        p.host = to.to_ascii_lowercase();
        p.scheme = "https".into();
        return Some((name, p));
      }
      is_gitlab(&p.host, known).then_some((name, p))
    })
    .collect();
  let rank = |n: &str| match n {
    "origin" => 0,
    "upstream" => 1,
    _ => 2
  };
  found.sort_by_key(|(n, _)| rank(n));
  found.into_iter().next().map(|(n, p)| (n.to_string(), p))
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn an_alias_puts_an_ssh_host_s_projects_on_its_web_host() {
    let aliases = [("git.vzt.gay".to_string(), "lab.vzt.gay".to_string())];
    let Some((remote, p)) =
      detect_aliased([("origin", "git@git.vzt.gay:me/app.git")], &[], &aliases)
    else {
      panic!("not found through the alias");
    };
    assert_eq!(remote, "origin");
    assert_eq!(p.web_url(), "https://lab.vzt.gay/me/app");
    assert_eq!(p.api_url(), "https://lab.vzt.gay/api/v4");
    assert_eq!(
      detect([("origin", "git@git.vzt.gay:me/app.git")], &[]),
      None
    );
  }

  fn p(url: &str) -> Option<(String, String, String)> {
    parse_remote(url).map(|p| (p.scheme, p.host, p.path))
  }

  fn some(scheme: &str, host: &str, path: &str) -> Option<(String, String, String)> {
    Some((scheme.into(), host.into(), path.into()))
  }

  #[test]
  fn scp_like_ssh_remotes() {
    assert_eq!(
      p("git@gitlab.com:group/project.git"),
      some("https", "gitlab.com", "group/project")
    );
    assert_eq!(
      p("git@gitlab.com:group/sub/deeper/project.git"),
      some("https", "gitlab.com", "group/sub/deeper/project")
    );
    assert_eq!(
      p("gitlab.example.org:team/app"),
      some("https", "gitlab.example.org", "team/app")
    );
  }

  #[test]
  fn ssh_urls_drop_the_ssh_port() {
    assert_eq!(
      p("ssh://git@gitlab.example.org:2222/group/sub/project.git"),
      some("https", "gitlab.example.org", "group/sub/project")
    );
    assert_eq!(
      p("ssh://git@gitlab.com/group/project"),
      some("https", "gitlab.com", "group/project")
    );
    assert_eq!(
      p("git+ssh://git@code.corp/a/b.git"),
      some("https", "code.corp", "a/b")
    );
  }

  #[test]
  fn https_urls_keep_their_port_and_drop_credentials() {
    assert_eq!(
      p("https://gitlab.com/group/sub/project.git"),
      some("https", "gitlab.com", "group/sub/project")
    );
    assert_eq!(
      p("https://oauth2:secret@git.corp.example:8443/a/b/c/"),
      some("https", "git.corp.example:8443", "a/b/c")
    );
    assert_eq!(
      p("http://gitlab.local/a/b"),
      some("http", "gitlab.local", "a/b")
    );
    assert_eq!(
      p("HTTPS://GitLab.com/Group/Project.git"),
      some("https", "gitlab.com", "Group/Project")
    );
  }

  #[test]
  fn local_paths_and_short_paths_are_not_projects() {
    for url in [
      "/srv/git/repo.git",
      "./repo",
      "../a/b:c",
      "file:///srv/a/b.git",
      "https://gitlab.com/onlyone",
      "git@gitlab.com:solo.git",
      ""
    ] {
      assert_eq!(p(url), None, "{url}");
    }
  }

  #[test]
  fn recognises_gitlab_hosts() {
    let known = vec!["code.corp".to_string()];
    assert!(is_gitlab("gitlab.com", &[]));
    assert!(is_gitlab("gitlab.example.org", &[]));
    assert!(is_gitlab("code.corp", &known));
    assert!(is_gitlab("code.corp:8443", &known));
    assert!(!is_gitlab("github.com", &known));
    assert!(!is_gitlab("code.corp", &[]));
  }

  #[test]
  fn detect_prefers_origin_and_skips_other_forges() {
    let remotes = [
      ("mirror", "git@github.com:me/app.git"),
      ("fork", "git@gitlab.com:me/app.git"),
      ("origin", "https://code.corp/team/sub/app.git")
    ];
    let known = vec!["code.corp".to_string()];
    let (name, project) = detect(remotes, &known).unwrap_or_else(|| panic!("found"));
    assert_eq!(
      (name.as_str(), project.path.as_str()),
      ("origin", "team/sub/app")
    );
    let (name, _) = detect(remotes, &[]).unwrap_or_else(|| panic!("found"));
    assert_eq!(name, "fork", "an unknown self-hosted host doesn't count");
    assert_eq!(detect([("origin", "git@github.com:a/b.git")], &[]), None);
  }

  #[test]
  fn web_and_api_urls() {
    let pr = Project::new("gitlab.com", "group/sub/project");
    assert_eq!(pr.api_id(), "group%2Fsub%2Fproject");
    assert_eq!(pr.api_url(), "https://gitlab.com/api/v4");
    assert_eq!(
      pr.commit_url("abc123"),
      "https://gitlab.com/group/sub/project/-/commit/abc123"
    );
    assert_eq!(
      pr.branch_url("feature/x y"),
      "https://gitlab.com/group/sub/project/-/tree/feature/x%20y"
    );
    assert_eq!(
      pr.file_url("main", "src/a b.rs"),
      "https://gitlab.com/group/sub/project/-/blob/main/src/a%20b.rs"
    );
    assert_eq!(
      pr.merge_request_url(7),
      "https://gitlab.com/group/sub/project/-/merge_requests/7"
    );
    assert_eq!(Project::new("git.corp:8443", "a/b").hostname(), "git.corp");
  }
}
