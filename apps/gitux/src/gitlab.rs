//! GitLab for the open repository: which project its remotes point at, its open
//! merge requests, issues and pipelines, read on background threads the way
//! remote ops run, and the actions on them (check out, open on GitLab, create a
//! merge request). The views are in `gitlab_view`.
//!
//! Nothing here stores a token: `gitux_forge_gitlab::auth` borrows `glab`'s,
//! and the client that holds it lives only as long as this tab's state.

use std::sync::{Arc, mpsc};

use gitux_forge_gitlab::{
  Client, Error, MergeRequest, MergeRequestDetail, NewMergeRequest, Overview, Project, Status
};
use rune::TextEdit;

use crate::State;

/// Makes a client for a project, on a worker thread: finds a token and
/// connects. Tests swap in one over recorded fixtures.
pub(crate) type Connector = Arc<dyn Fn(&Project) -> Result<Client, Error> + Send + Sync>;

/// Where the GitLab integration stands for this repository.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) enum Phase {
  /// No remote points at a GitLab.
  #[default]
  Off,
  Loading,
  /// No token for this host; `glab auth login` fixes it.
  SignedOut,
  Failed(String),
  Ready
}

/// A worker's answer.
enum Msg {
  Overview(u64, Result<(Client, Overview), Error>),
  Detail(u64, Result<MergeRequestDetail, Error>),
  Created(Result<MergeRequest, Error>),
  CheckedOut(Result<(), String>),
  /// The jobs of the pipeline for commit `id`.
  Jobs(String, Result<Vec<gitux_forge_gitlab::Job>, Error>)
}

/// The Create Merge Request dialog's fields.
pub(crate) struct CreateForm {
  pub source: String,
  pub title: TextEdit,
  pub description: TextEdit,
  pub target: TextEdit,
  pub draft: bool,
  /// Whether the source branch has an upstream: GitLab needs it pushed.
  pub pushed: bool,
  /// Why the last try failed.
  pub error: Option<String>,
  /// A create request is on its way.
  pub sending: bool
}

pub(crate) struct GitLab {
  /// The remote the project was found on, and the project.
  pub remote: Option<String>,
  pub project: Option<Project>,
  pub phase: Phase,
  pub overview: Overview,
  /// The merge request shown in place of the commit panel, and its details once
  /// read.
  pub shown: Option<u64>,
  pub detail: Option<Result<MergeRequestDetail, String>>,
  pub create: Option<CreateForm>,
  /// A checkout of a merge request's branch is running.
  pub checking_out: bool,
  /// The remotes the project was last looked for in.
  seen_remotes: Option<Vec<(String, String)>>,
  /// Hosts `glab` is configured for; read once.
  known_hosts: Option<Vec<String>>,
  /// SSH hostnames `glab` maps to its hosts (SSH host, host); read once.
  ssh_hosts: Option<Vec<(String, String)>>,
  pub(crate) connector: Connector,
  client: Option<Client>,
  /// Which overview load is the newest; older answers are dropped.
  generation: u64,
  send: mpsc::Sender<Msg>,
  recv: mpsc::Receiver<Msg>,
  /// Requests still out, for tests to wait on.
  pending: usize,
  /// A field for edits that land while no dialog is open.
  spare: TextEdit,
  /// URLs opened, in tests instead of starting a browser.
  #[cfg(test)]
  pub opened: Vec<String>
}

impl Default for GitLab {
  fn default() -> Self {
    let (send, recv) = mpsc::channel();
    GitLab {
      remote: None,
      project: None,
      phase: Phase::Off,
      overview: Overview::default(),
      shown: None,
      detail: None,
      create: None,
      checking_out: false,
      seen_remotes: None,
      known_hosts: None,
      ssh_hosts: None,
      connector: default_connector(),
      client: None,
      generation: 0,
      send,
      recv,
      pending: 0,
      spare: TextEdit::default(),
      #[cfg(test)]
      opened: Vec::new()
    }
  }
}

/// The app's connector: a token from `glab` or `GITLAB_TOKEN`, then HTTPS.
#[cfg(not(test))]
fn default_connector() -> Connector {
  Arc::new(|p: &Project| Client::connect(p.clone()))
}

/// Tests never touch the network: without a fixture connector, nobody is signed
/// in.
#[cfg(test)]
fn default_connector() -> Connector {
  Arc::new(|p: &Project| Err(Error::SignedOut(p.hostname().to_string())))
}

#[cfg(not(test))]
fn glab_hosts() -> Vec<String> {
  gitux_forge_gitlab::auth::glab_hosts()
}

