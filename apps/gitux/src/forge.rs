//! GitHub, for a repository with a remote on it: the open pull requests in the
//! sidebar, the current branch's pull request and its CI in the toolbar, CI
//! marks on the history's commits, and "Open on GitHub" in the menus. The pull
//! request panel is in `forge_detail`, the Create Pull Request dialog in
//! `forge_create`.
//!
//! Every request runs on a worker thread and comes back through
//! [`State::forge_poll`]. Nothing goes to the network until the window is up
//! ([`State::forge_online`]); tests put a fake client in with
//! [`State::forge_use`] and run its jobs inline.

use std::sync::{Arc, mpsc};

use gitux_forge_github::{
  self as gh, CheckState, CommitChecks, Forge, ForgeRemote, Listing, PullRequest,
  PullRequestDetail, WebTarget
};
use rune::{Color, El, PointerPress, Tx, col, el, oklch, row, text, tok};
use rune_kit::{Kit, MenuItem, context_menu};

use crate::style::{self, MenuGlyph, ROW_H};
use crate::{State, icons, sidebar};

/// How far gitux got talking to the forge.
#[derive(Default)]
pub(crate) enum Link {
  /// No remote on GitHub, or the window isn't up yet.
  #[default]
  Off,
  /// Looking for a token.
  Connecting,
  /// No token: `gh auth login` would give one.
  SignedOut,
  Ready(Arc<dyn Forge>)
}

/// A finished forge job.
pub(crate) enum Msg {
  Connected(Option<Arc<dyn Forge>>),
  Listing(Result<Listing, String>),
  Checks(CommitChecks),
  /// Commit `id`'s check runs.
  Runs(String, Result<Vec<crate::ci::Run>, String>),
  Detail(u64, Box<Result<PullRequestDetail, String>>),
  Created(Result<PullRequest, String>),
  CheckedOut(Result<String, String>)
}

/// The forge's part of the window state.
#[derive(Default)]
pub(crate) struct ForgeUi {
  /// The remote on GitHub, and its name in the repository.
  pub remote: Option<(String, ForgeRemote)>,
  pub link: Link,
  /// Set once the window is up; until then (and always in tests) nothing goes
  /// out.
  online: bool,
  /// A fake client was put in: jobs run on the calling thread and remotes
  /// aren't reread.
  injected: bool,
  /// The open pull requests, or why they couldn't be read; `None` until the
  /// first reply.
  pub listing: Option<Result<Listing, String>>,
  /// CI rollups of the commits on the default branch and the current branch's
  /// upstream.
  pub checks: CommitChecks,
  /// Jobs running.
  pub busy: usize,
  /// The pull request shown in the panel under the history, and its details
  /// once read.
  pub open: Option<u64>,
  pub detail: Option<(u64, Result<PullRequestDetail, String>)>,
  /// The pull request being checked out.
  pub checking_out: Option<u64>,
  /// The pull request whose row menu is open, and where.
  pub menu: Option<(u64, PointerPress)>,
  /// The Create Pull Request dialog, while open.
  pub create: Option<crate::forge_create::Draft>,
  /// Stands in for a dialog field after the dialog closed.
  pub spare: rune::TextEdit,
  /// The hosts `gh` is signed in to, read once.
  hosts: Option<Vec<String>>,
  channel: Option<(mpsc::Sender<Msg>, mpsc::Receiver<Msg>)>,
  /// URLs opened in the browser (tests only: there nothing is launched).
  #[cfg(test)]
  pub opened: Vec<String>
}

impl ForgeUi {
  pub(crate) fn client(&self) -> Option<&Arc<dyn Forge>> {
    match &self.link {
      Link::Ready(c) => Some(c),
      _ => None
    }
  }

  pub(crate) fn pull_requests(&self) -> &[PullRequest] {
    match &self.listing {
      Some(Ok(l)) => &l.pull_requests,
      _ => &[]
    }
  }

  pub(crate) fn default_branch(&self) -> Option<&str> {
    match &self.listing {
      Some(Ok(l)) => l.default_branch.as_deref(),
      _ => None
    }
  }

  pub(crate) fn find(&self, number: u64) -> Option<&PullRequest> {
    self.pull_requests().iter().find(|p| p.number == number)
  }

  /// Closes the topmost forge thing for Escape: the dialog, a row menu, the
  /// panel.
  pub(crate) fn close_top(&mut self) -> bool {
    if self.create.is_some() {
      self.create = None;
    } else if self.menu.is_some() {
      self.menu = None;
    } else if self.open.is_some() {
      self.open = None;
      self.detail = None;
    } else {
      return false;
    }
    true
  }
}

