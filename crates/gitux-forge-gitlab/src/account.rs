//! The signed-in account on a GitLab host, for what isn't tied to one project: where a new
//! project can go, and creating one.

use std::sync::Arc;

use serde::Deserialize;

use crate::client::{HttpTransport, Method, Transport};
use crate::{Error, Project};

/// Where a new project can live: the account's own namespace or a group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Namespace {
    /// The group's id; `None` for the account's own namespace, which needs none.
    pub group_id: Option<u64>,
    /// `viz`, or a group's full path: `team/backend`.
    pub path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    Private,
    Internal,
    Public,
}

impl Visibility {
    pub fn as_str(self) -> &'static str {
        match self {
            Visibility::Private => "private",
            Visibility::Internal => "internal",
            Visibility::Public => "public",
        }
    }
}

/// A project to create. Creating one is an outward action: only once the user confirmed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewProject {
    pub namespace: Namespace,
    pub name: String,
    pub description: String,
    pub visibility: Visibility,
}

/// What GitLab made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedProject {
    /// `group/name`, as GitLab settled it.
    pub full_name: String,
    pub web_url: String,
    pub ssh_url: String,
    pub https_url: String,
}

/// The account a token on a GitLab host belongs to.
#[derive(Clone)]
pub struct Account {
    transport: Arc<dyn Transport>,
}

/// A project path from a name: what GitLab allows (letters, digits, `.`, `_`, `-`), the rest
/// as `-`, never starting or ending with punctuation.
pub fn path_from_name(name: &str) -> String {
    let swapped: String = name.trim().chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '-' }).collect();
    let mut out = String::new();
    for c in swapped.chars() {
        if !(c == '-' && out.ends_with('-')) {
            out.push(c);
        }
    }
    out.trim_matches(|c: char| !c.is_ascii_alphanumeric()).to_string()
}

impl Account {
    pub fn new(transport: Arc<dyn Transport>) -> Self {
        Account { transport }
    }

    /// The account on `host` (`gitlab.com`, or with a port) with the token `glab` or
    /// `GITLAB_TOKEN` gives; `Error::SignedOut` when there is none. Blocks while `glab` runs.
    pub fn connect(host: &str) -> Result<Self, Error> {
        let at = Project::new(host, "");
        let token = crate::auth::token(at.hostname()).ok_or_else(|| Error::SignedOut(at.hostname().to_string()))?;
        Ok(Account { transport: Arc::new(HttpTransport::new(&at, token)) })
    }

    fn get<T: for<'de> Deserialize<'de>>(&self, path: &str) -> Result<T, Error> {
        let body = self.transport.request(Method::Get, path, None)?;
        serde_json::from_str(&body).map_err(|e| Error::Decode(e.to_string()))
    }

    /// The account's namespace first, then the groups it can create projects in (Developer
    /// and up), by path.
    pub fn namespaces(&self) -> Result<Vec<Namespace>, Error> {
        let me: RawUser = self.get("/user")?;
        let mut groups: Vec<RawGroup> = self.get("/groups?min_access_level=30&per_page=100").unwrap_or_default();
        groups.sort_by_key(|g| g.full_path.to_lowercase());
        let mut out = vec![Namespace { group_id: None, path: me.username }];
        out.extend(groups.into_iter().map(|g| Namespace { group_id: Some(g.id), path: g.full_path }));
        Ok(out)
    }

    /// Creates the project, empty, so a push of any history lands on it.
    pub fn create_project(&self, new: &NewProject) -> Result<CreatedProject, Error> {
        let mut body = serde_json::json!({
            "name": new.name,
            "path": path_from_name(&new.name),
            "description": new.description,
            "visibility": new.visibility.as_str(),
            "initialize_with_readme": false,
        });
        if let (Some(id), Some(o)) = (new.namespace.group_id, body.as_object_mut()) {
            o.insert("namespace_id".into(), id.into());
        }
        let answer = self.transport.request(Method::Post, "/projects", Some(&body.to_string()))?;
        let raw: RawCreated = serde_json::from_str(&answer).map_err(|e| Error::Decode(e.to_string()))?;
        Ok(CreatedProject { full_name: raw.path_with_namespace, web_url: raw.web_url, ssh_url: raw.ssh_url_to_repo, https_url: raw.http_url_to_repo })
    }
}

#[derive(Deserialize)]
struct RawUser {
    username: String,
}

#[derive(Deserialize)]
struct RawGroup {
    id: u64,
    full_path: String,
}

#[derive(Deserialize)]
struct RawCreated {
    path_with_namespace: String,
    web_url: String,
    ssh_url_to_repo: String,
    http_url_to_repo: String,
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::fake::FakeTransport;

    const CREATED: &str = r#"{"id":5,"path_with_namespace":"team/new-thing","web_url":"https://gitlab.example.com/team/new-thing",
        "ssh_url_to_repo":"git@gitlab.example.com:team/new-thing.git","http_url_to_repo":"https://gitlab.example.com/team/new-thing.git"}"#;

    #[test]
    fn paths_keep_what_gitlab_allows() {
        assert_eq!(path_from_name("New Thing!"), "New-Thing");
        assert_eq!(path_from_name("  app.v2_x "), "app.v2_x");
        assert_eq!(path_from_name("--a  b--"), "a-b");
    }

    #[test]
    fn namespaces_are_the_account_then_its_groups() {
        let fake = Arc::new(
            FakeTransport::recorded()
                .with(Method::Get, "/user", r#"{"id":1,"username":"viz","name":"Viz"}"#)
                .with(Method::Get, "/groups", r#"[{"id":9,"full_path":"team/backend"},{"id":4,"full_path":"Apps"}]"#),
        );
        let a = Account::new(fake.clone());
        let got = a.namespaces().unwrap();
        assert_eq!(got[0], Namespace { group_id: None, path: "viz".into() });
        assert_eq!(got[1], Namespace { group_id: Some(4), path: "Apps".into() });
        assert_eq!(got[2].path, "team/backend");
        assert!(fake.requests().iter().any(|(_, p, _)| p.contains("min_access_level=30")));
    }

    #[test]
    fn creating_names_the_group_only_when_there_is_one() {
        let fake = Arc::new(FakeTransport::recorded().with(Method::Post, "/projects", CREATED));
        let a = Account::new(fake.clone());
        let new = NewProject {
            namespace: Namespace { group_id: Some(9), path: "team".into() },
            name: "New Thing".into(),
            description: String::new(),
            visibility: Visibility::Internal,
        };
        let made = a.create_project(&new).unwrap();
        assert_eq!(made.full_name, "team/new-thing");
        assert_eq!(made.ssh_url, "git@gitlab.example.com:team/new-thing.git");
        let body: serde_json::Value = serde_json::from_str(fake.requests()[0].2.as_deref().unwrap()).unwrap();
        assert_eq!(body["namespace_id"], 9);
        assert_eq!(body["path"], "New-Thing");
        assert_eq!(body["visibility"], "internal");
        assert_eq!(body["initialize_with_readme"], false);

        a.create_project(&NewProject { namespace: Namespace { group_id: None, path: "viz".into() }, ..new }).unwrap();
        let body: serde_json::Value = serde_json::from_str(fake.requests()[1].2.as_deref().unwrap()).unwrap();
        assert!(body.get("namespace_id").is_none());
    }
}