/// Tests don't read the user's `glab` configuration.
#[cfg(test)]
fn glab_hosts() -> Vec<String> {
  Vec::new()
}

impl GitLab {
  pub(crate) fn ready(&self) -> bool {
    self.phase == Phase::Ready
  }

  /// The newest pipeline status for commit `id`, when GitLab ran one recently.
  pub(crate) fn commit_status(&self, id: &str) -> Option<Status> {
    if !self.ready() {
      return None;
    }
    self.overview.pipeline_for_commit(id).map(|p| p.status)
  }

  pub(crate) fn merge_request(&self, iid: u64) -> Option<&MergeRequest> {
    self.overview.merge_requests.iter().find(|m| m.iid == iid)
  }

  /// The Create dialog's field `i`: title, description, target.
  pub(crate) fn form_field(&mut self, i: usize) -> &mut TextEdit {
    match (self.create.as_mut(), i) {
      (Some(f), 0) => &mut f.title,
      (Some(f), 1) => &mut f.description,
      (Some(f), 2) => &mut f.target,
      _ => &mut self.spare
    }
  }
}

impl State {
  /// Runs `work` on a worker thread; its answer arrives in `poll_gitlab`.
  fn gitlab_spawn(&mut self, work: impl FnOnce() -> Msg + Send + 'static) {
    let send = self.gitlab.send.clone();
    let waker = self.waker.clone();
    self.gitlab.pending += 1;
    std::thread::spawn(move || {
      if send.send(work()).is_ok() &&
        let Some(w) = waker
      {
        w();
      }
    });
  }

  /// Looks for a GitLab project when the remotes change, and takes the workers'
  /// answers. Returns whether anything changed.
  pub(crate) fn poll_gitlab(&mut self) -> bool {
    let mut changed = self.detect_gitlab();
    while let Ok(msg) = self.gitlab.recv.try_recv() {
      self.gitlab.pending = self.gitlab.pending.saturating_sub(1);
      self.take_gitlab(msg);
      changed = true;
    }
    changed
  }

  /// Finds the project among the remotes when they changed since the last look,
  /// and loads it when it is a different one.
  fn detect_gitlab(&mut self) -> bool {
    if self.repo.is_none() {
      return false;
    }
    let remotes: Vec<(String, String)> = self
      .refs_info
      .remotes
      .iter()
      .map(|r| (r.name.clone(), r.url.clone()))
      .collect();
    if self.gitlab.seen_remotes.as_ref() == Some(&remotes) {
      return false;
    }
    self.gitlab.seen_remotes = Some(remotes.clone());
    let mut known = self
      .gitlab
      .known_hosts
      .get_or_insert_with(glab_hosts)
      .clone();
    // The servers named in Settings › Git count too.
    let (web, mut aliases) = crate::settings::gitlab_servers(&self.settings.git.gitlab_hosts);
    // And SSH hostnames glab was told about (its per-host ssh_host).
    aliases.extend(
      self
        .gitlab
        .ssh_hosts
        .get_or_insert_with(gitux_forge_gitlab::auth::glab_ssh_hosts)
        .iter()
        .cloned()
    );
    known.extend(web);
    let found = gitux_forge_gitlab::remote::detect_aliased(
      remotes.iter().map(|(n, u)| (n.as_str(), u.as_str())),
      &known,
      &aliases
    );
    let (remote, project) = match found {
      Some((r, p)) => (Some(r), Some(p)),
      None => (None, None)
    };
    self.gitlab.remote = remote;
    if self.gitlab.project == project {
      return false;
    }
    self.gitlab.project = project;
    self.gitlab.client = None;
    self.gitlab.overview = Overview::default();
    self.gitlab.shown = None;
    self.gitlab.detail = None;
    self.gitlab.phase = Phase::Off;
    self.refresh_gitlab();
    true
  }

  /// Refresh for GitLab: rereads the project, and when it wasn't signed in or
  /// found, looks again with `glab`'s hosts read afresh.
  pub(crate) fn retry_gitlab(&mut self) {
    // A server added in Settings can turn an ordinary remote into a project.
    if self.gitlab.project.is_none() {
      self.gitlab.seen_remotes = None;
      // A `glab auth login` since may have named new servers.
      self.gitlab.known_hosts = None;
      self.gitlab.ssh_hosts = None;
      if self.detect_gitlab() {
        return;
      }
    }
    if !self.gitlab.ready() && !matches!(self.gitlab.phase, Phase::Loading) {
      self.gitlab.known_hosts = None;
      self.gitlab.ssh_hosts = None;
      self.gitlab.seen_remotes = None;
      if self.detect_gitlab() {
        return;
      }
    }
    if !matches!(self.gitlab.phase, Phase::Loading) {
      self.refresh_gitlab();
    }
  }