impl State {
  /// Rereads which remote is on GitHub after the remotes may have changed; a
  /// new one connects (once the window is up).
  pub(crate) fn forge_detect(&mut self) {
    if self.forge.injected {
      return;
    }
    let hosts = self.forge.hosts.get_or_insert_with(gh::gh_hosts);
    let found = gh::detect(
      self
        .refs_info
        .remotes
        .iter()
        .map(|r| (r.name.as_str(), r.url.as_str())),
      hosts
    );
    if found == self.forge.remote {
      return;
    }
    let (hosts, channel) = (self.forge.hosts.take(), self.forge.channel.take());
    self.forge = ForgeUi {
      remote: found,
      online: self.forge.online,
      hosts,
      channel,
      ..ForgeUi::default()
    };
    self.forge_connect();
  }

  /// The window is up (or this tab came back to it): from here on gitux may
  /// talk to GitHub.
  pub(crate) fn forge_online(&mut self) {
    self.forge.online = true;
    if matches!(self.forge.link, Link::Off) {
      self.forge_connect();
    }
  }

  fn forge_connect(&mut self) {
    let Some((_, remote)) = self.forge.remote.clone() else {
      return;
    };
    if !self.forge.online || self.forge.injected {
      return;
    }
    self.forge.link = Link::Connecting;
    // Finding the token runs `gh`, which can take a moment.
    self.forge_job(move || Msg::Connected(gh::connect(remote).map(|(c, _)| c)));
  }

  /// Refresh for both forges: rereads what they show, and tries signing in
  /// again where it hadn't worked, so `gh auth login` or `glab auth login`
  /// takes effect without reopening the repository.
  pub(crate) fn refresh_forges(&mut self) {
    match self.forge.link {
      Link::Ready(_) => self.forge_refresh(),
      Link::SignedOut => {
        // A new sign-in can add hosts too (GitHub Enterprise).
        self.forge.hosts = None;
        self.forge_detect();
        if matches!(self.forge.link, Link::SignedOut) {
          self.forge_connect();
        }
      }
      Link::Off => {
        self.forge.hosts = None;
        self.forge_detect();
      }
      Link::Connecting => {}
    }
    self.retry_gitlab();
  }

  /// Talks to `client` for remote `name` from now on, running its jobs on the
  /// calling thread: for tests and scenes, with a fake transport.
  pub(crate) fn forge_use(&mut self, name: &str, client: Arc<dyn Forge>) {
    self.forge.injected = true;
    self.forge.remote = Some((name.to_string(), client.remote().clone()));
    self.forge.link = Link::Ready(client);
    self.forge_refresh();
  }

  /// Rereads the pull requests (and then the commits' CI).
  pub(crate) fn forge_refresh(&mut self) {
    let Some(c) = self.forge.client().cloned() else {
      return;
    };
    self.forge_job(move || Msg::Listing(c.listing().map_err(|e| e.to_string())));
  }

  /// Runs `job` on a worker thread; its message comes back through
  /// `forge_poll`.
  pub(crate) fn forge_job(&mut self, job: impl FnOnce() -> Msg + Send + 'static) {
    self.forge.busy += 1;
    if self.forge.injected {
      let m = job();
      self.forge_msg(m);
      return;
    }
    let (send, _) = self.forge.channel.get_or_insert_with(mpsc::channel);
    let send = send.clone();
    let waker = self.waker.clone();
    std::thread::spawn(move || {
      if send.send(job()).is_ok() &&
        let Some(w) = waker
      {
        w();
      }
    });
  }

  /// Takes finished forge jobs. Returns whether any did.
  pub(crate) fn forge_poll(&mut self) -> bool {
    let mut got = Vec::new();
    if let Some((_, recv)) = &self.forge.channel {
      while let Ok(m) = recv.try_recv() {
        got.push(m);
      }
    }
    let any = !got.is_empty();
    for m in got {
      self.forge_msg(m);
    }
    any
  }

  fn forge_msg(&mut self, m: Msg) {
    self.forge.busy = self.forge.busy.saturating_sub(1);
    match m {
      Msg::Connected(Some(c)) => {
        self.forge.link = Link::Ready(c);
        self.forge_refresh();
      }
      Msg::Connected(None) => self.forge.link = Link::SignedOut,
      Msg::Listing(l) => {
        let ok = l.is_ok();
        self.forge.listing = Some(l);
        if ok {
          self.forge_load_checks();
        }
      }
      Msg::Checks(c) => {
        self.forge.checks = c;
        self.load_ci();
      }
      Msg::Runs(id, runs) => self.ci_loaded(&id, runs),
      Msg::Detail(n, d) => {
        if self.forge.open == Some(n) {
          self.forge.detail = Some((n, *d));
        }
      }
      Msg::Created(Ok(pr)) => {
        self.forge.create = None;
        let n = pr.number;
        self.forge_refresh();
        self.open_pull_request(n);
      }
      Msg::Created(Err(e)) => {
        if let Some(d) = &mut self.forge.create {
          d.sending = false;
          d.error = Some(e);
        }
      }
      Msg::CheckedOut(r) => {
        self.forge.checking_out = None;
        self.notice = r.err();
        self.refresh();
        self.forge_load_checks();
      }
    }
  }

