//! Create Repository on GitHub or GitLab: makes an empty repository on the signed-in account
//! (or one of its organizations or groups), adds it as a remote and pushes the current branch.
//!
//! Making a repository puts something on the user's account, so the dialog is the
//! confirmation: it names the service, host and owner, and nothing is sent until Create is
//! pressed. Signing in and listing owners only read. Requests run on a worker thread and come
//! back through [`State::poll_publish`]; tests put a fake [`Host`] in `tools.publish_host`
//! and everything runs inline.

use std::sync::{Arc, mpsc};

use gitux_forge_github as gh;
use gitux_forge_gitlab as gl;
use gitux_git::RemoteJob;
use rune::{El, TextEdit, Tx, col, row, text, text_input};
use rune_kit::{Checkbox, Kit, Popover, SegmentedControl, Select};

use crate::modal::{Modal, Tone, button, disabled, field};
use crate::style::{self, ICON_GAP};
use crate::{State, icons};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Service {
    GitHub,
    GitLab,
}

impl Service {
    pub fn name(self) -> &'static str {
        match self {
            Service::GitHub => "GitHub",
            Service::GitLab => "GitLab",
        }
    }

    /// The host signed in to first, or the public one.
    fn default_host(self) -> String {
        match self {
            Service::GitHub => gh::gh_hosts().into_iter().next().unwrap_or_else(|| "github.com".into()),
            Service::GitLab => gl::auth::glab_hosts().into_iter().next().unwrap_or_else(|| "gitlab.com".into()),
        }
    }

    fn sign_in(self) -> &'static str {
        match self {
            Service::GitHub => "gh auth login",
            Service::GitLab => "glab auth login",
        }
    }

    /// The visibilities the service offers, most private first.
    fn visibilities(self) -> &'static [gl::Visibility] {
        match self {
            Service::GitHub => &[gl::Visibility::Private, gl::Visibility::Public],
            Service::GitLab => &[gl::Visibility::Private, gl::Visibility::Internal, gl::Visibility::Public],
        }
    }
}

/// Who can own the new repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Owner {
    GitHub(gh::Owner),
    GitLab(gl::Namespace),
}

impl Owner {
    pub fn label(&self) -> &str {
        match self {
            Owner::GitHub(o) => &o.login,
            Owner::GitLab(n) => &n.path,
        }
    }
}

/// The repository the service made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Made {
    pub full_name: String,
    pub web_url: String,
    pub ssh_url: String,
    pub https_url: String,
}

/// What to make.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub owner: Owner,
    pub name: String,
    pub description: String,
    pub visibility: gl::Visibility,
}

/// A signed-in account on one host of a service.
pub trait Host: Send + Sync {
    /// The account first, then its organizations or groups.
    fn owners(&self) -> Result<Vec<Owner>, String>;
    /// Makes the repository: the one call that writes.
    fn create(&self, r: &Request) -> Result<Made, String>;
}

impl<T: gh::Transport> Host for gh::Account<T> {
    fn owners(&self) -> Result<Vec<Owner>, String> {
        Ok(gh::Account::owners(self).map_err(|e| e.to_string())?.into_iter().map(Owner::GitHub).collect())
    }

    fn create(&self, r: &Request) -> Result<Made, String> {
        let Owner::GitHub(owner) = r.owner.clone() else { return Err("That owner isn't on GitHub.".into()) };
        let new = gh::NewRepository { owner, name: r.name.clone(), description: r.description.clone(), private: r.visibility != gl::Visibility::Public };
        let m = self.create_repository(&new).map_err(|e| e.to_string())?;
        Ok(Made { full_name: m.full_name, web_url: m.web_url, ssh_url: m.ssh_url, https_url: m.https_url })
    }
}

impl Host for gl::Account {
    fn owners(&self) -> Result<Vec<Owner>, String> {
        Ok(self.namespaces().map_err(|e| e.to_string())?.into_iter().map(Owner::GitLab).collect())
    }

    fn create(&self, r: &Request) -> Result<Made, String> {
        let Owner::GitLab(namespace) = r.owner.clone() else { return Err("That namespace isn't on GitLab.".into()) };
        let new = gl::NewProject { namespace, name: r.name.clone(), description: r.description.clone(), visibility: r.visibility };
        let m = self.create_project(&new).map_err(|e| e.to_string())?;
        Ok(Made { full_name: m.full_name, web_url: m.web_url, ssh_url: m.ssh_url, https_url: m.https_url })
    }
}