  /// Reads the project's merge requests, issues and pipelines again.
  pub(crate) fn refresh_gitlab(&mut self) {
    let Some(project) = self.gitlab.project.clone() else {
      return;
    };
    self.gitlab.generation += 1;
    let generation = self.gitlab.generation;
    if !self.gitlab.ready() {
      self.gitlab.phase = Phase::Loading;
    }
    let client = self.gitlab.client.clone();
    let connector = self.gitlab.connector.clone();
    self.gitlab_spawn(move || {
      let result = client
        .map_or_else(|| connector(&project), Ok)
        .and_then(|c| c.overview().map(|o| (c, o)));
      Msg::Overview(generation, result)
    });
    // The merge request on show is read again too.
    if let Some(iid) = self.gitlab.shown {
      self.load_mr_detail(iid);
    }
  }

  fn take_gitlab(&mut self, msg: Msg) {
    match msg {
      Msg::Overview(g, _) if g != self.gitlab.generation => {}
      Msg::Overview(_, Ok((client, overview))) => {
        self.gitlab.client = Some(client);
        self.gitlab.overview = overview;
        self.gitlab.phase = Phase::Ready;
        self.load_ci();
      }
      Msg::Overview(_, Err(Error::SignedOut(_))) => self.gitlab.phase = Phase::SignedOut,
      Msg::Overview(_, Err(Error::Http { status: 401, .. })) => {
        self.gitlab.phase = Phase::SignedOut
      }
      Msg::Overview(_, Err(e)) => self.gitlab.phase = Phase::Failed(e.to_string()),
      Msg::Detail(iid, result) => {
        if self.gitlab.shown == Some(iid) {
          self.gitlab.detail = Some(result.map_err(|e| e.to_string()));
        }
      }
      Msg::Created(Ok(mr)) => {
        let iid = mr.iid;
        self.gitlab.create = None;
        self.gitlab.overview.merge_requests.insert(0, mr);
        self.show_mr(iid);
      }
      Msg::Created(Err(e)) => {
        if let Some(f) = &mut self.gitlab.create {
          f.sending = false;
          f.error = Some(e.to_string());
        }
      }
      Msg::CheckedOut(result) => {
        self.gitlab.checking_out = false;
        self.notice = result.err();
        self.refresh();
      }
      Msg::Jobs(id, result) => {
        let runs = result
          .map(|jobs| jobs.into_iter().map(crate::ci::Run::from_job).collect())
          .map_err(|e| e.to_string());
        self.ci_loaded(&id, runs);
      }
    }
  }

  /// Sets the status of the pipeline for commit `id` from its jobs' rollup.
  pub(crate) fn gitlab_set_commit_status(
    &mut self, id: &str, state: gitux_forge_github::CheckState
  ) {
    use gitux_forge_github::CheckState;
    let Some(p) = self
      .gitlab
      .overview
      .pipelines
      .iter_mut()
      .find(|p| p.sha == id)
    else {
      return;
    };
    p.status = match state {
      CheckState::Success => Status::Success,
      CheckState::Failure => Status::Failed,
      CheckState::Pending if p.status.active() => p.status,
      CheckState::Pending => Status::Running
    };
  }

  /// The pipeline GitLab ran for commit `id`, once the project is loaded.
  pub(crate) fn gitlab_pipeline_for(&self, id: &str) -> Option<u64> {
    if !self.gitlab.ready() {
      return None;
    }
    self.gitlab.overview.pipeline_for_commit(id).map(|p| p.id)
  }

  /// Reads pipeline `pipeline`'s jobs for commit `id`.
  pub(crate) fn gitlab_load_jobs(&mut self, id: String, pipeline: u64) {
    let Some(client) = self.gitlab.client.clone() else {
      return;
    };
    self.gitlab_spawn(move || Msg::Jobs(id, client.jobs(pipeline)));
  }

  fn load_mr_detail(&mut self, iid: u64) {
    let Some(client) = self.gitlab.client.clone() else {
      return;
    };
    self.gitlab_spawn(move || Msg::Detail(iid, client.detail(iid)));
  }