  /// Where the current branch lives on the forge's remote: its upstream's name
  /// there, when the upstream is on that remote.
  pub(crate) fn forge_upstream(&self) -> Option<String> {
    let (remote, _) = self.forge.remote.as_ref()?;
    let up = &self.refs_info.tracking.get(self.head.as_ref()?)?.upstream;
    let (r, branch) = self.refs_info.split_remote_branch(up);
    (r == remote).then(|| branch.to_string())
  }

  /// Reads CI rollups for the default branch's commits and the current
  /// branch's.
  fn forge_load_checks(&mut self) {
    let Some(c) = self.forge.client().cloned() else {
      return;
    };
    let mut revs: Vec<String> = self
      .forge
      .default_branch()
      .map(str::to_string)
      .into_iter()
      .collect();
    if let Some(up) = self.forge_upstream().filter(|u| !revs.contains(u)) {
      revs.push(up);
    }
    if revs.is_empty() {
      return;
    }
    self.forge_job(move || {
      // A branch the remote doesn't have just has no marks.
      let mut all = CommitChecks::new();
      for rev in revs {
        all.extend(c.commit_checks(&rev).unwrap_or_default());
      }
      Msg::Checks(all)
    });
  }

  /// The open pull request for the current branch.
  pub(crate) fn current_pull_request(&self) -> Option<&PullRequest> {
    let head = self.head.as_deref()?;
    let on_remote = self.forge_upstream();
    let name = on_remote.as_deref().unwrap_or(head);
    let prs = self.forge.pull_requests();
    prs
      .iter()
      .find(|p| p.head == name && p.head_repo.is_none())
      .or_else(|| prs.iter().find(|p| p.head == name))
  }

  /// Shows pull request `n` in the panel under the history and reads its
  /// details.
  pub(crate) fn open_pull_request(&mut self, n: u64) {
    self.forge.menu = None;
    self.set_page(crate::Page::History);
    self.close_commit();
    self.forge.open = Some(n);
    if self
      .forge
      .detail
      .as_ref()
      .is_some_and(|(m, d)| *m == n && d.is_ok())
    {
      return;
    }
    self.forge.detail = None;
    let Some(c) = self.forge.client().cloned() else {
      return;
    };
    self.forge_job(move || Msg::Detail(n, Box::new(c.pull_request(n).map_err(|e| e.to_string()))));
  }

  pub(crate) fn close_pull_request(&mut self) {
    self.forge.open = None;
    self.forge.detail = None;
  }

  /// Fetches pull request `n`'s head from the forge's remote and checks it out.
  pub(crate) fn checkout_pull_request(&mut self, n: u64) {
    if self.recovery_pull_running() {
      return;
    }
    self.forge.menu = None;
    let (Some(c), Some((remote, _)), Some(repo)) = (
      self.forge.client().cloned(),
      self.forge.remote.clone(),
      &self.repo
    ) else {
      return;
    };
    let Some(pr) = self.forge.find(n).cloned().or_else(|| {
      self
        .forge
        .detail
        .as_ref()
        .and_then(|(_, d)| d.as_ref().ok())
        .map(|d| d.pr.clone())
    }) else {
      return;
    };
    if self.forge.checking_out.is_some() {
      return;
    }
    let repo = repo.clone();
    self.forge.checking_out = Some(n);
    let pull_ref = c.head_ref(n);
    let checkout = move |root: &std::path::Path| {
      Msg::CheckedOut(
        gh::checkout_pull_request(
          &gitux_git::git_program(),
          root,
          &remote,
          &pull_ref,
          n,
          &pr.head
        )
        .map_err(|e| e.to_string())
      )
    };
    self.forge.busy += 1;
    if self.forge.injected {
      let result = repo
        .call(checkout)
        .unwrap_or_else(|e| Msg::CheckedOut(Err(e.to_string())));
      self.forge_msg(result);
      return;
    }
    let (send, _) = self.forge.channel.get_or_insert_with(mpsc::channel);
    let send = send.clone();
    let waker = self.waker.clone();
    if let Err(error) = repo.enqueue(move |root| {
      if send.send(checkout(root)).is_ok() &&
        let Some(wake) = waker
      {
        wake();
      }
    }) {
      self.forge_msg(Msg::CheckedOut(Err(error.to_string())));
    }
  }

  /// `target`'s page on the forge, when the repository has a remote there.
  pub(crate) fn web_url(&self, target: &WebTarget) -> Option<String> {
    self
      .forge
      .remote
      .as_ref()
      .map(|(_, r)| gh::web_url(r, target))
  }

  /// Opens `url` in the browser.
  pub(crate) fn open_url(&mut self, url: &str) {
    self.close_forge_menus();
    #[cfg(test)]
    self.forge.opened.push(url.to_string());
    #[cfg(not(test))]
    if let Err(e) = crate::platform::open(url) {
      self.notice = Some(format!("Couldn't open the browser: {e}"));
    }
  }

