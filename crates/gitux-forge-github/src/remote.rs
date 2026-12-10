//! Which forge a remote URL points at, and the repository on it.

/// A repository on a GitHub host, read from a remote's URL.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ForgeRemote {
    /// The web host, lowercased: `github.com`, or a GitHub Enterprise host.
    pub host: String,
    pub owner: String,
    pub repo: String,
}

impl ForgeRemote {
    /// `owner/repo`.
    pub fn slug(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }

    /// The repository's page.
    pub fn web_url(&self) -> String {
        format!("https://{}/{}/{}", self.host, self.owner, self.repo)
    }

    /// Where the REST API lives: `api.github.com` for github.com and GHE.com tenants,
    /// `/api/v3` on a GitHub Enterprise Server.
    pub fn api_base(&self) -> String {
        if self.host == "github.com" || self.host.ends_with(".ghe.com") {
            let host = if self.host == "github.com" { "github.com" } else { self.host.as_str() };
            format!("https://api.{host}")
        } else {
            format!("https://{}/api/v3", self.host)
        }
    }

    /// Where the GraphQL API lives.
    pub fn graphql_url(&self) -> String {
        if self.host == "github.com" || self.host.ends_with(".ghe.com") {
            format!("{}/graphql", self.api_base())
        } else {
            format!("https://{}/api/graphql", self.host)
        }
    }
}

/// Splits a remote URL into host and path, in any form git takes: `https://host/path`,
/// `ssh://user@host:port/path`, `git://host/path` and scp-like `user@host:path`. Credentials
/// and ports are dropped. `None` for a local path.
fn host_and_path(url: &str) -> Option<(String, String)> {
    let url = url.trim();
    let (host, path) = if let Some((scheme, rest)) = url.split_once("://") {
        if scheme.eq_ignore_ascii_case("file") {
            return None;
        }
        let (authority, path) = rest.split_once('/')?;
        let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        let host = match host.rsplit_once(':') {
            Some((h, port)) if port.chars().all(|c| c.is_ascii_digit()) => h,
            _ => host,
        };
        (host, path)
    } else {
        // scp-like: `[user@]host:path`, where the part before the colon has no slash.
        let (authority, path) = url.split_once(':')?;
        if authority.contains('/') || authority.is_empty() {
            return None;
        }
        let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        (host, path)
    };
    if host.is_empty() {
        return None;
    }
    Some((host.to_ascii_lowercase(), path.to_string()))
}

/// Whether `host` serves GitHub: github.com itself, a host `gh` is signed in to (`known`), or an
/// Enterprise host whose name says so (`github.example.com`, `example.ghe.com`).
pub fn is_github_host(host: &str, known: &[String]) -> bool {
    let host = host.to_ascii_lowercase();
    matches!(host.as_str(), "github.com" | "www.github.com" | "ssh.github.com")
        || host.ends_with(".ghe.com")
        || known.iter().any(|k| k.eq_ignore_ascii_case(&host))
        || host.split('.').any(|label| label == "github")
}

/// The GitHub repository a remote URL points at, or `None` when it's elsewhere (another forge,
/// a local path) or not `owner/repo` shaped.
pub fn parse_remote(url: &str, known: &[String]) -> Option<ForgeRemote> {
    let (host, path) = host_and_path(url)?;
    if !is_github_host(&host, known) {
        return None;
    }
    // GitHub's SSH-over-443 host and the www alias are github.com.
    let host = match host.as_str() {
        "ssh.github.com" | "www.github.com" => "github.com".to_string(),
        _ => host,
    };
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let mut parts = path.split('/').filter(|p| !p.is_empty());
    let (owner, repo) = (parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    Some(ForgeRemote { host, owner: owner.to_string(), repo: repo.to_string() })
}

/// The remote gitux talks to GitHub through, from `(name, url)` pairs: `upstream` when it's on
/// GitHub (pull requests on a fork's parent are the ones that matter), else `origin`, else the
/// first one on GitHub. Returns the remote's name with it.
pub fn detect<'a>(remotes: impl IntoIterator<Item = (&'a str, &'a str)>, known: &[String]) -> Option<(String, ForgeRemote)> {
    let found: Vec<(String, ForgeRemote)> =
        remotes.into_iter().filter_map(|(name, url)| parse_remote(url, known).map(|r| (name.to_string(), r))).collect();
    let by_name = |n: &str| found.iter().position(|(name, _)| name == n);
    let at = by_name("upstream").or_else(|| by_name("origin")).unwrap_or(0);
    found.into_iter().nth(at)
}