/// Whether `glab` clones over SSH on `host`.
fn glab_prefers_ssh(host: &str) -> bool {
    std::process::Command::new("glab")
        .args(["config", "get", "git_protocol", "--host", host])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "ssh")
}

/// Signing in on the worker thread: the account, who can own a repository, and whether the
/// CLI clones over SSH there.
type Connected = Result<(Arc<dyn Host>, Vec<Owner>, bool), String>;

fn connect(service: Service, host: &str) -> Connected {
    let not_signed_in = || format!("Not signed in to {host}. Run `{}` in a terminal, then try again.", service.sign_in());
    let (account, ssh): (Arc<dyn Host>, bool) = match service {
        Service::GitHub => {
            let (a, _) = gh::account(host).ok_or_else(not_signed_in)?;
            (Arc::new(a), gh::prefers_ssh(host))
        }
        Service::GitLab => {
            let a = gl::Account::connect(host).map_err(|e| match e {
                gl::Error::SignedOut(_) => not_signed_in(),
                e => e.to_string(),
            })?;
            (Arc::new(a), glab_prefers_ssh(host))
        }
    };
    let owners = account.owners()?;
    Ok((account, owners, ssh))
}

enum Msg {
    Connected(String, Connected),
    Created(Result<Made, String>),
}

/// The Create Repository dialog while it is open.
pub struct Publish {
    pub service: Service,
    pub host: TextEdit,
    pub name: TextEdit,
    pub description: TextEdit,
    pub remote: TextEdit,
    pub visibility: gl::Visibility,
    pub owners: Vec<Owner>,
    pub owner: usize,
    pub owner_open: bool,
    /// The remote's URL is the SSH one, not HTTPS.
    pub ssh: bool,
    pub add_remote: bool,
    pub push: bool,
    /// The account, and the host it is on; `None` until signed in.
    account: Option<(String, Arc<dyn Host>)>,
    pub connecting: bool,
    pub sending: bool,
    pub error: Option<String>,
    jobs: Option<(mpsc::Sender<Msg>, mpsc::Receiver<Msg>)>,
}

impl Publish {
    /// Signed in on the host the field names.
    pub fn ready(&self) -> bool {
        self.account.as_ref().is_some_and(|(h, _)| *h == self.host.text.trim())
    }
}

/// A remote name for the new repository: `origin` when that's free, else the service's name.
fn free_remote_name(taken: &[&str], service: Service) -> String {
    let base = service.name().to_lowercase();
    ["origin".to_string(), base.clone()]
        .into_iter()
        .chain((2..).map(|i| format!("{base}-{i}")))
        .find(|n| !taken.contains(&n.as_str()))
        .unwrap_or(base)
}

impl State {
    /// Opens Create Repository for `service`, or for whichever service is signed in.
    pub(crate) fn open_publish(&mut self, service: Option<Service>) {
        self.tools.publish_menu = false;
        let Some(repo) = &self.repo else { return };
        let service = service.unwrap_or_else(|| {
            if gh::gh_hosts().is_empty() && !gl::auth::glab_hosts().is_empty() { Service::GitLab } else { Service::GitHub }
        });
        let name = repo.root().file_name().and_then(|n| n.to_str()).unwrap_or("repository").to_string();
        let taken: Vec<&str> = self.refs_info.remotes.iter().map(|r| r.name.as_str()).collect();
        let mut name = TextEdit::new(&name);
        name.focused = true;
        self.tools.publish = Some(Publish {
            service,
            host: TextEdit::new(self.publish_default_host(service)),
            name,
            description: TextEdit::default(),
            remote: TextEdit::new(free_remote_name(&taken, service)),
            visibility: gl::Visibility::Private,
            owners: Vec::new(),
            owner: 0,
            owner_open: false,
            ssh: false,
            add_remote: true,
            push: self.head.is_some() && !self.commits.is_empty(),
            account: None,
            connecting: false,
            sending: false,
            error: None,
            jobs: None,
        });
        self.publish_connect();
    }