  /// Closes every menu an "Open on GitHub" item can sit in.
  fn close_forge_menus(&mut self) {
    self.forge.menu = None;
    self.commit_menu = None;
    self.branch_menu = None;
    self.file_view.menu = None;
    self.refs_ui.sub = None;
  }
}

/// The forge's name, as "Open on GitHub" says it.
pub(crate) const NAME: &str = "GitHub";

/// An "Open on GitHub" menu item for `target`, keyed `key`; `None` when the
/// repository has no remote on GitHub.
pub(crate) fn web_item(s: &State, target: WebTarget, key: &str) -> Option<MenuItem> {
  let url = s.web_url(&target)?;
  Some(
    MenuItem::new(format!("Open on {NAME}"))
      .key(key.to_string())
      .glyph(&icons::OPEN)
      .on_select(move |s: &mut State| s.open_url(&url))
  )
}

/// "Open on GitHub" for local branch `name`: the branch its upstream on the
/// GitHub remote names, or the same name when it has none there.
pub(crate) fn branch_web_item(s: &State, name: &str) -> Option<MenuItem> {
  let (remote, _) = s.forge.remote.as_ref()?;
  let there = s
    .refs_info
    .tracking
    .get(name)
    .map(|t| s.refs_info.split_remote_branch(&t.upstream))
    .filter(|(r, _)| r == remote)
    .map_or(name, |(_, b)| b);
  web_item(s, WebTarget::Branch(there), "menu:branch-open-web")
}

/// "Open on GitHub" for the file at `path`: at the commit shown in the commit
/// panel, else at HEAD's commit.
pub(crate) fn file_web_item(s: &State, path: &str) -> Option<MenuItem> {
  let rev = match &s.detail {
    Some(Ok(d)) if s.page == crate::Page::History => d.id.clone(),
    _ => s
      .commits
      .iter()
      .find(|c| {
        c.labels
          .iter()
          .any(|l| l.kind == gitux_git::LabelKind::Branch { head: true })
      })
      .map(|c| c.id.clone())?
  };
  web_item(s, WebTarget::File { rev: &rev, path }, "menu:file-open-web")
}

/// The `pull-request` scene: the recorded GitHub fixtures, pull request #42
/// open.
pub(crate) fn scene(s: &mut State) {
  s.forge_use("origin", Arc::new(gitux_forge_github::fixtures::client()));
  s.open_pull_request(42);
}

/// The newest commit's CI from recorded GitHub answers, for `--scene ci`: the
/// fixture check runs and status, with the commit's rollup running.
pub(crate) fn ci_scene(s: &mut State) {
  use gitux_forge_github::fixtures;
  let Some(id) = s.commits.first().map(|c| c.id.clone()) else {
    return;
  };
  let r = "/repos/anomalyco/gitux";
  let checks = format!(
    r#"{{"data":{{"repository":{{"object":{{"history":{{"nodes":[{{"oid":"{id}","statusCheckRollup":{{"state":"PENDING"}}}}]}}}}}}}}}}"#
  );
  let t = fixtures::transport()
    .route("POST graphql CommitChecks", &checks)
    .route(
      &format!("GET {r}/commits/{id}/check-runs"),
      fixtures::CHECK_RUNS_42
    )
    .route(&format!("GET {r}/commits/{id}/status"), fixtures::STATUS_42);
  s.forge_use(
    "origin",
    Arc::new(gitux_forge_github::GitHub::new(fixtures::remote(), t))
  );
}

/// A CI rollup's glyph and colour: green, amber or red.
pub(crate) fn check_look(c: CheckState) -> (&'static rune::Icon, Color) {
  match c {
    CheckState::Success => (&icons::CI_PASS, oklch(0.72, 0.16, 150.0)),
    CheckState::Pending => (&icons::CI_PENDING, oklch(0.78, 0.15, 75.0)),
    CheckState::Failure => (&icons::CI_FAIL, style::danger())
  }
}

/// A CI rollup at `size`, with its meaning as a tooltip.
pub(crate) fn check_icon(c: CheckState, size: f32) -> El {
  let (icon, ink) = check_look(c);
  rune::icon(icon, size).color(ink).help(c.label())
}

/// What a pull request's row and chip say after its title: draft, the review,
/// the CI.
fn summary(pr: &PullRequest) -> String {
  let mut parts = vec![
    format!("#{} {}", pr.number, pr.title),
    format!("{} → {}", pr.head, pr.base),
    format!("by {}", pr.author),
  ];
  if pr.draft {
    parts.push("Draft".into());
  }
  if let Some(r) = pr.review_state {
    parts.push(r.label().into());
  }
  if let Some(c) = pr.checks {
    parts.push(c.label().into());
  }
  parts.join(" · ")
}

/// A one-line note in the section, at the rows' indent.
fn note(key: &str, msg: &str) -> El {
  row()
    .key(key.to_string())
    .w_full()
    .h(ROW_H)
    .pl(sidebar::INSET)
    .pr(style::GUTTER)
    .items_center()
    .child(
      text(msg.to_string())
        .font(style::BODY)
        .color(style::faint())
        .truncate()
    )
}