/// The hosts `gh` is signed in to, from its `hosts.yml`: its top-level keys. Empty when `gh`
/// isn't set up. Read without a YAML parser: every unindented `host:` line is one.
pub fn gh_hosts() -> Vec<String> {
    let dir = std::env::var_os("GH_CONFIG_DIR").map(std::path::PathBuf::from).or_else(|| {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(std::path::PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")))?;
        Some(base.join("gh"))
    });
    let Some(text) = dir.and_then(|d| std::fs::read_to_string(d.join("hosts.yml")).ok()) else { return Vec::new() };
    parse_hosts_yml(&text)
}

fn parse_hosts_yml(text: &str) -> Vec<String> {
    text.lines()
        .filter(|l| !l.starts_with([' ', '\t', '#', '-']) && l.trim_end().ends_with(':'))
        .map(|l| l.trim_end().trim_end_matches(':').trim_matches(['"', '\'']).to_ascii_lowercase())
        .filter(|h| !h.is_empty())
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn gh(owner: &str, repo: &str) -> ForgeRemote {
        ForgeRemote { host: "github.com".into(), owner: owner.into(), repo: repo.into() }
    }

    #[test]
    fn https_and_ssh_forms_all_read_the_same_repository() {
        let want = gh("anomalyco", "rune");
        for url in [
            "https://github.com/anomalyco/rune",
            "https://github.com/anomalyco/rune.git",
            "https://github.com/anomalyco/rune/",
            "http://github.com/anomalyco/rune.git",
            "https://someone@github.com/anomalyco/rune.git",
            "https://x-access-token:secret@github.com/anomalyco/rune.git",
            "git@github.com:anomalyco/rune.git",
            "git@github.com:anomalyco/rune",
            "github.com:anomalyco/rune.git",
            "ssh://git@github.com/anomalyco/rune.git",
            "ssh://git@ssh.github.com:443/anomalyco/rune.git",
            "git://github.com/anomalyco/rune.git",
            "  https://GitHub.com/anomalyco/rune.git\n",
        ] {
            assert_eq!(parse_remote(url, &[]), Some(want.clone()), "{url}");
        }
    }

    #[test]
    fn other_forges_and_local_paths_are_not_github() {
        for url in [
            "https://gitlab.com/group/project.git",
            "git@gitlab.com:group/project.git",
            "https://codeberg.org/a/b",
            "/srv/git/project.git",
            "../sibling",
            "file:///srv/git/project.git",
            "C:/repos/x",
            "https://github.com/only-owner",
            "https://github.com/a/b/c",
        ] {
            assert_eq!(parse_remote(url, &[]), None, "{url}");
        }
    }

    #[test]
    fn enterprise_hosts_are_found_by_name_or_by_gh_and_get_their_own_api() {
        let r = parse_remote("git@github.corp.example:platform/api.git", &[]).unwrap();
        assert_eq!((r.host.as_str(), r.slug().as_str()), ("github.corp.example", "platform/api"));
        assert_eq!(r.api_base(), "https://github.corp.example/api/v3");
        assert_eq!(r.graphql_url(), "https://github.corp.example/api/graphql");

        assert_eq!(parse_remote("https://code.example.com/a/b", &[]), None);
        let known = vec!["code.example.com".to_string()];
        let r = parse_remote("ssh://git@code.example.com:2222/a/b.git", &known).unwrap();
        assert_eq!(r.web_url(), "https://code.example.com/a/b");

        let r = parse_remote("https://acme.ghe.com/team/tool", &[]).unwrap();
        assert_eq!(r.api_base(), "https://api.acme.ghe.com");
        assert_eq!(r.graphql_url(), "https://api.acme.ghe.com/graphql");

        assert_eq!(gh("a", "b").api_base(), "https://api.github.com");
        assert_eq!(gh("a", "b").graphql_url(), "https://api.github.com/graphql");
    }

    #[test]
    fn upstream_wins_over_origin_and_origin_over_the_rest() {
        let remotes = [
            ("mirror", "https://gitlab.com/me/rune.git"),
            ("fork", "git@github.com:me/rune.git"),
            ("origin", "git@github.com:me/rune2.git"),
            ("upstream", "https://github.com/anomalyco/rune.git"),
        ];
        assert_eq!(detect(remotes, &[]), Some(("upstream".into(), gh("anomalyco", "rune"))));
        assert_eq!(detect(remotes[..3].iter().copied(), &[]), Some(("origin".into(), gh("me", "rune2"))));
        assert_eq!(detect(remotes[..2].iter().copied(), &[]), Some(("fork".into(), gh("me", "rune"))));
        assert_eq!(detect(remotes[..1].iter().copied(), &[]), None);
    }

    #[test]
    fn gh_hosts_are_the_unindented_keys() {
        let yml = "github.com:\n    user: me\n    git_protocol: ssh\n    users:\n        me:\n\"ghe.corp.example\":\n    user: me\n";
        assert_eq!(parse_hosts_yml(yml), vec!["github.com".to_string(), "ghe.corp.example".to_string()]);
    }
}