    fn publish_default_host(&self, service: Service) -> String {
        if self.tools.publish_host.is_some() {
            return match service {
                Service::GitHub => "github.com".into(),
                Service::GitLab => "gitlab.com".into(),
            };
        }
        service.default_host()
    }

    fn publish_switch(&mut self, service: Service) {
        let host = self.publish_default_host(service);
        let taken: Vec<String> = self.refs_info.remotes.iter().map(|r| r.name.clone()).collect();
        let Some(d) = &mut self.tools.publish else { return };
        if d.service == service || d.sending {
            return;
        }
        let was = free_remote_name(&taken.iter().map(String::as_str).collect::<Vec<_>>(), d.service);
        d.service = service;
        d.host = TextEdit::new(&host);
        if d.remote.text == was {
            d.remote = TextEdit::new(free_remote_name(&taken.iter().map(String::as_str).collect::<Vec<_>>(), service));
        }
        if !service.visibilities().contains(&d.visibility) {
            d.visibility = gl::Visibility::Private;
        }
        self.publish_connect();
    }

    /// Signs in on the dialog's host and lists who can own the repository. Only reads.
    fn publish_connect(&mut self) {
        let fake = self.tools.publish_host.clone();
        let waker = self.waker.clone();
        let Some(d) = &mut self.tools.publish else { return };
        let host = d.host.text.trim().to_string();
        if host.is_empty() {
            d.error = Some(format!("Name the {} host.", d.service.name()));
            return;
        }
        d.account = None;
        d.owners.clear();
        d.owner = 0;
        d.error = None;
        d.connecting = true;
        let service = d.service;
        if let Some(fake) = fake {
            let found = fake.owners().map(|o| (fake.clone(), o, true));
            self.publish_msg(Msg::Connected(host, found));
            return;
        }
        let (send, _) = d.jobs.get_or_insert_with(mpsc::channel);
        let send = send.clone();
        std::thread::spawn(move || {
            if send.send(Msg::Connected(host.clone(), connect(service, &host))).is_ok()
                && let Some(w) = waker
            {
                w();
            }
        });
    }

    /// Makes the repository: the one step that writes to the service.
    pub(crate) fn publish_create(&mut self) {
        let taken: Vec<String> = self.refs_info.remotes.iter().map(|r| r.name.clone()).collect();
        let waker = self.waker.clone();
        let inline = self.tools.publish_host.is_some();
        let Some(d) = &mut self.tools.publish else { return };
        if d.sending || d.connecting || !d.ready() {
            return;
        }
        let (Some((_, account)), Some(owner)) = (d.account.clone(), d.owners.get(d.owner).cloned()) else { return };
        let name = d.name.text.trim().to_string();
        let remote = d.remote.text.trim().to_string();
        if name.is_empty() {
            d.error = Some("Give the repository a name.".into());
            return;
        }
        if d.add_remote && remote.is_empty() {
            d.error = Some("Name the remote.".into());
            return;
        }
        if d.add_remote && taken.contains(&remote) {
            d.error = Some(format!("There's already a remote called {remote}."));
            return;
        }
        d.sending = true;
        d.error = None;
        let req = Request { owner, name, description: d.description.text.trim().to_string(), visibility: d.visibility };
        if inline {
            let made = account.create(&req);
            self.publish_msg(Msg::Created(made));
            return;
        }
        let (send, _) = d.jobs.get_or_insert_with(mpsc::channel);
        let send = send.clone();
        std::thread::spawn(move || {
            if send.send(Msg::Created(account.create(&req))).is_ok()
                && let Some(w) = waker
            {
                w();
            }
        });
    }

    /// Takes in what the worker finished.
    pub(crate) fn poll_publish(&mut self) -> bool {
        let Some((_, rx)) = self.tools.publish.as_ref().and_then(|d| d.jobs.as_ref()) else { return false };
        let msgs: Vec<Msg> = rx.try_iter().collect();
        let any = !msgs.is_empty();
        for m in msgs {
            self.publish_msg(m);
        }
        any
    }