  /// Shows merge request `iid` in place of the commit panel, on the History
  /// page; a second click closes it.
  pub(crate) fn show_mr(&mut self, iid: u64) {
    if self.gitlab.shown == Some(iid) &&
      self.page == crate::Page::History &&
      !self.file_view.is_open()
    {
      self.close_mr();
      return;
    }
    self.set_page(crate::Page::History);
    self.close_commit();
    self.gitlab.shown = Some(iid);
    self.gitlab.detail = None;
    self.load_mr_detail(iid);
  }

  pub(crate) fn close_mr(&mut self) {
    self.gitlab.shown = None;
    self.gitlab.detail = None;
  }

  /// The open merge request from the checked-out branch.
  pub(crate) fn current_mr(&self) -> Option<&MergeRequest> {
    let head = self.head.as_deref()?;
    self
      .gitlab
      .ready()
      .then(|| self.gitlab.overview.merge_request_for_branch(head))
      .flatten()
  }

  /// Fetches merge request `iid`'s source branch and checks it out, with the
  /// git CLI on a worker.
  pub(crate) fn checkout_mr(&mut self, iid: u64) {
    if self.recovery_pull_running() {
      return;
    }
    let (Some(mr), Some(remote), Some(repo)) = (
      self.gitlab.merge_request(iid).cloned(),
      self.gitlab.remote.clone(),
      self.repo.clone()
    ) else {
      return;
    };
    if self.gitlab.checking_out {
      return;
    }
    let local: Vec<String> = self.branches.iter().map(|b| b.name.clone()).collect();
    let steps = gitux_forge_gitlab::draft::checkout_steps(&mr, &remote, &local);
    self.gitlab.checking_out = true;
    self.gitlab.pending += 1;
    let send = self.gitlab.send.clone();
    let waker = self.waker.clone();
    if let Err(error) = repo.enqueue(move |root| {
      if send
        .send(Msg::CheckedOut(run_git_steps(root, &steps)))
        .is_ok() &&
        let Some(wake) = waker
      {
        wake();
      }
    }) {
      self.gitlab.pending -= 1;
      self.take_gitlab(Msg::CheckedOut(Err(error.to_string())));
    }
  }

  /// Opens `url` in the browser (GitLab's pages; GitHub's go through
  /// `open_url`).
  pub(crate) fn open_gitlab_url(&mut self, url: &str) {
    #[cfg(test)]
    {
      self.gitlab.opened.push(url.to_string());
    }
    #[cfg(not(test))]
    if let Err(e) = crate::platform::open(url) {
      self.notice = Some(format!("Couldn't open the browser: {e}"));
    }
  }

  /// Opens the Create Merge Request dialog for the checked-out branch, its
  /// title and description drafted from the commits the target doesn't have.
  pub(crate) fn open_create_mr(&mut self) {
    let Some(source) = self.head.clone() else {
      self.notice = Some("Check out a branch to open a merge request from it.".into());
      return;
    };
    if !self.gitlab.ready() {
      return;
    }
    let target = match self.gitlab.overview.project.default_branch.as_str() {
      "" => "main".to_string(),
      b => b.to_string()
    };
    let commits = self.branch_commits(&target);
    let (title, description) = gitux_forge_gitlab::draft::from_commits(&source, &commits);
    let mut title = TextEdit::new(&title);
    title.focused = true;
    self.gitlab.create = Some(CreateForm {
      pushed: self.refs_info.tracking.contains_key(&source),
      source,
      title,
      description: TextEdit::new(&description),
      target: TextEdit::new(&target),
      draft: false,
      error: None,
      sending: false
    });
  }

  /// The commits on HEAD that `target` on the GitLab remote (or locally)
  /// doesn't have, newest first, as (subject, body).
  fn branch_commits(&self, target: &str) -> Vec<(String, String)> {
    let Some(repo) = &self.repo else {
      return Vec::new();
    };
    let mut bases = Vec::new();
    if let Some(r) = &self.gitlab.remote {
      bases.push(format!("{r}/{target}"));
    }
    bases.push(target.to_string());
    repo
      .call(move |root| {
        for base in bases {
          let out = std::process::Command::new("git")
            .arg("-C")
            .arg(root)
            .args([
              "log",
              "--no-merges",
              "-n",
              "50",
              "--format=%s%x1f%b%x1e",
              &format!("{base}..HEAD"),
              "--"
            ])
            .output();
          if let Ok(o) = out &&
            o.status.success()
          {
            return String::from_utf8_lossy(&o.stdout)
              .split('\x1e')
              .map(str::trim)
              .filter(|r| !r.is_empty())
              .map(|r| match r.split_once('\x1f') {
                Some((s, b)) => (s.to_string(), b.to_string()),
                None => (r.to_string(), String::new())
              })
              .collect();
          }
        }
        Vec::new()
      })
      .unwrap_or_default()
  }