fn pr_row(s: &State, pr: &PullRequest, k: &Kit, layer: &mut Vec<El>) -> El {
  let n = pr.number;
  let open = s.forge.open == Some(n);
  let mut item = sidebar::line(
    format!("pr:{n}"),
    0,
    None,
    Some(style::glyph(&icons::PULL_REQUEST, style::faint()))
  )
  .help(summary(pr))
  .on_press(move |s: &mut State| {
    if s.forge.open == Some(n) {
      s.close_pull_request();
    } else {
      s.open_pull_request(n);
    }
  })
  .on_double_press(move |s: &mut State| s.checkout_pull_request(n))
  .on_secondary_press(move |s: &mut State, at: PointerPress, _: &mut Tx| {
    s.forge.menu = Some((n, at))
  })
  .child(
    text(format!("#{n}"))
      .font(style::MONO_SMALL)
      .color(style::faint())
      .ml(2.0)
  )
  .child(sidebar::name(pr.title.clone(), open));
  if pr.draft {
    item = item.child(text("Draft").font(style::SMALL).color(style::faint()));
  }
  if let Some(c) = pr.checks {
    item = item.child(check_icon(c, 12.0).key(format!("pr-ci:{n}")));
  }
  if open {
    item = style::selected(item);
  }
  let point = s.forge.menu.filter(|(m, _)| *m == n).map(|(_, at)| at);
  if point.is_none() {
    return item;
  }
  let url = pr.url.clone();
  let copy = pr.url.clone();
  let mut menu = context_menu(format!("pr-menu:{n}"), item, point)
    .item(
      MenuItem::new("Show Details")
        .key("menu:pr-show")
        .glyph(&icons::PULL_REQUEST)
        .on_select(move |s: &mut State| s.open_pull_request(n))
    )
    .item(
      MenuItem::new(format!("Check Out {}", pr.head))
        .key("menu:pr-checkout")
        .glyph(&icons::CHECKOUT)
        .disabled(s.forge.checking_out.is_some())
        .on_select(move |s: &mut State| s.checkout_pull_request(n))
    )
    .separator()
    .item(
      MenuItem::new(format!("Open on {NAME}"))
        .key("menu:pr-open-web")
        .glyph(&icons::OPEN)
        .on_select(move |s: &mut State| s.open_url(&url))
    );
  menu = menu.item(
    MenuItem::new("Copy Link")
      .key("menu:pr-copy")
      .glyph(&icons::COPY)
      .on_select_tx(move |s: &mut State, tx: &mut Tx| {
        s.forge.menu = None;
        tx.copy(copy.clone());
      })
  );
  menu
    .on_close(|s: &mut State| s.forge.menu = None)
    .build(k, layer)
}

/// The Pull Requests section of the sidebar, when a remote is on GitHub: the
/// open pull requests, or a calm note saying why there are none to show.
pub(crate) fn sidebar_section(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
  let out = col().key("pull-requests").w_full();
  if s.forge.remote.is_none() {
    return out;
  }
  let filtering = sidebar::filter(s).is_some();
  let prs: Vec<&PullRequest> = s
    .forge
    .pull_requests()
    .iter()
    .filter(|p| sidebar::shows(s, &p.title) || sidebar::shows(s, &format!("#{}", p.number)))
    .collect();
  if filtering && prs.is_empty() {
    return out;
  }
  let refresh = matches!(s.forge.link, Link::Ready(_) | Link::SignedOut).then(|| {
    style::icon_button(&icons::FETCH, "Refresh pull requests")
      .on_press(|s: &mut State| s.refresh_forges())
      .build(k)
      .key("pr-refresh")
      .opacity(if s.forge.busy > 0 { 0.45 } else { 1.0 })
  });
  let (head, open) = sidebar::heading(s, "Pull Requests", prs.len(), refresh);
  let mut out = out.child(head);
  if !open && !filtering {
    return out;
  }
  match (&s.forge.link, &s.forge.listing) {
    (Link::SignedOut, _) => {
      let host = s
        .forge
        .remote
        .as_ref()
        .map_or("github.com", |(_, r)| r.host.as_str());
      let cmd = if host == "github.com" {
        "gh auth login".to_string()
      } else {
        format!("gh auth login -h {host}")
      };
      return out.child(
        note("pr-signin", &format!("Sign in with `{cmd}`"))
          .help(format!(
            "gitux reads pull requests with the GitHub CLI's sign-in, or GH_TOKEN. Run `{cmd}` in \
             a terminal, then click here or press F5."
          ))
          .hover(style::raised())
          .on_press(|s: &mut State| s.refresh_forges())
      );
    }
    (Link::Off | Link::Connecting, _) | (Link::Ready(_), None) => {
      return out.child(note("pr-loading", "Loading…"));
    }
    (Link::Ready(_), Some(Err(e))) => {
      return out.child(note("pr-error", "Couldn't load pull requests").help(e.clone()));
    }
    (Link::Ready(_), Some(Ok(_))) => {}
  }
  if prs.is_empty() {
    return out.child(note("pr-none", "No open pull requests"));
  }
  for pr in prs {
    out = out.child(pr_row(s, pr, k, layer));
  }
  out
}