    fn publish_msg(&mut self, m: Msg) {
        let Some(d) = &mut self.tools.publish else { return };
        match m {
            Msg::Connected(host, result) => {
                // A reply for a host the field no longer names is stale.
                if host != d.host.text.trim() {
                    return;
                }
                d.connecting = false;
                match result {
                    Ok((account, owners, ssh)) => {
                        d.account = Some((host, account));
                        d.owners = owners;
                        d.ssh = ssh;
                    }
                    Err(e) => d.error = Some(e),
                }
            }
            Msg::Created(Err(e)) => {
                d.sending = false;
                d.error = Some(e);
            }
            Msg::Created(Ok(made)) => {
                let Some(d) = self.tools.publish.take() else { return };
                self.publish_done(&d, &made);
            }
        }
    }

    /// The repository exists: add it as a remote and push, as the dialog asked.
    fn publish_done(&mut self, d: &Publish, made: &Made) {
        let host = d.host.text.trim();
        let created = format!("Created {} on {host}.", made.full_name);
        if !d.add_remote {
            self.notice = Some(format!("{created} {}", made.web_url));
            return;
        }
        let remote = d.remote.text.trim().to_string();
        let url = if d.ssh { &made.ssh_url } else { &made.https_url };
        if !self.run(|r| r.add_remote(&remote, url)) {
            let why = self.notice.take().unwrap_or_default();
            self.notice = Some(format!("{created} Adding it as {remote} failed: {why}"));
            return;
        }
        self.notice = Some(created);
        if d.push
            && let Some(branch) = self.head.clone()
        {
            self.start_job(RemoteJob::Push { remote, target: branch.clone(), branch, set_upstream: true, tags: false, force_with_lease: false });
        }
    }

    fn publish_owner(&mut self, label: &str) {
        if let Some(d) = &mut self.tools.publish {
            d.owner_open = false;
            if let Some(i) = d.owners.iter().position(|o| o.label() == label) {
                d.owner = i;
            }
        }
    }
}

/// The Remotes heading's +: Add Remote, or a new repository on GitHub or GitLab.
pub(crate) fn remotes_add(s: &State, k: &Kit, layer: &mut Vec<El>, add_remote: fn(&mut State)) -> El {
    let plus = style::icon_button(&rune_kit::glyphs::PLUS, "Add a remote")
        .on_press(|s: &mut State| s.tools.publish_menu = !s.tools.publish_menu)
        .build(k)
        .key("remote-add-menu");
    let r = |key: &str, icon: &'static rune::Icon, label: &str| {
        row()
            .key(key.to_string())
            .w_full()
            .h(style::ROW_H + 6.0)
            .px(style::GUTTER)
            .gap(ICON_GAP)
            .items_center()
            .hover(style::raised())
            .child(style::glyph(icon, style::dim()))
            .child(text(label.to_string()).font(style::BODY).color(style::text()))
    };
    let mut pop = Popover::new("remote-add-popover")
        .trigger(plus)
        .open(s.tools.publish_menu)
        .width(240.0)
        .padding(4.0)
        .arrow(false)
        .surface_fill(style::surface())
        .on_close(|s: &mut State| s.tools.publish_menu = false);
    if s.tools.publish_menu {
        pop = pop
            .child(r("remote-add", &icons::LINK, "Add Remote…").on_press(move |s: &mut State| {
                s.tools.publish_menu = false;
                add_remote(s);
            }))
            .child(r("publish-github", &icons::PUSH, "Create GitHub Repository…").on_press(|s: &mut State| s.open_publish(Some(Service::GitHub))))
            .child(r("publish-gitlab", &icons::PUSH, "Create GitLab Repository…").on_press(|s: &mut State| s.open_publish(Some(Service::GitLab))));
    }
    col().child(pop.build(k, layer))
}

fn line(key: &str, ink: rune::Color, msg: &str) -> El {
    row()
        .key(key.to_string())
        .w_full()
        .gap(ICON_GAP)
        .items_start()
        .child(rune::icon(&icons::WARNING, style::ICON).color(ink))
        .child(text(msg.to_string()).font(rune::TextStyle { line_height: 16.0, ..style::BODY }).color(style::dim()).grow(1.0).min_w(0.0).wrap())
}