  /// Sends the Create dialog: the one place gitux writes to GitLab, and only
  /// from the dialog's own button.
  pub(crate) fn submit_create_mr(&mut self) {
    let Some(client) = self.gitlab.client.clone() else {
      return;
    };
    let Some(f) = &mut self.gitlab.create else {
      return;
    };
    if f.sending || !f.pushed {
      return;
    }
    let new = NewMergeRequest {
      source: f.source.clone(),
      target: f.target.text.trim().to_string(),
      title: f.title.text.trim().to_string(),
      description: f.description.text.trim().to_string(),
      draft: f.draft
    };
    if new.title.is_empty() || new.target.is_empty() {
      f.error = Some("A merge request needs a title and a target branch.".into());
      return;
    }
    if new.target == new.source {
      f.error = Some(format!("{} can't merge into itself.", new.source));
      return;
    }
    f.sending = true;
    f.error = None;
    self.gitlab_spawn(move || Msg::Created(client.create_merge_request(&new)));
  }

  /// The web page for the file at `path` as shown: at the selected commit in
  /// the history, otherwise on the checked-out branch.
  pub(crate) fn gitlab_file_url(&self, path: &str) -> Option<String> {
    let project = self.gitlab.project.as_ref()?;
    let rev = match (&self.detail, self.page) {
      (Some(Ok(d)), crate::Page::History) => d.id.clone(),
      _ => self.head.clone().unwrap_or_else(|| "HEAD".into())
    };
    Some(project.file_url(&rev, path))
  }

  /// Blocks until every GitLab worker has answered, then takes the answers. For
  /// tests.
  #[cfg(test)]
  pub(crate) fn settle_gitlab(&mut self) {
    self.poll_gitlab();
    while self.gitlab.pending > 0 {
      match self
        .gitlab
        .recv
        .recv_timeout(std::time::Duration::from_secs(10))
      {
        Ok(msg) => {
          self.gitlab.pending -= 1;
          self.take_gitlab(msg);
        }
        Err(_) => panic!("a GitLab worker never answered")
      }
    }
  }
}

/// The `gitlab` and `gitlab-create` scenes: this repository dressed as the
/// fixtures' GitLab project, read synchronously from the recorded answers,
/// merge request !7 open; or the Create dialog. Nothing touches the network.
pub(crate) fn scene(s: &mut State, create: bool) {
  use gitux_forge_gitlab::fake::{FakeTransport, project};
  let fake: Arc<FakeTransport> = Arc::new(FakeTransport::recorded());
  let client = Client::new(project(), fake.clone());
  s.gitlab.connector = Arc::new(move |p: &Project| Ok(Client::new(p.clone(), fake.clone())));
  s.gitlab.seen_remotes = Some(
    s.refs_info
      .remotes
      .iter()
      .map(|r| (r.name.clone(), r.url.clone()))
      .collect()
  );
  s.gitlab.project = Some(project());
  s.gitlab.remote = Some("origin".into());
  if let Ok(o) = client.overview() {
    s.gitlab.overview = o;
    s.gitlab.phase = Phase::Ready;
  }
  s.gitlab.client = Some(client.clone());
  if create {
    s.open_create_mr();
    if let Some(f) = &mut s.gitlab.create {
      f.pushed = true;
    }
  } else {
    s.close_commit();
    s.gitlab.shown = Some(7);
    s.gitlab.detail = Some(client.detail(7).map_err(|e| e.to_string()));
  }
}

