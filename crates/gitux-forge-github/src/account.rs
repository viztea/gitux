//! The signed-in account on a GitHub host, for what isn't tied to one repository: who can own
//! a new repository, and creating one.

use serde::Deserialize;
use serde_json::json;

use crate::auth::{TokenSource, find_token};
use crate::remote::ForgeRemote;
use crate::transport::{HttpTransport, Method, Transport};
use crate::Error;

/// Who a new repository can belong to: the account itself or one of its organizations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owner {
    pub login: String,
    /// An organization, not the signed-in user.
    pub org: bool,
}

/// A repository to create. Creating one is an outward action: only once the user confirmed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRepository {
    pub owner: Owner,
    pub name: String,
    pub description: String,
    pub private: bool,
}

/// What GitHub made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedRepository {
    /// `owner/name`, as GitHub settled it (it swaps characters it doesn't allow for `-`).
    pub full_name: String,
    pub web_url: String,
    pub ssh_url: String,
    pub https_url: String,
}

/// The account a token on `host` belongs to.
pub struct Account<T: Transport> {
    host: String,
    transport: T,
}

impl<T: Transport> Account<T> {
    pub fn new(host: &str, transport: T) -> Self {
        Account { host: host.to_string(), transport }
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    fn get<D: for<'de> Deserialize<'de>>(&self, path: &str) -> Result<D, Error> {
        let text = self.transport.send(Method::Get, path, None)?;
        serde_json::from_str(&text).map_err(|e| Error::Json(format!("{path}: {e}")))
    }

    /// The account first, then its organizations by name.
    pub fn owners(&self) -> Result<Vec<Owner>, Error> {
        let me: RawLogin = self.get("/user")?;
        // Without `read:org` this fails: the account alone can still own the repository.
        let mut orgs: Vec<RawLogin> = self.get("/user/orgs?per_page=100").unwrap_or_default();
        orgs.sort_by_key(|o| o.login.to_lowercase());
        let mut out = vec![Owner { login: me.login, org: false }];
        out.extend(orgs.into_iter().map(|o| Owner { login: o.login, org: true }));
        Ok(out)
    }

    /// Creates the repository, empty: no README, licence or .gitignore, so a push of any
    /// history lands on it.
    pub fn create_repository(&self, new: &NewRepository) -> Result<CreatedRepository, Error> {
        let path = if new.owner.org { format!("/orgs/{}/repos", new.owner.login) } else { "/user/repos".to_string() };
        let body = json!({
            "name": new.name,
            "description": new.description,
            "private": new.private,
            "auto_init": false,
        })
        .to_string();
        let text = self.transport.send(Method::Post, &path, Some(&body))?;
        let raw: RawRepo = serde_json::from_str(&text).map_err(|e| Error::Json(format!("create: {e}")))?;
        Ok(CreatedRepository { full_name: raw.full_name, web_url: raw.html_url, ssh_url: raw.ssh_url, https_url: raw.clone_url })
    }
}

/// The account `gh` (or a token in the environment) is signed in to on `host`; `None` when
/// there's no token. Blocks while `gh` runs.
pub fn account(host: &str) -> Option<(Account<HttpTransport>, TokenSource)> {
    let (token, source) = find_token(host)?;
    let remote = ForgeRemote { host: host.to_string(), owner: String::new(), repo: String::new() };
    Some((Account::new(host, HttpTransport::new(remote, token)), source))
}

/// Whether `gh` clones over SSH on `host` (`gh config get git_protocol`); HTTPS otherwise.
pub fn prefers_ssh(host: &str) -> bool {
    std::process::Command::new("gh")
        .args(["config", "get", "git_protocol", "--host", host])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "ssh")
}

#[derive(Deserialize, Default)]
struct RawLogin {
    login: String,
}

#[derive(Deserialize)]
struct RawRepo {
    full_name: String,
    html_url: String,
    ssh_url: String,
    clone_url: String,
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::transport::FixtureTransport;

    const CREATED: &str = r#"{"full_name":"anomalyco/new-thing","html_url":"https://github.com/anomalyco/new-thing",
        "ssh_url":"git@github.com:anomalyco/new-thing.git","clone_url":"https://github.com/anomalyco/new-thing.git","private":true}"#;

    #[test]
    fn owners_are_the_account_then_its_organizations() {
        let t = FixtureTransport::new()
            .route("GET /user", r#"{"login":"viz","id":1}"#)
            .route("GET /user/orgs", r#"[{"login":"zeta"},{"login":"Anomalyco"}]"#);
        let a = Account::new("github.com", t);
        let owners = a.owners().unwrap();
        let names: Vec<_> = owners.iter().map(|o| (o.login.as_str(), o.org)).collect();
        assert_eq!(names, [("viz", false), ("Anomalyco", true), ("zeta", true)]);
    }

    #[test]
    fn without_organizations_the_account_still_owns() {
        let a = Account::new("github.com", FixtureTransport::new().route("GET /user", r#"{"login":"viz"}"#));
        assert_eq!(a.owners().unwrap(), [Owner { login: "viz".into(), org: false }]);
    }

    #[test]
    fn creating_posts_to_the_owner_and_reads_the_urls() {
        let t = FixtureTransport::new().route("POST /orgs/anomalyco/repos", CREATED).route("POST /user/repos", CREATED);
        let a = Account::new("github.com", t);
        let new = NewRepository {
            owner: Owner { login: "anomalyco".into(), org: true },
            name: "new-thing".into(),
            description: "A thing".into(),
            private: true,
        };
        let made = a.create_repository(&new).unwrap();
        assert_eq!(made.full_name, "anomalyco/new-thing");
        assert_eq!(made.ssh_url, "git@github.com:anomalyco/new-thing.git");
        let (line, body) = a.transport().sent().pop().unwrap();
        assert_eq!(line, "POST /orgs/anomalyco/repos");
        let body: serde_json::Value = serde_json::from_str(&body.unwrap()).unwrap();
        assert_eq!(body, json!({"name":"new-thing","description":"A thing","private":true,"auto_init":false}));

        let mine = NewRepository { owner: Owner { login: "viz".into(), org: false }, ..new };
        a.create_repository(&mine).unwrap();
        assert_eq!(a.transport().sent().pop().unwrap().0, "POST /user/repos");
    }
}

/// Against the real GitHub with the signed-in `gh`: only reads. `cargo test -- --ignored`.
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod live {
    #[test]
    #[ignore = "talks to github.com"]
    fn owners_from_the_real_account() {
        let (a, _) = super::account("github.com").expect("gh is signed in");
        let owners = a.owners().unwrap();
        assert!(!owners.is_empty() && !owners[0].org);
        println!("{} owner(s); first is the account", owners.len());
    }
}