/// The dialog, while open.
pub(crate) fn view(s: &State, k: &Kit, layer: &mut Vec<El>) {
    let Some(d) = &s.tools.publish else { return };
    let services = SegmentedControl::new(&["GitHub", "GitLab"], Some(usize::from(d.service == Service::GitLab)))
        .label("Service")
        .on_pick(|s: &mut State, i: usize, _: &mut Tx| s.publish_switch(if i == 1 { Service::GitLab } else { Service::GitHub }))
        .build(k)
        .key("publish-service");
    let host = text_input(&d.host, style::BODY)
        .key("publish-host")
        .label("Host")
        .placeholder("github.com", style::faint())
        .color(style::text())
        .on_edit_opt(|s: &mut State| s.tools.publish.as_mut().map(|d| &mut d.host))
        .on_submit(|s: &mut State, _| s.publish_connect());
    let labels: Vec<&str> = d.owners.iter().map(Owner::label).collect();
    let current = d.owners.get(d.owner).map(|o| o.label().to_string());
    let owner: El = if d.owners.is_empty() {
        let says = if d.connecting { "Signing in…" } else { "—" };
        row().h(30.0).items_center().child(text(says).font(style::BODY).color(style::faint())).key("publish-owner")
    } else {
        Select::new("publish-owner", &labels)
            .current(current.as_deref())
            .current_label(current.clone())
            .width(220.0)
            .open(d.owner_open)
            .surface_fill(style::surface())
            .on_toggle(|s: &mut State| {
                if let Some(d) = &mut s.tools.publish {
                    d.owner_open = !d.owner_open;
                }
            })
            .on_close(|s: &mut State| {
                if let Some(d) = &mut s.tools.publish {
                    d.owner_open = false;
                }
            })
            .on_choose(|s: &mut State, picked: &str, _: &mut Tx| s.publish_owner(picked))
            .build(k, layer)
    };
    let name = text_input(&d.name, style::BODY)
        .key("publish-name")
        .label("Name")
        .placeholder("Repository name", style::faint())
        .color(style::text())
        .on_edit_opt(|s: &mut State| s.tools.publish.as_mut().map(|d| &mut d.name))
        .on_submit(|s: &mut State, _| s.publish_create());
    let description = text_input(&d.description, style::BODY)
        .key("publish-description")
        .label("Description")
        .placeholder("Optional", style::faint())
        .color(style::text())
        .on_edit_opt(|s: &mut State| s.tools.publish.as_mut().map(|d| &mut d.description))
        .on_submit(|s: &mut State, _| s.publish_create());
    let kinds = d.service.visibilities();
    let names: Vec<&str> = kinds
        .iter()
        .map(|v| match v {
            gl::Visibility::Private => "Private",
            gl::Visibility::Internal => "Internal",
            gl::Visibility::Public => "Public",
        })
        .collect();
    let visibility = SegmentedControl::new(&names, kinds.iter().position(|v| *v == d.visibility))
        .label("Visibility")
        .on_pick(|s: &mut State, i: usize, _: &mut Tx| {
            if let Some(d) = &mut s.tools.publish
                && let Some(v) = d.service.visibilities().get(i)
            {
                d.visibility = *v;
            }
        })
        .build(k)
        .key("publish-visibility");
    let add = Checkbox::new(d.add_remote)
        .label("Add it as a remote")
        .on_toggle(|s: &mut State| {
            if let Some(d) = &mut s.tools.publish {
                d.add_remote = !d.add_remote;
            }
        })
        .build(k)
        .key("publish-add-remote");
    let remote = text_input(&d.remote, style::BODY)
        .key("publish-remote")
        .label("Remote name")
        .color(style::text())
        .on_edit_opt(|s: &mut State| s.tools.publish.as_mut().map(|d| &mut d.remote));
    let ssh = Checkbox::new(d.ssh)
        .label("Use the SSH URL")
        .on_toggle(|s: &mut State| {
            if let Some(d) = &mut s.tools.publish {
                d.ssh = !d.ssh;
            }
        })
        .build(k)
        .key("publish-ssh");
    let branch = s.head.clone();
    let push = Checkbox::new(d.push && d.add_remote && branch.is_some())
        .label(match &branch {
            Some(b) => format!("Push {b} and track it"),
            None => "Push the current branch (none is checked out)".into(),
        })
        .on_toggle(|s: &mut State| {
            if let Some(d) = &mut s.tools.publish {
                d.push = !d.push;
            }
        })
        .build(k)
        .key("publish-push");
    let side = |a: El, b: El| row().w_full().gap(12.0).items_end().child(col().w(0.0).grow(1.0).min_w(0.0).child(a)).child(col().w(0.0).grow(1.0).min_w(0.0).child(b));
    let labelled = |l: &str, e: El| col().w_full().gap(6.0).child(style::label(l)).child(e);
    let where_to = match d.owners.get(d.owner) {
        Some(o) => format!("{}/{}/{}", d.host.text.trim(), o.label(), d.name.text.trim()),
        None => d.host.text.trim().to_string(),
    };
    let mut m = Modal::new("publish", format!("Create {} Repository", d.service.name()), &icons::PUSH, |s| s.tools.publish = None)
        .width(520.0)
        .description(format!(
            "This creates an empty repository on your {} account at {where_to}. Nothing is created until you press Create Repository.",
            d.service.name()
        ))
        .child(services)
        .child(side(field("Host", host), labelled("Owner", owner)))
        .child(field("Name", name))
        .child(field("Description", description))
        .child(labelled("Visibility", visibility))
        .child(add);
    if d.add_remote {
        m = m.child(side(field("Remote name", remote), col().h(30.0).justify_center().child(ssh))).child(push);
    }
    if d.account.is_some() && !d.ready() && !d.connecting {
        m = m.child(line("publish-host-changed", style::dim(), "Press Enter in Host to sign in there."));
    }
    if let Some(e) = &d.error {
        m = m.child(line("publish-error", style::danger(), e));
    }
    let ready = d.ready() && !d.sending && !d.connecting && !d.owners.is_empty();
    let label = if d.sending { "Creating…" } else { "Create Repository" };
    let ok = if ready { button("publish-ok", label, Tone::Primary).on_press(|s: &mut State| s.publish_create()) } else { disabled("publish-ok", label, Tone::Primary) };
    m.action(button("publish-cancel", "Cancel", Tone::Plain).on_press(|s: &mut State| s.tools.publish = None)).action(ok).build(k, layer);
}