/// Runs each step as `git -C root <args>`; the first failure's message stops
/// them.
fn run_git_steps(root: &std::path::Path, steps: &[Vec<String>]) -> Result<(), String> {
  for args in steps {
    let out = gitux_log::output(
      gitux_log::Kind::Git,
      std::process::Command::new(gitux_git::git_program())
        .arg("-C")
        .arg(root)
        .args(args)
    )
    .map_err(|e| e.to_string())?;
    if !out.status.success() {
      let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
      return Err(if err.is_empty() {
        format!("git {} failed", args.join(" "))
      } else {
        err
      });
    }
  }
  Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
  use std::path::{Path, PathBuf};

  use gitux_forge_gitlab::Method;
  use gitux_forge_gitlab::fake::FakeTransport;
  use rune::{Env, Runtime};

  use super::*;

  /// A throwaway repository whose `origin` is the fixtures' GitLab project;
  /// nothing is ever fetched from it. Removed on drop.
  struct Repo(PathBuf);

  impl Repo {
    fn new(name: &str) -> Self {
      let dir = std::env::temp_dir().join(format!("gitux-gitlab-{name}-{}", std::process::id()));
      std::fs::remove_dir_all(&dir).ok();
      std::fs::create_dir_all(&dir).unwrap();
      let r = Repo(dir);
      r.git(&["init", "-q", "-b", "main"]);
      for (k, v) in [
        ("user.name", "Tester"),
        ("user.email", "t@example.com"),
        ("commit.gpgsign", "false")
      ] {
        r.git(&["config", k, v]);
      }
      r.commit("a.txt", "first");
      r.git(&[
        "remote",
        "add",
        "origin",
        "git@gitlab.example.com:group/sub/app.git"
      ]);
      r
    }

    fn git(&self, args: &[&str]) -> String {
      let out = std::process::Command::new("git")
        .args(args)
        .current_dir(&self.0)
        .output()
        .unwrap();
      assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
      );
      String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn commit(&self, file: &str, message: &str) {
      std::fs::write(self.0.join(file), message).unwrap();
      self.git(&["add", "-A"]);
      self.git(&["commit", "-q", "-m", message]);
    }

    fn path(&self) -> &Path {
      &self.0
    }
  }

  impl Drop for Repo {
    fn drop(&mut self) {
      std::fs::remove_dir_all(&self.0).ok();
    }
  }

  fn connector(fake: Arc<FakeTransport>) -> Connector {
    Arc::new(move |p: &Project| Ok(Client::new(p.clone(), fake.clone())))
  }

  /// The repository loaded, with GitLab answering from `fake`, and its first
  /// answers in.
  fn load(repo: &Repo, fake: Arc<FakeTransport>) -> State {
    let mut s = State::load(repo.path().to_path_buf());
    s.gitlab.connector = connector(fake);
    s.settle_gitlab();
    s
  }

  fn runtime(s: State) -> Runtime<State> {
    let env = Env { system_dark: true, scale: 2.0 };
    let mut rt = Runtime::new(s, crate::view, (1100.0, 700.0), env);
    rt.frame(0.0);
    rt
  }

  fn press(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} shows"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..10 {
      rt.frame(1.0 / 60.0);
    }
  }

  fn settle(rt: &mut Runtime<State>) {
    rt.update(|s, _| s.settle_gitlab());
    for _ in 0..5 {
      rt.frame(1.0 / 60.0);
    }
  }

  /// A string field of a flat JSON object, enough to read the posted body.
  fn json_field(json: &str, name: &str) -> String {
    let key = format!("\"{name}\":\"");
    let start = json.find(&key).map_or(json.len(), |i| i + key.len());
    json[start..]
      .split('"')
      .next()
      .unwrap_or_default()
      .to_string()
  }

  #[test]
  fn without_a_token_the_sidebar_asks_to_sign_in_with_glab() {
    let repo = Repo::new("signin");
    let mut s = State::load(repo.path().to_path_buf());
    s.settle_gitlab();
    assert_eq!(
      s.gitlab.project.as_ref().map(|p| p.path.as_str()),
      Some("group/sub/app")
    );
    assert_eq!(s.gitlab.phase, Phase::SignedOut);
    let rt = runtime(s);
    assert!(rt.find("gitlab-signin").is_some());
    assert!(rt.find("toolbar-mr").is_none() && rt.find("toolbar-mr-create").is_none());
  }

  #[test]
  fn signing_in_then_pressing_refresh_loads_the_project() {
    let repo = Repo::new("signin-later");
    let mut s = State::load(repo.path().to_path_buf());
    s.settle_gitlab();
    assert_eq!(s.gitlab.phase, Phase::SignedOut);
    // `glab auth login` in a terminal; then Refresh, without reopening.
    s.gitlab.connector = connector(Arc::new(FakeTransport::recorded()));
    s.refresh_forges();
    s.settle_gitlab();
    assert_eq!(s.gitlab.phase, Phase::Ready);
    assert!(!s.gitlab.overview.merge_requests.is_empty());
  }

  #[test]
  fn a_server_named_in_settings_counts_as_gitlab() {
    let repo = Repo::new("selfhosted");
    repo.git(&["remote", "set-url", "origin", "git@lab.vzt.gay:me/app.git"]);
    let mut s = State::load(repo.path().to_path_buf());
    s.settle_gitlab();
    assert!(s.gitlab.project.is_none(), "an unknown host isn't GitLab");
    s.change_settings(|st| st.git.gitlab_hosts = vec!["lab.vzt.gay".into()]);
    s.settle_gitlab();
    let p = s.gitlab.project.as_ref().expect("found once named");
    assert_eq!((p.hostname(), p.path.as_str()), ("lab.vzt.gay", "me/app"));
  }

  #[test]
  fn a_server_reached_by_another_name_is_found_on_its_web_host() {
    let repo = Repo::new("aliased");
    repo.git(&["remote", "set-url", "origin", "git@git.vzt.gay:me/app.git"]);
    let mut s = State::load(repo.path().to_path_buf());
    s.change_settings(|st| {
      st.git.gitlab_hosts = crate::settings::parse_hosts("git.vzt.gay=lab.vzt.gay")
    });
    s.settle_gitlab();
    let p = s.gitlab.project.as_ref().expect("found through the alias");
    assert_eq!(p.web_url(), "https://lab.vzt.gay/me/app");
  }

  #[test]
  fn a_repository_off_gitlab_shows_nothing_of_it() {
    let repo = Repo::new("off");
    repo.git(&["remote", "set-url", "origin", "git@github.com:a/b.git"]);
    let s = load(&repo, Arc::new(FakeTransport::recorded()));
    assert_eq!(s.gitlab.phase, Phase::Off);
    let rt = runtime(s);
    assert!(rt.find("section:Merge Requests").is_none());
  }

  #[test]
  fn merge_requests_list_in_the_sidebar_and_open_in_the_detail_pane() {
    let repo = Repo::new("list");
    let fake = Arc::new(FakeTransport::recorded());
    let s = load(&repo, fake.clone());
    assert_eq!(s.gitlab.phase, Phase::Ready);
    let mut rt = runtime(s);
    for key in [
      "section:Merge Requests",
      "mr:7",
      "mr:9",
      "mr:10",
      "section:Issues",
      "issue:3"
    ] {
      assert!(rt.find(key).is_some(), "{key} shows");
    }

    press(&mut rt, "mr:7");
    assert_eq!(rt.state.gitlab.shown, Some(7));
    assert!(
      rt.find("mr-panel").is_some(),
      "the panel opens before the details arrive"
    );
    settle(&mut rt);
    let Some(Ok(d)) = &rt.state.gitlab.detail else {
      panic!("details read")
    };
    assert_eq!(d.commits.len(), 2);
    for key in [
      "mr-about",
      "mr-pipeline",
      "job:5003",
      "mr-approvals",
      "mr-checkout",
      "mr-open"
    ] {
      assert!(rt.find(key).is_some(), "{key} shows");
    }
    press(&mut rt, "job:5003");
    press(&mut rt, "mr-open");
    assert_eq!(
      rt.state.gitlab.opened,
      [
        "https://gitlab.example.com/group/sub/app/-/jobs/5003",
        "https://gitlab.example.com/group/sub/app/-/merge_requests/7",
      ]
    );

    // Selecting a commit gives the pane back to it; the × closes the merge
    // request.
    rt.update(|s, _| s.select(0));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.gitlab.shown, None);
    press(&mut rt, "mr:9");
    press(&mut rt, "mr-close");
    assert_eq!(rt.state.gitlab.shown, None);
    assert!(
      fake.requests().iter().all(|(m, ..)| *m == Method::Get),
      "reading never writes"
    );
  }

  #[test]
  fn the_toolbar_shows_the_branchs_merge_request_and_history_its_pipelines() {
    let repo = Repo::new("toolbar");
    repo.git(&["checkout", "-q", "-b", "feature/login"]);
    repo.commit("b.txt", "Add the login form");
    let head = repo.git(&["rev-parse", "HEAD"]);
    let pipelines = format!(
      r#"[{{"id": 1, "sha": "{head}", "ref": "feature/login", "status": "success", "web_url": "https://gitlab.example.com/p/1"}}]"#
    );
    let fake = Arc::new(FakeTransport::recorded().with(Method::Get, "/pipelines", &pipelines));
    let s = load(&repo, fake);
    assert_eq!(s.current_mr().map(|m| m.iid), Some(7));
    let mut rt = runtime(s);
    assert!(rt.find("toolbar-mr").is_some());
    assert!(
      rt.find(&format!("pipeline:{head}")).is_some(),
      "the history marks the commit's pipeline"
    );
    press(&mut rt, "toolbar-mr");
    assert_eq!(rt.state.gitlab.shown, Some(7));

    // Open on GitLab from a commit's menu.
    let (x, y) = rt.find(&format!("commit:{head}")).unwrap();
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    for _ in 0..10 {
      rt.frame(1.0 / 60.0);
    }
    press(&mut rt, "menu:gitlab-open");
    let want = format!("https://gitlab.example.com/group/sub/app/-/commit/{head}");
    assert_eq!(rt.state.gitlab.opened.last(), Some(&want));
  }

  #[test]
  fn create_a_merge_request_from_the_branch_through_its_dialog() {
    let repo = Repo::new("create");
    repo.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    repo.git(&["checkout", "-q", "-b", "feature/history-search"]);
    repo.commit("b.txt", "Add a search field");
    repo.commit("c.txt", "Match every word");
    let fake = Arc::new(FakeTransport::recorded());
    let s = load(&repo, fake.clone());
    let mut rt = runtime(s);
    assert!(
      rt.find("mr-create").is_some(),
      "the section offers a new merge request"
    );
    press(&mut rt, "toolbar-mr-create");
    let f = rt.state.gitlab.create.as_ref().expect("the dialog opens");
    assert_eq!(
      (f.source.as_str(), f.target.text.as_str()),
      ("feature/history-search", "main")
    );
    assert_eq!(
      f.title.text, "History search",
      "several commits: the branch names it"
    );
    assert_eq!(
      f.description.text,
      "- Add a search field\n- Match every word"
    );
    assert!(!f.pushed, "the branch has no upstream yet");
    assert!(rt.find("create-mr-problem").is_some());
    press(&mut rt, "create-mr-ok");
    assert!(
      fake.requests().iter().all(|(m, ..)| *m == Method::Get),
      "nothing is sent for an unpushed branch"
    );

    // Once pushed (an upstream to track), Create sends it, as a draft when
    // ticked.
    repo.git(&[
      "update-ref",
      "refs/remotes/origin/feature/history-search",
      "HEAD"
    ]);
    repo.git(&[
      "branch",
      "-q",
      "--set-upstream-to=origin/feature/history-search"
    ]);
    rt.update(|s, _| {
      s.refresh();
      s.gitlab.create = None;
      s.open_create_mr();
    });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.gitlab.create.as_ref().is_some_and(|f| f.pushed));
    press(&mut rt, "create-mr-draft");
    press(&mut rt, "create-mr-ok");
    settle(&mut rt);
    let posts: Vec<_> = fake
      .requests()
      .into_iter()
      .filter(|(m, ..)| *m == Method::Post)
      .collect();
    assert_eq!(posts.len(), 1, "one merge request, sent once");
    let body = posts[0].2.clone().unwrap_or_default();
    assert_eq!(json_field(&body, "title"), "Draft: History search");
    assert_eq!(json_field(&body, "source_branch"), "feature/history-search");
    assert!(rt.state.gitlab.create.is_none(), "the dialog closes");
    assert_eq!(
      rt.state.gitlab.shown,
      Some(12),
      "and the new merge request shows"
    );
  }

  #[test]
  fn check_out_fetches_the_merge_requests_branch_with_git() {
    let repo = Repo::new("checkout");
    // A local stand-in for the GitLab remote, so nothing leaves the machine.
    let bare = repo.path().with_extension("bare");
    std::fs::remove_dir_all(&bare).ok();
    let bare_s = bare.to_string_lossy().into_owned();
    repo.git(&["clone", "-q", "--bare", ".", &bare_s]);
    repo.git(&["remote", "add", "local", &bare_s]);
    repo.git(&["checkout", "-q", "-b", "feature/login"]);
    repo.commit("b.txt", "login");
    repo.git(&["push", "-q", "local", "feature/login"]);
    repo.git(&["checkout", "-q", "main"]);
    repo.git(&["branch", "-q", "-D", "feature/login"]);

    let mut s = load(&repo, Arc::new(FakeTransport::recorded()));
    assert_eq!(s.gitlab.remote.as_deref(), Some("origin"));
    s.gitlab.remote = Some("local".into());
    s.checkout_mr(7);
    assert!(s.gitlab.checking_out);
    s.settle_gitlab();
    assert_eq!(s.notice, None);
    assert_eq!(s.head.as_deref(), Some("feature/login"));
    assert!(
      s.refs_info.tracking.contains_key("feature/login"),
      "it tracks the remote branch"
    );
    std::fs::remove_dir_all(&bare).ok();
  }
}