/// The toolbar's pull request button: the current branch's pull request with
/// its CI, which opens it; or Create Pull Request when the branch has none.
/// Nothing without GitHub.
pub(crate) fn toolbar_item(s: &State, t: &tok::Theme) -> El {
  if s.forge.client().is_none() || s.forge.listing.is_none() {
    return el();
  }
  let button = |key: &str, help: String| {
    row()
      .key(key.to_string())
      .h(26.0)
      .px(8.0)
      .gap(6.0)
      .items_center()
      .radius(4.0)
      .help(help)
      .hover(style::raised())
      .press(style::line())
      .paint_contained_self()
      .child(rune::icon(&icons::PULL_REQUEST, style::ICON).color(style::dim()))
  };
  if let Some(pr) = s.current_pull_request() {
    let n = pr.number;
    let mut b = button("pr-current", summary(pr))
      .on_press(move |s: &mut State| s.open_pull_request(n))
      .child(text(format!("#{n}")).font(style::BODY).color(t.text));
    if let Some(c) = pr.checks {
      b = b.child(check_icon(c, 14.0).key("pr-current-ci"));
    }
    if s.forge.open == Some(n) {
      b = b.fill(style::raised());
    }
    return b;
  }
  let Some(head) = s.head.clone() else {
    return el();
  };
  if s.forge.default_branch() == Some(head.as_str()) {
    return el();
  }
  button("pr-create", format!("Create a pull request from {head}…"))
    .on_press(|s: &mut State| s.open_create_pr())
    .child(text("Pull Request").font(style::BODY).color(style::dim()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
pub(crate) mod tests {
  use std::path::{Path, PathBuf};
  use std::process::Command;

  use gitux_forge_github::{FixtureTransport, GitHub, fixtures};
  use rune::{Env, Runtime};

  use super::*;
  use crate::view;

  pub(crate) fn press(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is on screen"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..4 {
      rt.frame(1.0 / 60.0);
    }
  }

  pub(crate) fn right_click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is on screen"));
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    for _ in 0..4 {
      rt.frame(1.0 / 60.0);
    }
  }

  pub(crate) fn runtime(s: State) -> Runtime<State> {
    let env = Env { system_dark: true, scale: 2.0 };
    let mut rt = Runtime::new(s, view, (1200.0, 760.0), env);
    rt.frame(0.0);
    rt
  }

  /// A repository on `main` with a branch `graph-lanes` (pull request #42's
  /// head) checked out and pushed to `origin`, a bare repository standing in
  /// for GitHub that also has #42's head at `refs/pull/42/head`; removed on
  /// drop.
  pub(crate) struct Forge(pub PathBuf);

  impl Forge {
    pub(crate) fn new(name: &str) -> Self {
      let dir = std::env::temp_dir().join(format!("gitux-forge-ui-{name}-{}", std::process::id()));
      std::fs::remove_dir_all(&dir).ok();
      std::fs::create_dir_all(dir.join("work")).unwrap();
      let f = Forge(dir);
      f.git(&["init", "-q", "-b", "main"]);
      f.commit("first");
      f.git(&["init", "-q", "--bare", "../origin.git"]);
      f.git(&["remote", "add", "origin", "../origin.git"]);
      f.git(&["push", "-q", "-u", "origin", "main"]);
      f.git(&["checkout", "-q", "-b", "graph-lanes"]);
      f.commit("Count lanes before drawing\n\nThe count decides the column width.");
      f.commit("Reuse freed lanes");
      f.git(&["push", "-q", "-u", "origin", "graph-lanes"]);
      f.git(&["push", "-q", "origin", "graph-lanes:refs/pull/42/head"]);
      f
    }

    pub(crate) fn work(&self) -> PathBuf {
      self.0.join("work")
    }

    pub(crate) fn git(&self, args: &[&str]) -> String {
      let out = Command::new("git")
        .args([
          "-c",
          "user.name=Tester",
          "-c",
          "user.email=t@example.com",
          "-c",
          "commit.gpgsign=false"
        ])
        .args(args)
        .current_dir(self.work())
        .output()
        .unwrap();
      assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
      );
      String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    pub(crate) fn commit(&self, msg: &str) {
      self.git(&["commit", "-q", "--allow-empty", "-m", msg]);
    }
  }

  impl Drop for Forge {
    fn drop(&mut self) {
      std::fs::remove_dir_all(&self.0).ok();
    }
  }

  /// `path`'s repository talking to the recorded GitHub, with `extra` routes;
  /// returns the client to read what was sent.
  pub(crate) fn with_fixtures(
    path: &Path, extra: FixtureTransport
  ) -> (State, Arc<GitHub<FixtureTransport>>) {
    let mut s = State::load(path.to_path_buf());
    let mut t = fixtures::transport();
    for (route, body) in extra.routes() {
      t = t.route(&route, &body);
    }
    let client = Arc::new(GitHub::new(fixtures::remote(), t));
    s.forge_use("origin", client.clone());
    (s, client)
  }

  #[test]
  fn the_sidebar_lists_open_pull_requests_and_a_click_shows_one() {
    let repo = Forge::new("list");
    let (s, _) = with_fixtures(&repo.work(), FixtureTransport::new());
    let mut rt = runtime(s);
    for n in [42, 43, 44] {
      assert!(rt.find(&format!("pr:{n}")).is_some(), "#{n} listed");
    }
    assert!(rt.find("pr-ci:42").is_some() && rt.find("pr-ci:43").is_some());
    assert!(rt.find("pr-ci:44").is_none(), "#44 has no CI");

    press(&mut rt, "pr:42");
    assert_eq!(rt.state.forge.open, Some(42));
    assert!(rt.find("pr-panel").is_some());
    for key in [
      "pr-body",
      "pr-check:bench",
      "pr-check:ci/circleci: test",
      "pr-review:alice",
      "pr-review:bob",
      "pr-commit:4141414"
    ] {
      assert!(rt.find(key).is_some(), "{key} shows");
    }
    // Selecting a commit puts the commit back in the panel; Escape closes it.
    let first = rt.state.commits[0].id.clone();
    press(&mut rt, &format!("commit:{first}"));
    assert_eq!(rt.state.forge.open, None);
    press(&mut rt, "pr:43");
    assert!(rt.state.forge.close_top());
    assert!(rt.state.forge.open.is_none());
  }

  #[test]
  fn signed_out_shows_how_to_sign_in_and_nothing_else() {
    let repo = Forge::new("signed-out");
    let mut s = State::load(repo.work());
    s.forge.remote = Some(("origin".into(), fixtures::remote()));
    s.forge.link = Link::SignedOut;
    let mut rt = runtime(s);
    assert!(rt.find("pr-signin").is_some());
    assert!(rt.find("pr-current").is_none());
    // No remote on GitHub: no section at all.
    rt.update(|s, _| s.forge.remote = None);
    rt.frame(1.0 / 60.0);
    assert!(rt.find("pr-signin").is_none());
  }

  #[test]
  fn the_toolbar_shows_the_current_branchs_pull_request_and_its_ci() {
    let repo = Forge::new("toolbar");
    let (s, _) = with_fixtures(&repo.work(), FixtureTransport::new());
    assert_eq!(s.current_pull_request().map(|p| p.number), Some(42));
    let mut rt = runtime(s);
    assert!(rt.find("pr-current-ci").is_some());
    press(&mut rt, "pr-current");
    assert_eq!(rt.state.forge.open, Some(42));
  }

  #[test]
  fn check_out_fetches_the_pull_ref_onto_its_branch() {
    let repo = Forge::new("checkout");
    repo.git(&["checkout", "-q", "main"]);
    repo.git(&["branch", "-q", "-D", "graph-lanes"]);
    let (s, _) = with_fixtures(&repo.work(), FixtureTransport::new());
    let mut rt = runtime(s);
    assert_eq!(rt.state.head.as_deref(), Some("main"));
    press(&mut rt, "pr:42");
    press(&mut rt, "pr-checkout");
    assert_eq!(rt.state.notice, None);
    assert_eq!(rt.state.head.as_deref(), Some("graph-lanes"));
    assert_eq!(repo.git(&["log", "-1", "--format=%s"]), "Reuse freed lanes");
  }

  #[test]
  fn commits_with_ci_show_its_mark_in_the_history() {
    let repo = Forge::new("ci");
    let head = repo.git(&["rev-parse", "HEAD"]);
    let parent = repo.git(&["rev-parse", "HEAD~1"]);
    let checks = format!(
      r#"{{"data":{{"repository":{{"object":{{"history":{{"nodes":[{{"oid":"{head}","statusCheckRollup":{{"state":"FAILURE"}}}},{{"oid":"{parent}","statusCheckRollup":{{"state":"SUCCESS"}}}}]}}}}}}}}}}"#
    );
    let (s, client) = with_fixtures(
      &repo.work(),
      FixtureTransport::new().route("POST graphql CommitChecks", &checks)
    );
    // Asked for the default branch and the current branch's upstream.
    let asked: Vec<String> = client
      .transport()
      .sent()
      .into_iter()
      .filter(|(l, _)| l.contains("CommitChecks"))
      .filter_map(|(_, b)| b)
      .collect();
    assert_eq!(asked.len(), 2);
    assert!(asked[0].contains(r#""rev":"main""#) && asked[1].contains(r#""rev":"graph-lanes""#));
    assert_eq!(s.forge.checks.get(&head), Some(&CheckState::Failure));
    let rt = runtime(s);
    assert!(rt.find(&format!("ci:{head}")).is_some());
    assert!(rt.find(&format!("ci:{parent}")).is_some());
  }

  #[test]
  fn a_selected_commit_lists_its_check_runs() {
    let repo = Forge::new("ci-runs");
    let head = repo.git(&["rev-parse", "HEAD"]);
    let checks = format!(
      r#"{{"data":{{"repository":{{"object":{{"history":{{"nodes":[{{"oid":"{head}","statusCheckRollup":{{"state":"PENDING"}}}}]}}}}}}}}}}"#
    );
    let r = "/repos/anomalyco/gitux";
    let (s, client) = with_fixtures(
      &repo.work(),
      FixtureTransport::new()
        .route("POST graphql CommitChecks", &checks)
        .route(
          &format!("GET {r}/commits/{head}/check-runs"),
          fixtures::CHECK_RUNS_42
        )
        .route(
          &format!("GET {r}/commits/{head}/status"),
          fixtures::STATUS_42
        )
    );
    let mut s = s;
    s.commit_tab = crate::detail::CommitTab::Commit;
    let mut rt = runtime(s);
    press(&mut rt, &format!("commit:{head}"));
    let runs = rt.state.ci_runs(&head).expect("the head's runs are read");
    assert_eq!(runs.len(), 5);
    let build = runs
      .iter()
      .find(|r| r.name == "build (ubuntu-latest)")
      .unwrap();
    assert_eq!(build.elapsed, Some(150));
    assert_eq!(
      crate::ci::tooltip(&rt.state, &head, "Checks running"),
      "Checks running: 1 running, 4 passed"
    );
    rt.frame(1.0 / 60.0);
    assert!(rt.find("ci-section").is_some());
    // The running one sorts first; a click opens it on GitHub.
    press(&mut rt, "ci-run:3");
    assert_eq!(
      rt.state.forge.opened.last().map(String::as_str),
      Some("https://github.com/anomalyco/gitux/actions/runs/1/job/4")
    );
    // Still running: nothing again right away, then read again after a while.
    assert!(!rt.state.recheck_ci());
    let asked = |c: &GitHub<FixtureTransport>| {
      c.transport()
        .sent()
        .iter()
        .filter(|(l, _)| l.contains("/check-runs"))
        .count()
    };
    let before = asked(&client);
    if let Some(ci) = &mut rt.state.ci {
      ci.asked -= crate::ci::RECHECK;
    }
    assert!(rt.state.recheck_ci());
    assert_eq!(asked(&client), before + 1);
    assert!(
      rt.state.ci_runs(&head).is_some(),
      "the rows stay while it rereads"
    );
  }

  #[test]
  fn open_on_github_is_in_the_commit_branch_and_pull_request_menus() {
    let repo = Forge::new("web");
    let (s, _) = with_fixtures(&repo.work(), FixtureTransport::new());
    let id = s.commits[0].id.clone();
    let mut rt = runtime(s);
    right_click(&mut rt, &format!("commit:{id}"));
    press(&mut rt, "menu:commit-open-web");
    right_click(&mut rt, "branch:graph-lanes");
    press(&mut rt, "menu:branch-open-web");
    right_click(&mut rt, "pr:43");
    press(&mut rt, "menu:pr-open-web");
    assert_eq!(
      rt.state.forge.opened,
      vec![
        format!("https://github.com/anomalyco/gitux/commit/{id}"),
        "https://github.com/anomalyco/gitux/tree/graph-lanes".to_string(),
        "https://github.com/anomalyco/gitux/pull/43".to_string(),
      ]
    );
    assert!(
      rt.state.commit_menu.is_none() &&
        rt.state.branch_menu.is_none() &&
        rt.state.forge.menu.is_none()
    );
  }

  #[test]
  fn the_repository_opens_on_its_forge_from_the_toolbar_and_the_actions_menu() {
    let repo = Forge::new("repo-web");
    let (s, _) = with_fixtures(&repo.work(), FixtureTransport::new());
    let mut rt = runtime(s);
    press(&mut rt, "toolbar-web");
    press(&mut rt, "repo-actions");
    press(&mut rt, "action:open-web");
    let home = "https://github.com/anomalyco/gitux".to_string();
    assert_eq!(rt.state.forge.opened, vec![home.clone(), home]);
    assert!(!rt.state.actions_menu);

    // A repository on GitLab opens its project page there instead.
    let mut s = State::load(repo.work());
    s.gitlab.project = Some(gitux_forge_gitlab::Project::new(
      "gitlab.example.com",
      "group/app"
    ));
    s.open_repo_on_web();
    assert_eq!(s.gitlab.opened, ["https://gitlab.example.com/group/app"]);
    // On neither, it says so.
    let mut s = State::load(repo.work());
    s.open_repo_on_web();
    assert!(
      s.notice
        .as_deref()
        .is_some_and(|n| n.contains("no remote on GitHub or GitLab"))
    );
    assert!(rt.find("toolbar-web").is_some());
  }
}