/// The palette's commands.
pub const COMMANDS: &[crate::palette::Command] = &[
    crate::palette::Command { id: "remote.create-github", title: "Create GitHub repository…", keys: None, run: |s, _| s.open_publish(Some(Service::GitHub)) },
    crate::palette::Command { id: "remote.create-gitlab", title: "Create GitLab repository…", keys: None, run: |s, _| s.open_publish(Some(Service::GitLab)) },
];

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::path::Path;
    use std::process::Command;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::forge::tests::{Forge, press, runtime};
    use gitux_forge_github::FixtureTransport;

    type Fake = gh::Account<FixtureTransport>;

    /// GitHub as a fixture: the account `viz` in the organization `anomalyco`; a new
    /// repository's SSH URL is `bare`, a real repository the push can land in.
    fn github(bare: &Path, create: bool) -> Arc<Fake> {
        let mut t = FixtureTransport::new().route("GET /user", r#"{"login":"viz"}"#).route("GET /user/orgs", r#"[{"login":"anomalyco"}]"#);
        if create {
            let made = format!(
                r#"{{"full_name":"anomalyco/work","html_url":"https://github.com/anomalyco/work","ssh_url":"{}","clone_url":"https://github.com/anomalyco/work.git"}}"#,
                bare.to_str().unwrap()
            );
            t = t.route("POST /orgs/anomalyco/repos", &made);
        }
        Arc::new(gh::Account::new("github.com", t))
    }

    fn posts(a: &Fake) -> Vec<(String, Option<String>)> {
        a.transport().sent().into_iter().filter(|(l, _)| l.starts_with("POST")).collect()
    }

    /// The fixture repository without its remote, and a bare repository to publish to.
    fn unpublished(name: &str) -> (Forge, std::path::PathBuf) {
        let repo = Forge::new(name);
        repo.git(&["remote", "remove", "origin"]);
        let bare = repo.0.join("published.git");
        repo.git(&["init", "-q", "--bare", bare.to_str().unwrap()]);
        (repo, bare)
    }

    #[test]
    fn the_dialog_is_the_confirmation_then_adds_the_remote_and_pushes() {
        let (repo, bare) = unpublished("publish");
        let account = github(&bare, true);
        let mut s = State::load(repo.work());
        s.tools.publish_host = Some(account.clone());
        let mut rt = runtime(s);

        press(&mut rt, "remote-add-menu");
        press(&mut rt, "publish-github");
        {
            let d = rt.state.tools.publish.as_ref().expect("the dialog opens");
            assert_eq!(d.service, Service::GitHub);
            assert_eq!(d.name.text, "work", "named after the folder");
            assert_eq!(d.remote.text, "origin", "origin is free");
            assert_eq!(d.visibility, gl::Visibility::Private);
            assert!(d.ready() && d.add_remote && d.push);
            let owners: Vec<_> = d.owners.iter().map(Owner::label).collect();
            assert_eq!(owners, ["viz", "anomalyco"]);
        }
        assert!(posts(&account).is_empty(), "signing in only reads");
        press(&mut rt, "publish-cancel");
        assert!(rt.state.tools.publish.is_none());
        assert!(posts(&account).is_empty(), "Cancel sends nothing");

        rt.update(|s, _| s.open_publish(Some(Service::GitHub)));
        rt.update(|s, _| s.publish_owner("anomalyco"));
        rt.frame(1.0 / 60.0);
        press(&mut rt, "publish-ok");
        let sent = posts(&account);
        assert_eq!(sent.len(), 1, "one repository is made");
        assert_eq!(sent[0].0, "POST /orgs/anomalyco/repos");
        let body = sent[0].1.clone().unwrap();
        assert!(body.contains(r#""name":"work""#) && body.contains(r#""private":true"#), "{body}");
        assert!(rt.state.tools.publish.is_none(), "the dialog closes");
        let remotes: Vec<_> = rt.state.refs_info.remotes.iter().map(|r| (r.name.clone(), r.url.clone())).collect();
        assert_eq!(remotes, [("origin".to_string(), bare.to_str().unwrap().to_string())], "the SSH URL, as gh prefers");

        // The branch goes up in the background and tracks the new remote.
        let deadline = Instant::now() + Duration::from_secs(20);
        while rt.state.op.is_some() {
            assert!(Instant::now() < deadline, "the push never finished");
            rt.update(|s, _| {
                s.poll();
            });
            std::thread::sleep(Duration::from_millis(20));
        }
        let pushed = Command::new("git").args(["--git-dir", bare.to_str().unwrap(), "branch", "--list"]).output().unwrap();
        assert!(String::from_utf8_lossy(&pushed.stdout).contains("graph-lanes"));
        assert_eq!(repo.git(&["rev-parse", "--abbrev-ref", "graph-lanes@{upstream}"]), "origin/graph-lanes");
    }

    #[test]
    fn pushing_with_no_remote_offers_the_dialog() {
        let (repo, bare) = unpublished("publish-push");
        let mut s = State::load(repo.work());
        s.tools.publish_host = Some(github(&bare, false));
        s.push_branch("graph-lanes");
        assert!(s.tools.publish.is_some());
        assert_eq!(s.notice, None);
    }

    #[test]
    fn a_refusal_keeps_the_dialog_with_the_reason_and_a_taken_name_is_caught() {
        let repo = Forge::new("publish-refused");
        let account = github(&repo.0, false);
        let mut s = State::load(repo.work());
        s.tools.publish_host = Some(account.clone());
        s.open_publish(Some(Service::GitLab));
        s.publish_switch(Service::GitHub);
        let d = s.tools.publish.as_mut().unwrap();
        assert_eq!(d.remote.text, "github", "origin is taken");
        d.remote = TextEdit::new("origin");
        s.publish_create();
        assert!(s.tools.publish.as_ref().unwrap().error.as_deref().unwrap().contains("already a remote called origin"));
        assert!(posts(&account).is_empty());

        s.tools.publish.as_mut().unwrap().remote = TextEdit::new("github");
        s.publish_create();
        let d = s.tools.publish.as_ref().expect("the dialog stays");
        assert!(!d.sending);
        assert!(d.error.as_deref().unwrap().contains("no fixture"), "{:?}", d.error);
        assert_eq!(s.refs_info.remotes.len(), 1, "no remote added");
    }

    #[test]
    fn gitlab_offers_internal_and_github_does_not() {
        assert_eq!(Service::GitLab.visibilities().len(), 3);
        assert!(!Service::GitHub.visibilities().contains(&gl::Visibility::Internal));
        assert_eq!(free_remote_name(&["origin", "gitlab"], Service::GitLab), "gitlab-2");
    }
}
