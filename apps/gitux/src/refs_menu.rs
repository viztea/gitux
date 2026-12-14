//! Branch, remote and tag management, as Fork does it.
//!
//! - Local branches with an upstream show ↑ahead ↓behind on the right of their
//!   row, and the toolbar's pull and push buttons show the current branch's.
//! - A branch's context menu renames it (inline), deletes it (asking to force
//!   when it isn't merged), sets or unsets its upstream, pushes it, merges it
//!   into or rebases the current branch onto it, branches from it, and compares
//!   it with the current branch.
//! - Remotes are listed with their branches under them, collapsible. The
//!   heading's plus adds a remote; a remote's context menu fetches it, prunes
//!   branches deleted there, edits its URL, renames or removes it.
//! - A tag's context menu pushes it, deletes it here or on a remote, or copies
//!   its name.
//! - The toolbar's fetch, pull and push buttons open popovers with their
//!   options.
//!
//! Commands that talk to a remote run in the background as a [`RemoteJob`].

use std::collections::HashSet;

use gitux_git::{RemoteJob, RemoteOp};
use rune::{El, Key, PointerPress, TextEdit, Tx, col, row, text, text_input, tok};
use rune_kit::{
  Button, ButtonVariant, Checkbox, Kit, MenuEntry, MenuItem, Popover, SegmentedControl,
  context_menu
};

use crate::confirm::Confirm;
use crate::recovery::{AfterRemote, RemoteTask};
use crate::style::{self, GUTTER, ICON, ICON_GAP, MenuGlyph, ROW_H};
use crate::{RemoteCompletion, Snapshot, State, icons, sidebar};

/// Which toolbar popover is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpPopover {
  Fetch,
  Pull,
  Push
}

/// The push popover's choices, filled in for the current branch when it opens.
#[derive(Debug, Clone, Default)]
pub struct PushOptions {
  pub remote: Option<String>,
  /// The branch's name on the remote.
  pub target: TextEdit,
  pub tags: bool,
  pub force_with_lease: bool
}

/// The pull popover's choices, kept for the session.
#[derive(Debug, Clone, Copy, Default)]
pub struct PullOptions {
  pub rebase: bool,
  pub autostash: bool
}

/// The fetch popover's choices, kept for the session.
#[derive(Debug, Clone)]
pub struct FetchOptions {
  /// Fetch every remote rather than `remote`.
  pub all: bool,
  pub remote: Option<String>,
  pub prune: bool
}

impl Default for FetchOptions {
  fn default() -> Self {
    FetchOptions { all: true, remote: None, prune: true }
  }
}

/// A dialog asking for names or URLs. Only one is ever open, so its size
/// doesn't matter.
#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum RefDialog {
  AddRemote {
    name: TextEdit,
    url: TextEdit
  },
  EditUrl {
    remote: String,
    url: TextEdit
  },
  RenameRemote {
    remote: String,
    name: TextEdit
  },
  /// A new branch at `base`, checked out when `checkout` is set.
  NewBranch {
    base: String,
    name: TextEdit,
    checkout: bool
  },
  PushNewBranch {
    remote: String,
    branch: String,
    base: String,
    name: TextEdit
  }
}

impl RefDialog {
  fn title(&self) -> String {
    match self {
      RefDialog::AddRemote { .. } => "Add remote".into(),
      RefDialog::EditUrl { remote, .. } => format!("Edit URL of {remote}"),
      RefDialog::RenameRemote { remote, .. } => format!("Rename {remote}"),
      RefDialog::NewBranch { base, .. } => format!("New branch from {base}"),
      RefDialog::PushNewBranch { remote, .. } => format!("Push to a new branch on {remote}")
    }
  }

  fn button(&self) -> &'static str {
    match self {
      RefDialog::AddRemote { .. } => "Add Remote",
      RefDialog::EditUrl { .. } => "Save",
      RefDialog::RenameRemote { .. } => "Rename",
      RefDialog::NewBranch { checkout: true, .. } => "Create and Check Out",
      RefDialog::NewBranch { .. } => "Create",
      RefDialog::PushNewBranch { .. } => "Push New Branch"
    }
  }

  /// Its text fields: label, placeholder, contents.
  fn fields(&self) -> Vec<(&'static str, &'static str, &TextEdit)> {
    match self {
      RefDialog::AddRemote { name, url } => {
        vec![
          ("Name", "origin", name),
          ("URL", "https://example.com/repo.git or a path", url),
        ]
      }
      RefDialog::EditUrl { url, .. } => {
        vec![("URL", "https://example.com/repo.git or a path", url)]
      }
      RefDialog::RenameRemote { name, .. } => vec![("Name", "New remote name", name)],
      RefDialog::NewBranch { name, .. } | RefDialog::PushNewBranch { name, .. } => {
        vec![("Name", "New branch name", name)]
      }
    }
  }

  fn field_mut(&mut self, i: usize) -> Option<&mut TextEdit> {
    match (self, i) {
      (RefDialog::AddRemote { name, .. }, 0) => Some(name),
      (RefDialog::AddRemote { url, .. }, 1) => Some(url),
      (RefDialog::EditUrl { url, .. }, 0) => Some(url),
      (RefDialog::RenameRemote { name, .. }, 0) => Some(name),
      (RefDialog::NewBranch { name, .. } | RefDialog::PushNewBranch { name, .. }, 0) => Some(name),
      _ => None
    }
  }
}

/// Destructive ref actions waiting in [`Confirm::Refs`].
#[derive(Debug, Clone)]
pub enum RefConfirm {
  /// Delete a branch that isn't merged.
  ForceDeleteBranch(String),
  DeleteTag(String),
  DeleteRemoteTag {
    remote: String,
    tag: String
  },
  RemoveRemote(String),
  /// A push with force-with-lease.
  ForcePush {
    job: RemoteJob,
    endpoint: Option<String>
  }
}

impl RefConfirm {
  pub fn title(&self) -> String {
    match self {
      RefConfirm::ForceDeleteBranch(b) => format!("Delete unmerged branch {b}?"),
      RefConfirm::DeleteTag(t) => format!("Delete tag {t}?"),
      RefConfirm::DeleteRemoteTag { remote, tag } => format!("Delete tag {tag} on {remote}?"),
      RefConfirm::RemoveRemote(r) => format!("Remove remote {r}?"),
      RefConfirm::ForcePush { job: RemoteJob::Push { remote, target, .. }, .. } => {
        format!("Force push to {remote}/{target}?")
      }
      RefConfirm::ForcePush { .. } => "Force push?".into()
    }
  }

  pub fn description(&self) -> String {
    match self {
      RefConfirm::ForceDeleteBranch(b) => {
        format!(
          "{b} has commits that aren't merged into the current branch or its upstream. They are \
           lost unless another ref points at them."
        )
      }
      RefConfirm::DeleteTag(_) => {
        "The tag is deleted from this repository. A copy on a remote stays.".into()
      }
      RefConfirm::DeleteRemoteTag { .. } => {
        "The tag is deleted for everyone who fetches from this remote. The local tag stays.".into()
      }
      RefConfirm::RemoveRemote(_) => "Its remote-tracking branches are deleted, and branches \
                                      tracking them lose their upstream."
        .into(),
      RefConfirm::ForcePush {
        job: RemoteJob::Push { lease_expected: Some(tip), .. },
        ..
      } => format!(
        "The remote branch is overwritten only if it still points at {}. Commits only on the \
         remote are lost.",
        tip.get(..12).unwrap_or(tip)
      ),
      RefConfirm::ForcePush { .. } => "The remote branch is overwritten if it is still where it \
                                       was last fetched. Commits only on the remote are lost."
        .into()
    }
  }

  pub fn button(&self) -> &'static str {
    match self {
      RefConfirm::ForceDeleteBranch(_) => "Force Delete",
      RefConfirm::DeleteTag(_) | RefConfirm::DeleteRemoteTag { .. } => "Delete Tag",
      RefConfirm::RemoveRemote(_) => "Remove Remote",
      RefConfirm::ForcePush { .. } => "Force Push"
    }
  }
}

/// The sidebar's and toolbar's ref-management state.
#[derive(Default)]
pub struct RefsUi {
  /// The branch being renamed inline, and its new name.
  pub renaming: Option<(String, TextEdit)>,
  /// Which context-menu submenu is open, by key.
  pub sub: Option<String>,
  /// The remote whose context menu is open, and where it was opened.
  pub remote_menu: Option<(String, PointerPress)>,
  /// The tag whose context menu is open, and where it was opened.
  pub tag_menu: Option<(String, PointerPress)>,
  /// Remotes whose branches are hidden.
  pub collapsed: HashSet<String>,
  pub dialog: Option<RefDialog>,
  pub popover: Option<OpPopover>,
  pub push: PushOptions,
  pub pull: PullOptions,
  pub fetch: FetchOptions,
  /// What the running job says in the toolbar.
  pub job_label: Option<String>,
  recovery_pull: bool,
  /// Stands in for a field whose dialog has closed, so edits arriving late go
  /// nowhere.
  spare: TextEdit
}

impl RefsUi {
  fn rename_edit(&mut self) -> &mut TextEdit {
    match &mut self.renaming {
      Some((_, e)) => e,
      None => &mut self.spare
    }
  }

  fn dialog_field(&mut self, i: usize) -> &mut TextEdit {
    match self.dialog.as_mut().and_then(|d| d.field_mut(i)) {
      Some(e) => e,
      None => &mut self.spare
    }
  }
}

/// A focused field holding `text`, all of it selected so typing replaces it.
fn focused(text: &str) -> TextEdit {
  let mut e = TextEdit::new(text);
  e.anchor = 0;
  e.focused = true;
  e
}

impl State {
  /// Starts `job` on a background thread unless a remote command is already
  /// running; it shares the toolbar's progress and result handling with
  /// [`RemoteOp`].
  pub(crate) fn start_job(&mut self, job: RemoteJob) {
    self.start_remote_task(RemoteTask::Git(job), None);
  }

  pub(crate) fn recovery_pull_running(&self) -> bool {
    self.op.is_some() && self.refs_ui.recovery_pull
  }

  pub(crate) fn start_remote_task(&mut self, task: RemoteTask, after: Option<AfterRemote>) {
    if self.op.is_some() {
      return;
    }
    let Some(repo) = self.repo.clone() else {
      return;
    };
    let kind = match &task {
      RemoteTask::Git(
        RemoteJob::Fetch { .. } | RemoteJob::Prune { .. } | RemoteJob::SubmoduleUpdate { .. }
      ) |
      RemoteTask::FetchLease(_) => RemoteOp::Fetch,
      RemoteTask::Git(RemoteJob::Pull { .. }) | RemoteTask::Pull { .. } => RemoteOp::Pull,
      _ => RemoteOp::Push
    };
    self.refs_ui.recovery_pull = matches!(task, RemoteTask::Pull { .. });
    let (send, recv) = std::sync::mpsc::channel();
    let waker = self.waker.clone();
    let starting_head = self.head.clone();
    if !matches!(task, RemoteTask::FetchLease(_)) {
      self.clear_notice();
    }
    self.refs_ui.job_label = Some(match &task {
      RemoteTask::Git(job) | RemoteTask::VerifiedPush { job, .. } => job.progress(),
      RemoteTask::Pull { .. } => "Pulling…".into(),
      RemoteTask::FetchLease(_) => "Fetching the remote branch…".into()
    });
    let queued = repo.enqueue(move |root| {
      let result = task.run(root, starting_head, after);
      let snapshot = gitux_git::Repo::discover(root)
        .and_then(|repo| Snapshot::read(&repo))
        .map_err(|e| e.to_string());
      if send.send(RemoteCompletion { result, snapshot }).is_ok() &&
        let Some(w) = waker
      {
        w();
      }
    });
    match queued {
      Ok(()) => self.op = Some((kind, recv)),
      Err(error) => self.failure(error.to_string(), None)
    }
  }

  pub(crate) fn open_push_new_branch(&mut self, remote: String, branch: String, base: String) {
    self.refs_ui.dialog =
      Some(RefDialog::PushNewBranch { remote, branch, base, name: focused("") });
  }

  /// The current branch's upstream counts: (ahead, behind).
  pub(crate) fn head_tracking(&self) -> (usize, usize) {
    self
      .head
      .as_ref()
      .and_then(|h| self.refs_info.tracking.get(h))
      .map_or((0, 0), |t| (t.ahead, t.behind))
  }

  fn close_menus(&mut self) {
    self.branch_menu = None;
    self.refs_ui.remote_menu = None;
    self.refs_ui.tag_menu = None;
    self.refs_ui.sub = None;
  }

  /// Deletes `branch`, asking first when it isn't merged.
  pub(crate) fn delete_branch_asking(&mut self, branch: &str) {
    let branch = branch.to_owned();
    let target = branch.clone();
    self.request_git(
      None,
      move |r| Ok(r.is_merged(&target)),
      move |s, result| match result {
        Ok(true) => s.run(move |r| r.delete_branch(&branch)),
        Ok(false) => s.confirm = Some(Confirm::Refs(RefConfirm::ForceDeleteBranch(branch))),
        Err(error) => s.notice = Some(error.to_string())
      }
    );
  }

  /// Pushes `branch` to its upstream, or sets one on the default remote.
  pub(crate) fn push_branch(&mut self, branch: &str) {
    let Some(remote) = self.refs_info.push_remote(branch) else {
      // Nowhere to push yet: offer to make somewhere.
      self.open_publish(None);
      return;
    };
    let tracking = self.refs_info.tracking.get(branch);
    let target = tracking
      .map(|t| self.refs_info.split_remote_branch(&t.upstream))
      .filter(|(r, _)| *r == remote)
      .map_or_else(|| branch.to_string(), |(_, b)| b.to_string());
    self.start_job(RemoteJob::Push {
      remote,
      branch: branch.to_string(),
      target,
      set_upstream: tracking.is_none(),
      tags: false,
      force_with_lease: false,
      lease_expected: None
    });
  }

  /// Opens or closes a toolbar popover, filling the push options in for the
  /// current branch.
  pub(crate) fn toggle_popover(&mut self, which: OpPopover) {
    if self.refs_ui.popover == Some(which) {
      self.refs_ui.popover = None;
      return;
    }
    if which == OpPopover::Push {
      let head = self.head.clone().unwrap_or_default();
      let remote = self.refs_info.push_remote(&head);
      let target = self
        .refs_info
        .tracking
        .get(&head)
        .map(|t| {
          self
            .refs_info
            .split_remote_branch(&t.upstream)
            .1
            .to_string()
        })
        .unwrap_or_else(|| head.clone());
      self.refs_ui.push = PushOptions {
        remote,
        target: TextEdit::new(&target),
        tags: false,
        force_with_lease: false
      };
    }
    if which == OpPopover::Fetch {
      let f = &mut self.refs_ui.fetch;
      if f
        .remote
        .as_ref()
        .is_none_or(|r| !self.refs_info.remotes.iter().any(|x| &x.name == r))
      {
        f.remote = self.refs_info.remotes.first().map(|r| r.name.clone());
      }
    }
    self.refs_ui.popover = Some(which);
  }

  /// Runs the open popover's command with its options.
  pub(crate) fn run_popover(&mut self) {
    let Some(which) = self.refs_ui.popover else {
      return;
    };
    let job = match which {
      OpPopover::Fetch => {
        let f = &self.refs_ui.fetch;
        RemoteJob::Fetch {
          remote: if f.all { None } else { f.remote.clone() },
          prune: f.prune
        }
      }
      OpPopover::Pull => RemoteJob::Pull {
        rebase: self.refs_ui.pull.rebase,
        autostash: self.refs_ui.pull.autostash
      },
      OpPopover::Push => {
        let Some(branch) = self.head.clone() else {
          self.notice = Some("HEAD is detached: check out a branch to push it.".into());
          return;
        };
        let p = &self.refs_ui.push;
        let Some(remote) = p.remote.clone() else {
          self.refs_ui.popover = None;
          self.open_publish(None);
          return;
        };
        let target = p.target.text.trim().to_string();
        let target = if target.is_empty() {
          branch.clone()
        } else {
          target
        };
        let set_upstream = !self.refs_info.tracking.contains_key(&branch);
        let job = RemoteJob::Push {
          remote,
          branch,
          target,
          set_upstream,
          tags: p.tags,
          force_with_lease: p.force_with_lease,
          lease_expected: None
        };
        if p.force_with_lease && self.settings.general.confirm_force_push {
          self.refs_ui.popover = None;
          self.confirm = Some(Confirm::Refs(RefConfirm::ForcePush { job, endpoint: None }));
          return;
        }
        job
      }
    };
    self.refs_ui.popover = None;
    self.start_job(job);
  }

  fn finish_rename(&mut self) {
    let Some((old, edit)) = self.refs_ui.renaming.take() else {
      return;
    };
    let new = edit.text.trim().to_string();
    if new.is_empty() || new == old {
      return;
    }
    let branch = old.clone();
    self.run_then(
      move |r| r.rename_branch(&branch, &new),
      move |s, ok| {
        if !ok && s.refs_ui.renaming.is_none() {
          s.refs_ui.renaming = Some((old, edit));
        }
      }
    );
  }

  pub(crate) fn submit_dialog(&mut self) {
    let Some(d) = self.refs_ui.dialog.take() else {
      return;
    };
    let draft = d.clone();
    let finish = move |s: &mut State, ok: bool| {
      if !ok &&
        s.refs_ui.dialog.is_none() &&
        !(matches!(draft, RefDialog::NewBranch { checkout: true, .. }) &&
          s.can_recover(crate::errors::Recovery::StashAndCheckout))
      {
        s.refs_ui.dialog = Some(draft);
      }
    };
    match d {
      RefDialog::AddRemote { name, url }
        if name.text.trim().is_empty() || url.text.trim().is_empty() =>
      {
        self.notice = Some("A remote needs a name and a URL.".into());
        self.refs_ui.dialog = Some(RefDialog::AddRemote { name, url });
      }
      RefDialog::NewBranch { base, name, checkout } if name.text.trim().is_empty() => {
        self.notice = Some("Name the branch first.".into());
        self.refs_ui.dialog = Some(RefDialog::NewBranch { base, name, checkout });
      }
      RefDialog::NewBranch { base, name, checkout: true } => {
        self.checkout_then(
          gitux_git::Checkout::NewBranch { name: name.text.trim().into(), base: Some(base) },
          finish
        );
      }
      RefDialog::PushNewBranch { remote, branch, base, name } => {
        let target = name.text.trim().to_string();
        if target.is_empty() || target == base {
          self.notice = Some("Enter a different branch name to push to.".into());
          self.refs_ui.dialog = Some(RefDialog::PushNewBranch { remote, branch, base, name });
          return;
        }
        if self.op.is_some() {
          self.refs_ui.dialog = Some(RefDialog::PushNewBranch { remote, branch, base, name });
          return;
        }
        self.start_remote_task(
          RemoteTask::Git(RemoteJob::PushNewBranch {
            remote: remote.clone(),
            branch,
            target: target.clone()
          }),
          Some(AfterRemote::OfferReview { remote, base, target })
        );
      }
      RefDialog::RenameRemote { remote, name } => {
        let old = remote.clone();
        let new = name.text.trim().to_string();
        let collapsed = new.clone();
        self.run_then(
          move |r| r.rename_remote(&old, &new),
          move |s, ok| {
            if ok && s.refs_ui.collapsed.remove(&remote) {
              s.refs_ui.collapsed.insert(collapsed);
            }
            finish(s, ok);
          }
        );
      }
      RefDialog::AddRemote { name, url } => {
        let (name, url) = (name.text.trim().to_owned(), url.text.trim().to_owned());
        self.run_then(move |r| r.add_remote(&name, &url), finish);
      }
      RefDialog::EditUrl { remote, url } => {
        let url = url.text.trim().to_owned();
        self.run_then(move |r| r.set_remote_url(&remote, &url), finish);
      }
      RefDialog::NewBranch { base, name, checkout: false } => {
        let name = name.text.trim().to_owned();
        self.run_then(move |r| r.create_branch_at(&name, &base, false), finish);
      }
    }
  }

  /// Runs a confirmed [`RefConfirm`].
  pub(crate) fn confirmed_ref(&mut self, c: RefConfirm) {
    match c {
      RefConfirm::ForceDeleteBranch(b) => {
        self.run(move |r| r.force_delete_branch(&b));
      }
      RefConfirm::DeleteTag(t) => {
        self.run(move |r| r.delete_tag(&t));
      }
      RefConfirm::DeleteRemoteTag { remote, tag } => {
        self.start_job(RemoteJob::DeleteRemoteTag { remote, tag })
      }
      RefConfirm::RemoveRemote(name) => {
        let remote = name.clone();
        self.run_then(
          move |r| r.remove_remote(&remote),
          move |s, ok| {
            if ok {
              s.refs_ui.collapsed.remove(&name);
            }
          }
        );
      }
      RefConfirm::ForcePush { job, endpoint: Some(endpoint) } => {
        self.start_remote_task(RemoteTask::VerifiedPush { job, endpoint }, None);
      }
      RefConfirm::ForcePush { job, endpoint: None } => self.start_job(job)
    }
  }
}

/// ↑ahead ↓behind for a branch with an upstream, leaving out zeros; `None` when
/// level.
pub fn tracking_counts(s: &State, branch: &str) -> Option<El> {
  let t = s.refs_info.tracking.get(branch)?;
  if t.ahead == 0 && t.behind == 0 && !t.gone {
    return None;
  }
  // An arrow icon and its count, as the history's sync column draws them.
  let count = |icon: &'static rune::Icon, n: usize| {
    row()
      .gap(1.0)
      .items_center()
      .child(rune::icon(icon, 12.0).color(style::faint()))
      .child(
        text(n.to_string())
          .font(style::MONO_SMALL)
          .color(style::faint())
      )
  };
  let mut out = row()
    .key(format!("tracking:{branch}"))
    .gap(6.0)
    .items_center()
    .help(format!("Upstream {}", t.upstream));
  if t.ahead > 0 {
    out = out.child(count(&icons::PUSH, t.ahead));
  }
  if t.behind > 0 {
    out = out.child(count(&icons::PULL, t.behind));
  }
  if t.gone {
    out = out.child(text("gone").font(style::SMALL).color(style::faint()));
  }
  Some(out)
}

/// The inline field that replaces a branch's row while it is renamed.
pub fn rename_row(edit: &TextEdit, depth: usize, t: &tok::Theme) -> El {
  let input = text_input(edit, style::BODY)
    .key("rename-field")
    .label("New branch name")
    .color(t.text)
    .grow(1.0)
    .on_edit(|s: &mut State| s.refs_ui.rename_edit())
    .on_submit(|s: &mut State, _| s.finish_rename())
    .on_key_preview(|s: &mut State, k, _| {
      if k.key == Key::Escape {
        s.refs_ui.renaming = None;
        return true;
      }
      false
    });
  sidebar::line(
    "rename-row".into(),
    depth,
    None,
    Some(style::glyph(&icons::BRANCH, style::accent()))
  )
  .child(
    style::field_box(row(), true)
      .grow(1.0)
      .min_w(0.0)
      .h(ROW_H - 2.0)
      .px(4.0)
      .items_center()
      .child(input)
  )
}

/// A branch's context menu around its row `item`.
pub fn branch_menu(
  s: &State, name: &str, is_head: bool, item: El, point: Option<PointerPress>, k: &Kit,
  layer: &mut Vec<El>
) -> El {
  let current = s.head.clone().unwrap_or_else(|| "HEAD".into());
  let n = || name.to_string();
  let mut menu = context_menu(format!("branch-menu:{name}"), item, point);
  if !is_head {
    let b = n();
    menu = menu.item(
      MenuItem::new(format!("Check Out {name}"))
        .key("menu:checkout")
        .glyph(&crate::icons::CHECKOUT)
        .on_select(move |s: &mut State| {
          s.close_menus();
          s.checkout(gitux_git::Checkout::Local(b.clone()));
        })
    );
    let b = n();
    menu = menu.item(
      MenuItem::new(format!("Merge {name} into {current}"))
        .key("menu:merge")
        .glyph(&crate::icons::MERGE)
        .on_select(move |s: &mut State| {
          s.close_menus();
          let b = b.clone();
          s.run(move |r| r.merge(&b));
        })
    );
    let b = n();
    menu = menu.item(
      MenuItem::new(format!("Rebase {current} onto {name}"))
        .key("menu:rebase")
        .glyph(&crate::icons::REBASE)
        .on_select(move |s: &mut State| {
          s.close_menus();
          let b = b.clone();
          s.run(move |r| r.rebase_onto(&b));
        })
    );
    let b = n();
    menu = menu
      .item(
        MenuItem::new("Show in History")
          .key("menu:show")
          .glyph(&crate::icons::HISTORY)
          .on_select_tx(move |s: &mut State, tx: &mut Tx| {
            s.close_menus();
            s.jump_to(&b, tx);
          })
      )
      .separator();
  }
  let b = n();
  menu = menu.item(
    MenuItem::new(format!("Push {name}"))
      .key("menu:push-branch")
      .glyph(&crate::icons::PUSH)
      .on_select(move |s: &mut State| {
        s.close_menus();
        s.push_branch(&b);
      })
  );
  menu = menu.item(upstream_item(s, name));
  if let Some(open) = crate::gitlab_view::open_item(s.gitlab_branch_url(name), |s| s.close_menus())
  {
    menu = menu.item(open);
  }
  menu = menu.separator();
  let b = n();
  menu = menu.item(
    MenuItem::new(format!("New Branch from {name}…"))
      .key("menu:branch-from")
      .glyph(&crate::icons::BRANCH)
      .on_select(move |s: &mut State| {
        s.close_menus();
        s.refs_ui.dialog =
          Some(RefDialog::NewBranch { base: b.clone(), name: focused(""), checkout: true });
      })
  );
  let b = n();
  menu = menu.item(
    MenuItem::new("Rename…")
      .key("menu:rename")
      .glyph(&crate::icons::RENAME)
      .on_select(move |s: &mut State| {
        s.close_menus();
        s.refs_ui.renaming = Some((b.clone(), focused(&b)));
      })
  );
  if let Some(web) = crate::forge::branch_web_item(s, name) {
    menu = menu.item(web);
  }
  if !is_head {
    let b = n();
    menu = menu.item(
      MenuItem::new(format!("Delete {name}"))
        .key("menu:delete")
        .danger_glyph(&crate::icons::TRASH)
        .on_select(move |s: &mut State| {
          s.close_menus();
          s.delete_branch_asking(&b);
        })
    );
  }
  menu
    .on_close(|s: &mut State| s.close_menus())
    .build(k, layer)
}

/// Set Upstream ▸ the remote branches, with Unset Upstream when there is one.
fn upstream_item(s: &State, branch: &str) -> MenuItem {
  let current = s.refs_info.tracking.get(branch).map(|t| t.upstream.clone());
  let mut entries = Vec::new();
  for rb in &s.remotes {
    let (b, up) = (branch.to_string(), rb.clone());
    entries.push(MenuEntry::item(
      MenuItem::new(rb.clone())
        .key(format!("menu:upstream:{rb}"))
        .checked(current.as_deref() == Some(rb.as_str()))
        .on_select(move |s: &mut State| {
          s.close_menus();
          let (b, up) = (b.clone(), up.clone());
          s.run(move |r| r.set_upstream(&b, &up));
        })
    ));
  }
  if entries.is_empty() {
    entries.push(MenuEntry::Label("No remote branches".into()));
  }
  if current.is_some() {
    let b = branch.to_string();
    entries.push(MenuEntry::Separator);
    entries.push(MenuEntry::item(
      MenuItem::new("Unset Upstream")
        .key("menu:unset-upstream")
        .glyph(&rune_kit::glyphs::CLOSE)
        .on_select(move |s: &mut State| {
          s.close_menus();
          let b = b.clone();
          s.run(move |r| r.unset_upstream(&b));
        })
    ));
  }
  let open = s.refs_ui.sub.as_deref() == Some("upstream");
  let label = match &current {
    Some(u) => format!("Upstream: {u}"),
    None => "Set Upstream".into()
  };
  MenuItem::new(label)
    .key("menu:upstream")
    .glyph(&crate::icons::LINK)
    .submenu(entries, open)
    .on_submenu(|s: &mut State, open| {
      s.refs_ui.sub = open.then(|| "upstream".into());
    })
}

/// A "Remotes" heading with a trailing + that adds a remote or creates one on
/// GitHub or GitLab.
fn remotes_heading(s: &State, n: usize, k: &Kit, layer: &mut Vec<El>) -> El {
  let add = crate::publish::remotes_add(s, k, layer, |s| {
    s.refs_ui.dialog = Some(RefDialog::AddRemote { name: focused(""), url: TextEdit::default() })
  });
  sidebar::heading(s, "Remotes", n, Some(add)).0
}

/// The remote's row: a disclosure chevron and its name; a click folds its
/// branches.
fn remote_row(s: &State, name: &str, url: &str, k: &Kit, layer: &mut Vec<El>) -> El {
  let open = !s.refs_ui.collapsed.contains(name);
  let (n1, n2) = (name.to_string(), name.to_string());
  let item = sidebar::line(
    format!("remote-group:{name}"),
    0,
    Some(open),
    Some(style::glyph(&icons::REMOTE, style::faint()))
  )
  .help(url.to_string())
  .on_press(move |s: &mut State| {
    if !s.refs_ui.collapsed.remove(&n1) {
      s.refs_ui.collapsed.insert(n1.clone());
    }
  })
  .on_secondary_press(move |s: &mut State, at: PointerPress, _: &mut Tx| {
    s.refs_ui.remote_menu = Some((n2.clone(), at))
  })
  .child(sidebar::name(name.to_string(), false));
  let point = s
    .refs_ui
    .remote_menu
    .as_ref()
    .filter(|(r, _)| r == name)
    .map(|(_, at)| *at);
  if point.is_none() {
    return item;
  }
  let n = || name.to_string();
  let (a, b, c, d) = (n(), n(), n(), url.to_string());
  let (e, f) = (n(), n());
  context_menu(format!("remote-menu:{name}"), item, point)
    .item(
      MenuItem::new(format!("Fetch {name}"))
        .key("menu:remote-fetch")
        .glyph(&crate::icons::FETCH)
        .on_select(move |s: &mut State| {
          s.close_menus();
          s.start_job(RemoteJob::Fetch {
            remote: Some(a.clone()),
            prune: s.refs_ui.fetch.prune
          });
        })
    )
    .item(
      MenuItem::new("Prune Deleted Branches")
        .key("menu:remote-prune")
        .glyph(&crate::icons::TRASH)
        .on_select(move |s: &mut State| {
          s.close_menus();
          s.start_job(RemoteJob::Prune { remote: f.clone() });
        })
    )
    .separator()
    .item(
      MenuItem::new("Edit URL…")
        .key("menu:remote-url")
        .glyph(&crate::icons::LINK)
        .on_select(move |s: &mut State| {
          s.close_menus();
          s.refs_ui.dialog = Some(RefDialog::EditUrl { remote: b.clone(), url: focused(&d) });
        })
    )
    .item(
      MenuItem::new("Rename…")
        .key("menu:remote-rename")
        .glyph(&crate::icons::RENAME)
        .on_select(move |s: &mut State| {
          s.close_menus();
          s.refs_ui.dialog = Some(RefDialog::RenameRemote { remote: c.clone(), name: focused(&c) });
        })
    )
    .item(
      MenuItem::new(format!("Remove {name}…"))
        .key("menu:remote-remove")
        .danger_glyph(&crate::icons::TRASH)
        .on_select(move |s: &mut State| {
          s.close_menus();
          s.confirm = Some(Confirm::Refs(RefConfirm::RemoveRemote(e.clone())));
        })
    )
    .on_close(|s: &mut State| s.close_menus())
    .build(k, layer)
}

/// A remote-tracking branch under its remote: a click jumps to it, a
/// double-click checks it out as a local branch.
fn remote_branch_row(full: &str, short: &str) -> El {
  let (jump, checkout) = (full.to_string(), full.to_string());
  sidebar::line(
    format!("remote:{full}"),
    1,
    None,
    Some(style::glyph(&icons::BRANCH, style::faint()))
  )
  .on_press_tx(move |s: &mut State, tx: &mut Tx| s.jump_to(&jump, tx))
  .on_double_press(move |s: &mut State| {
    s.checkout(gitux_git::Checkout::Remote(checkout.clone()));
  })
  .child(sidebar::name(short.to_string(), false))
}

/// The Remotes section: the heading with its add button, then each remote and,
/// unless folded, its branches.
pub fn remotes_section(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
  let filtering = sidebar::filter(s).is_some();
  let hits = s.remotes.iter().filter(|rb| sidebar::shows(s, rb)).count();
  if filtering && hits == 0 {
    return col().key("remotes");
  }
  let mut out =
    col()
      .key("remotes")
      .w_full()
      .child(remotes_heading(s, s.refs_info.remotes.len(), k, layer));
  if s.folded.contains("section:Remotes") && !filtering {
    return out;
  }
  let mut names: Vec<(&str, &str)> = s
    .refs_info
    .remotes
    .iter()
    .map(|r| (r.name.as_str(), r.url.as_str()))
    .collect();
  // Remote-tracking branches of a remote that is no longer configured still get
  // a group.
  for rb in &s.remotes {
    let (remote, _) = s.refs_info.split_remote_branch(rb);
    if !names.iter().any(|(n, _)| *n == remote) {
      names.push((remote, ""));
    }
  }
  for (name, url) in names {
    let inside = s
      .remotes
      .iter()
      .filter(|rb| s.refs_info.split_remote_branch(rb).0 == name && sidebar::shows(s, rb))
      .count();
    if filtering && inside == 0 {
      continue;
    }
    out = out.child(remote_row(s, name, url, k, layer));
    if s.refs_ui.collapsed.contains(name) && !filtering {
      continue;
    }
    for rb in &s.remotes {
      let (remote, short) = s.refs_info.split_remote_branch(rb);
      if remote == name && sidebar::shows(s, rb) {
        out = out.child(remote_branch_row(rb, short));
      }
    }
  }
  out
}

/// A menu item's action, boxed so items built for each remote share a type.
type Handler = Box<dyn Fn(&mut State)>;

/// A tag's row with its context menu.
pub fn tag_row(s: &State, tag: &str, k: &Kit, t: &tok::Theme, layer: &mut Vec<El>) -> El {
  let n = tag.to_string();
  let item = sidebar::ref_row_as(
    format!("tag:{tag}"),
    tag,
    tag,
    Some(&icons::TAG),
    0,
    false,
    t
  )
  .on_secondary_press(move |s: &mut State, at: PointerPress, _: &mut Tx| {
    s.refs_ui.tag_menu = Some((n.clone(), at))
  });
  let point = s
    .refs_ui
    .tag_menu
    .as_ref()
    .filter(|(x, _)| x == tag)
    .map(|(_, at)| *at);
  if point.is_none() {
    return item;
  }
  let remotes: Vec<String> = s.refs_info.remotes.iter().map(|r| r.name.clone()).collect();
  let push_one = |remote: &str| {
    let (r, tg) = (remote.to_string(), tag.to_string());
    move |s: &mut State| {
      s.close_menus();
      s.start_job(RemoteJob::PushTag { remote: r.clone(), tag: tg.clone() });
    }
  };
  let delete_one = |remote: &str| {
    let (r, tg) = (remote.to_string(), tag.to_string());
    move |s: &mut State| {
      s.close_menus();
      s.confirm = Some(Confirm::Refs(RefConfirm::DeleteRemoteTag {
        remote: r.clone(),
        tag: tg.clone()
      }));
    }
  };
  let mut menu = context_menu(format!("tag-menu:{tag}"), item, point);
  match remotes.as_slice() {
    [] => {}
    [only] => {
      menu = menu
        .item(
          MenuItem::new(format!("Push {tag} to {only}"))
            .key("menu:tag-push")
            .glyph(&crate::icons::PUSH)
            .on_select(push_one(only))
        )
        .item(
          MenuItem::new(format!("Delete {tag} on {only}…"))
            .key("menu:tag-delete-remote")
            .danger_glyph(&crate::icons::TRASH)
            .on_select(delete_one(only))
        );
    }
    many => {
      let sub = |key: &str, f: &dyn Fn(&str) -> Handler| {
        many
          .iter()
          .map(|r| {
            let f = f(r);
            MenuEntry::item(
              MenuItem::new(r.clone())
                .key(format!("{key}:{r}"))
                .on_select(move |s: &mut State| f(s))
            )
          })
          .collect::<Vec<_>>()
      };
      let pushes = sub("menu:tag-push", &|r| Box::new(push_one(r)));
      let deletes = sub("menu:tag-delete-remote", &|r| Box::new(delete_one(r)));
      let open = |name: &str| s.refs_ui.sub.as_deref() == Some(name);
      menu = menu
        .item(
          MenuItem::new(format!("Push {tag} to"))
            .key("menu:tag-push")
            .glyph(&crate::icons::PUSH)
            .submenu(pushes, open("tag-push"))
            .on_submenu(|s: &mut State, o| s.refs_ui.sub = o.then(|| "tag-push".into()))
        )
        .item(
          MenuItem::new(format!("Delete {tag} on Remote"))
            .key("menu:tag-delete-remote")
            .danger_glyph(&crate::icons::TRASH)
            .submenu(deletes, open("tag-delete-remote"))
            .on_submenu(|s: &mut State, o| s.refs_ui.sub = o.then(|| "tag-delete-remote".into()))
        );
    }
  }
  let (a, b) = (tag.to_string(), tag.to_string());
  menu
    .item(
      MenuItem::new(format!("Delete {tag} Locally…"))
        .key("menu:tag-delete")
        .danger_glyph(&crate::icons::TRASH)
        .on_select(move |s: &mut State| {
          s.close_menus();
          s.confirm = Some(Confirm::Refs(RefConfirm::DeleteTag(a.clone())));
        })
    )
    .separator()
    .item(
      MenuItem::new("Copy Tag Name")
        .key("menu:tag-copy")
        .glyph(&crate::icons::COPY)
        .on_select_tx(move |s: &mut State, tx: &mut Tx| {
          s.close_menus();
          tx.copy(b.clone());
        })
    )
    .on_close(|s: &mut State| s.close_menus())
    .build(k, layer)
}

/// A labelled field in a dialog or popover: the label above a boxed single-line
/// input.
fn field(label: &str, input: El) -> El {
  col()
    .w_full()
    .gap(6.0)
    .child(style::label(label))
    // A sunken well on the raised surface, as in the dialogs.
    .child(
      row()
        .w_full()
        .h(ROW_H + 4.0)
        .px(8.0)
        .items_center()
        .radius(style::CONTROL_R)
        .fill(style::bg())
        .border(1.0, style::edge())
        .child(input.grow(1.0))
    )
}

/// The open [`RefDialog`], if any.
pub fn dialog(s: &State, k: &Kit, layer: &mut Vec<El>) {
  let Some(d) = &s.refs_ui.dialog else { return };
  let icon = match d {
    RefDialog::AddRemote { .. } => &icons::REMOTE,
    RefDialog::EditUrl { .. } => &icons::LINK,
    RefDialog::RenameRemote { .. } => &icons::RENAME,
    RefDialog::NewBranch { .. } | RefDialog::PushNewBranch { .. } => &icons::BRANCH
  };
  let mut body = col().key("ref-dialog-body").w_full().gap(12.0);
  for (i, (label, placeholder, edit)) in d.fields().into_iter().enumerate() {
    let input = text_input(edit, style::BODY)
      .key(format!("ref-dialog-field:{i}"))
      .label(label)
      .placeholder(placeholder, style::faint())
      .color(style::text())
      .on_edit(move |s: &mut State| s.refs_ui.dialog_field(i))
      .on_submit(|s: &mut State, _| s.submit_dialog());
    body = body.child(crate::modal::field(label, input));
  }
  if let RefDialog::NewBranch { checkout, .. } = d {
    body = body.child(
      Checkbox::new(*checkout)
        .label("Check out the new branch")
        .on_toggle(|s: &mut State| {
          if let Some(RefDialog::NewBranch { checkout, .. }) = &mut s.refs_ui.dialog {
            *checkout = !*checkout;
          }
        })
        .build(k)
        .key("ref-dialog-checkout")
    );
  }
  use crate::modal::{Modal, Tone, button};
  Modal::new("ref-dialog", d.title(), icon, |s| s.refs_ui.dialog = None)
    .width(400.0)
    .child(body)
    .action(
      button("ref-dialog-cancel", "Cancel", Tone::Plain)
        .on_press(|s: &mut State| s.refs_ui.dialog = None)
    )
    .action(
      button("ref-dialog-ok", d.button(), Tone::Primary)
        .on_press(|s: &mut State| s.submit_dialog())
    )
    .build(k, layer);
}

/// A row of choices, one checked: the remotes in the push and fetch popovers.
fn pick_row(key: String, label: &str, on: bool, f: impl Fn(&mut State) + 'static) -> El {
  let mark = sidebar::slot(
    on.then(|| rune::icon(&rune_kit::glyphs::CHECK_SMALL, ICON).color(style::accent()))
  );
  row()
    .key(key)
    .w_full()
    .h(ROW_H)
    .px(POP_ROW_PX)
    .gap(ICON_GAP)
    .items_center()
    .radius(style::ROW_R)
    .hover(style::menu_hover())
    .on_press(f)
    .child(mark)
    .child(text(label.to_string()).font(style::BODY).color(if on {
      style::text()
    } else {
      style::dim()
    }))
}

/// How far a popover's body sits in from its edges, and its rows' text in from
/// theirs: rows are rounded and inset like the lists', with the text on the
/// same line as the headings.
const POP_PAD: f32 = 6.0;
const POP_ROW_PX: f32 = GUTTER - POP_PAD;

fn section(label: &str) -> El {
  row()
    .w_full()
    .h(ROW_H)
    .px(POP_ROW_PX)
    .pt(4.0)
    .items_center()
    .child(style::label(label))
}

/// A popover's title: what it does, and a line saying to what.
fn popover_head(icon: &'static rune::Icon, title: &str, detail: String) -> El {
  col()
    .w_full()
    .px(GUTTER)
    .pt(12.0)
    .pb(6.0)
    .gap(2.0)
    .child(
      row()
        .gap(ICON_GAP)
        .items_center()
        .child(rune::icon(icon, ICON).color(style::text()))
        .child(
          text(title.to_string())
            .font(style::STRONG)
            .color(style::text())
        )
    )
    .child(
      text(detail)
        .font(style::SMALL)
        .color(style::dim())
        .truncate()
        .pl(ICON + ICON_GAP)
    )
}

/// A popover's body between its title and footer.
fn popover_body(key: &str) -> El {
  col().key(key.to_string()).w_full().px(POP_PAD).pb(8.0)
}

fn popover_actions(go_key: &str, go: &str, k: &Kit) -> El {
  row()
    .w_full()
    .px(GUTTER)
    .py(10.0)
    .gap(8.0)
    .justify_end()
    .fill(style::panel())
    .child(
      Button::new("Cancel")
        .variant(ButtonVariant::Ghost)
        .on_press(|s: &mut State| s.refs_ui.popover = None)
        .build(k)
        .key("op-cancel")
    )
    .child(
      Button::new(go)
        .variant(ButtonVariant::Submit)
        .on_press(|s: &mut State| s.run_popover())
        .build(k)
        .key(go_key.to_string())
    )
}

fn check(key: &str, label: &str, on: bool, k: &Kit, f: fn(&mut State)) -> El {
  row()
    .w_full()
    .h(ROW_H + 2.0)
    .px(POP_ROW_PX)
    .items_center()
    .radius(style::ROW_R)
    .hover(style::menu_hover())
    .child(
      Checkbox::new(on)
        .label(label)
        .on_toggle(f)
        .build(k)
        .key(key.to_string())
    )
}

fn fetch_body(s: &State, k: &Kit) -> El {
  let f = &s.refs_ui.fetch;
  let what = if f.all {
    "Every remote".to_string()
  } else {
    f.remote
      .clone()
      .map_or_else(|| "Pick a remote".into(), |r| format!("From {r}"))
  };
  let mut body =
    popover_body("fetch-options").child(check("fetch-all", "Fetch all remotes", f.all, k, |s| {
      s.refs_ui.fetch.all = !s.refs_ui.fetch.all;
    }));
  if !f.all {
    body = body.child(section("Remote"));
    for r in &s.refs_info.remotes {
      let name = r.name.clone();
      body = body.child(pick_row(
        format!("fetch-remote:{}", r.name),
        &r.name,
        f.remote.as_deref() == Some(r.name.as_str()),
        move |s| {
          s.refs_ui.fetch.remote = Some(name.clone());
        }
      ));
    }
  }
  let body = body.child(check(
    "fetch-prune",
    "Prune deleted remote branches",
    f.prune,
    k,
    |s| s.refs_ui.fetch.prune = !s.refs_ui.fetch.prune
  ));
  col()
    .w_full()
    .child(popover_head(&icons::FETCH, "Fetch", what))
    .child(body)
    .child(popover_actions("fetch-go", "Fetch", k))
}

fn pull_body(s: &State, k: &Kit) -> El {
  let p = s.refs_ui.pull;
  let from = match s.head.as_ref().and_then(|h| s.refs_info.tracking.get(h)) {
    Some(t) => format!(
      "{} from {}",
      s.head.as_deref().unwrap_or_default(),
      t.upstream
    ),
    None => "The current branch has no upstream".into()
  };
  let mode = SegmentedControl::new(&["Merge", "Rebase"], Some(usize::from(p.rebase)))
    .label("Integrate by")
    .on_pick(|s: &mut State, i, _| s.refs_ui.pull.rebase = i == 1)
    .build(k)
    .key("pull-mode");
  let body = popover_body("pull-options")
    .child(section("Integrate by"))
    .child(row().w_full().px(POP_ROW_PX).py(4.0).child(mode))
    .child(check(
      "pull-autostash",
      "Stash and reapply local changes",
      p.autostash,
      k,
      |s| s.refs_ui.pull.autostash = !s.refs_ui.pull.autostash
    ));
  col()
    .w_full()
    .child(popover_head(&icons::PULL, "Pull", from))
    .child(body)
    .child(popover_actions("pull-go", "Pull", k))
}

fn push_body(s: &State, k: &Kit) -> El {
  let p = &s.refs_ui.push;
  let mut body = popover_body("push-options").child(section("Remote"));
  if s.refs_info.remotes.is_empty() {
    body = body.child(
      row()
        .h(ROW_H)
        .px(POP_ROW_PX)
        .items_center()
        .child(text("No remotes").font(style::BODY).color(style::faint()))
    );
  }
  for r in &s.refs_info.remotes {
    let name = r.name.clone();
    body = body.child(pick_row(
      format!("push-remote:{}", r.name),
      &r.name,
      p.remote.as_deref() == Some(r.name.as_str()),
      move |s| {
        s.refs_ui.push.remote = Some(name.clone());
      }
    ));
  }
  let head = s.head.clone().unwrap_or_else(|| "HEAD".into());
  let input = text_input(&p.target, style::MONO)
    .key("push-target")
    .label("Remote branch")
    .color(style::text())
    .on_edit(|s: &mut State| &mut s.refs_ui.push.target)
    .on_submit(|s: &mut State, _| s.run_popover());
  let to = format!(
    "{head} to {}/{}",
    p.remote.as_deref().unwrap_or("?"),
    p.target.text.trim()
  );
  let body = body
    .child(
      col()
        .w_full()
        .px(POP_ROW_PX)
        .pt(8.0)
        .pb(4.0)
        .child(field("Remote branch", input))
    )
    .child(check("push-tags", "Push all tags", p.tags, k, |s| {
      s.refs_ui.push.tags = !s.refs_ui.push.tags
    }))
    .child(check(
      "push-force",
      "Force with lease",
      p.force_with_lease,
      k,
      |s| {
        s.refs_ui.push.force_with_lease = !s.refs_ui.push.force_with_lease;
      }
    ));
  col()
    .w_full()
    .child(popover_head(&icons::PUSH, "Push", to))
    .child(body)
    .child(popover_actions(
      "push-go",
      if p.force_with_lease {
        "Force Push…"
      } else {
        "Push"
      },
      k
    ))
}

/// The popover a toolbar button opens.
pub fn popover_for(op: RemoteOp) -> OpPopover {
  match op {
    RemoteOp::Fetch => OpPopover::Fetch,
    RemoteOp::Pull => OpPopover::Pull,
    RemoteOp::Push => OpPopover::Push
  }
}

/// A count beside a toolbar button, as Fork shows commits to pull or push.
/// A toolbar fetch, pull or push button: a click opens its options popover.
/// Pull and push carry the current branch's behind and ahead counts.
pub fn op_trigger(s: &State, op: RemoteOp, button: El, k: &Kit, layer: &mut Vec<El>) -> El {
  let which = popover_for(op);
  let trigger = button;
  let open = s.refs_ui.popover == Some(which);
  let mut pop = Popover::new(format!("op-popover:{which:?}"))
    .trigger(trigger)
    .open(open)
    .width(280.0)
    .padding(0.0)
    .arrow(false)
    .surface_fill(style::surface())
    .on_close(|s: &mut State| s.refs_ui.popover = None);
  if open {
    pop = pop.child(match which {
      OpPopover::Fetch => fetch_body(s, k),
      OpPopover::Pull => pull_body(s, k),
      OpPopover::Push => push_body(s, k)
    });
  }
  pop.build(k, layer)
}

/// The commits `op` would move for the current branch: behind for Pull, ahead
/// for Push.
pub fn op_count(s: &State, op: RemoteOp) -> Option<usize> {
  let (ahead, behind) = s.head_tracking();
  match op {
    RemoteOp::Pull if behind > 0 => Some(behind),
    RemoteOp::Push if ahead > 0 => Some(ahead),
    _ => None
  }
}

/// What the toolbar says while a remote command runs.
pub fn progress(s: &State) -> Option<String> {
  let (op, _) = s.op.as_ref()?;
  Some(
    s.refs_ui
      .job_label
      .clone()
      .unwrap_or_else(|| op.progress().to_string())
  )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
  use std::path::PathBuf;
  use std::process::Command;
  use std::time::{Duration, Instant};

  use rune::{Env, KeyEvent, Runtime};

  use super::*;
  use crate::view;

  /// A repository with one commit on `main`, pushed to a bare `origin` with an
  /// upstream; removed on drop.
  struct Scratch {
    dir: PathBuf,
    bare: PathBuf
  }

  impl Scratch {
    fn new(name: &str) -> Self {
      let base = std::env::temp_dir().join(format!("gitux-ui-refs-{name}-{}", std::process::id()));
      std::fs::remove_dir_all(&base).ok();
      let s = Scratch {
        dir: base.join("work"),
        bare: base.join("origin.git")
      };
      std::fs::create_dir_all(&s.dir).unwrap();
      s.git(&["init", "-q", "-b", "main"]);
      for (k, v) in [
        ("user.name", "Tester"),
        ("user.email", "t@example.com"),
        ("commit.gpgsign", "false")
      ] {
        s.git(&["config", k, v]);
      }
      s.git(&[
        "init",
        "-q",
        "--bare",
        "-b",
        "main",
        s.bare.to_str().unwrap()
      ]);
      s.git(&["remote", "add", "origin", s.bare.to_str().unwrap()]);
      s.commit("first");
      s.git(&["push", "-q", "-u", "origin", "main"]);
      s
    }

    fn git(&self, args: &[&str]) -> String {
      let out = Command::new("git")
        .args(args)
        .current_dir(&self.dir)
        .output()
        .unwrap();
      assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
      );
      String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    fn commit(&self, msg: &str) {
      self.git(&["commit", "-q", "--allow-empty", "-m", msg]);
    }

    /// `rev` in the bare origin, or `None`.
    fn origin(&self, rev: &str) -> Option<String> {
      let out = Command::new("git")
        .arg("--git-dir")
        .arg(&self.bare)
        .args(["rev-parse", "--verify", "-q", rev])
        .output()
        .unwrap();
      out
        .status
        .success()
        .then(|| String::from_utf8(out.stdout).unwrap().trim().to_string())
    }

    fn runtime(&self) -> Runtime<State> {
      let env = Env { system_dark: true, scale: 2.0 };
      let mut rt = Runtime::new(State::load(self.dir.clone()), view, (1100.0, 700.0), env);
      rt.frame(0.0);
      rt
    }
  }

  impl Drop for Scratch {
    fn drop(&mut self) {
      if let Some(base) = self.dir.parent() {
        std::fs::remove_dir_all(base).ok();
      }
    }
  }

  fn settle(rt: &mut Runtime<State>) {
    for _ in 0..30 {
      rt.frame(1.0 / 60.0);
    }
  }

  fn press(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is on screen"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
  }

  fn right_click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is on screen"));
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    settle(rt);
  }

  fn type_text(rt: &mut Runtime<State>, text: &str) {
    rt.key(KeyEvent::from(Key::Text(text.into())));
    settle(rt);
  }

  /// Waits for the background remote command to finish.
  fn wait_for_job(rt: &mut Runtime<State>) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while rt.state.op.is_some() {
      assert!(
        Instant::now() < deadline,
        "the remote command never finished"
      );
      rt.update(|s, _| {
        s.poll();
      });
      std::thread::sleep(Duration::from_millis(20));
    }
    settle(rt);
  }

  fn finish_job(rt: &mut Runtime<State>) {
    wait_for_job(rt);
    assert_eq!(rt.state.notice, None);
  }

  #[test]
  fn repository_mailboxes_are_ordered_and_independent() {
    use std::sync::mpsc;
    let slow_repo = Scratch::new("mailbox-slow");
    let fast_repo = Scratch::new("mailbox-fast");
    let slow = crate::git_actor::GitActor::open(&slow_repo.dir).unwrap();
    let fast = crate::git_actor::GitActor::open(&fast_repo.dir).unwrap();
    let (release, gate) = mpsc::channel();
    let (started, waiting) = mpsc::channel();
    slow
      .enqueue(move |_| {
        started.send(()).unwrap();
        gate.recv_timeout(Duration::from_secs(10)).unwrap();
      })
      .unwrap();
    waiting.recv_timeout(Duration::from_secs(5)).unwrap();

    slow
      .enqueue(|root| {
        gitux_git::Repo::discover(root)
          .unwrap()
          .create_branch("queued", false)
          .unwrap();
      })
      .unwrap();
    let (completed, result) = mpsc::channel();
    fast
      .enqueue(move |root| {
        completed
          .send(
            gitux_git::Repo::discover(root)
              .unwrap()
              .create_branch("independent", false)
          )
          .unwrap();
      })
      .unwrap();
    let fast_result = result.recv_timeout(Duration::from_secs(5));
    release.send(()).unwrap();

    fast_result.unwrap().unwrap();
    let branches = slow.transaction(gitux_git::Repo::branches).unwrap();
    assert!(branches.iter().any(|branch| branch.name == "queued"));
    assert!(!branches.iter().any(|branch| branch.name == "independent"));
  }

  fn poll_until(rt: &mut Runtime<State>, done: impl Fn(&State) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done(&rt.state) {
      assert!(Instant::now() < deadline, "Git reply never arrived");
      rt.update(|s, _| {
        s.poll();
      });
      std::thread::sleep(Duration::from_millis(10));
    }
  }

  #[test]
  fn selecting_history_does_not_wait_for_git_and_discards_old_reads() {
    let repo = Scratch::new("nonblocking-selection");
    repo.commit("second");
    let mut rt = repo.runtime();
    let catalog = rt
      .state
      .repo
      .as_ref()
      .unwrap()
      .transaction(Snapshot::read)
      .unwrap();
    let (release, gate) = std::sync::mpsc::channel();
    rt.state
      .repo
      .as_ref()
      .unwrap()
      .enqueue(move |_| {
        gate.recv_timeout(Duration::from_secs(5)).unwrap();
      })
      .unwrap();

    rt.update(|s, _| {
      s.waker = Some(std::sync::Arc::new(|| {}));
      s.select(0);
      s.apply(catalog);
      s.select(1);
    });
    assert_eq!(rt.state.selected, Some(1));
    assert!(rt.state.detail.is_none());
    // A synchronous selection would wait until the worker timed out.
    release.send(()).unwrap();
    poll_until(&mut rt, |s| s.detail.is_some());
    assert_eq!(
      rt.state
        .detail
        .as_ref()
        .unwrap()
        .as_ref()
        .unwrap()
        .message
        .trim(),
      "first"
    );
  }

  #[test]
  fn a_commit_queued_behind_checkout_keeps_the_draft_and_changes() {
    let repo = Scratch::new("commit-branch-guard");
    repo.git(&["switch", "-qc", "review"]);
    std::fs::write(repo.dir.join("review.txt"), "review").unwrap();
    repo.git(&["add", "review.txt"]);
    repo.git(&["commit", "-qm", "review head"]);
    let review = repo.git(&["rev-parse", "HEAD"]);
    repo.git(&["switch", "-q", "main"]);
    let main = repo.git(&["rev-parse", "HEAD"]);
    std::fs::write(repo.dir.join("local.txt"), "for main").unwrap();
    repo.git(&["add", "local.txt"]);
    let mut rt = repo.runtime();
    let (release, gate) = std::sync::mpsc::channel();
    rt.state
      .repo
      .as_ref()
      .unwrap()
      .enqueue(move |root| {
        gate.recv_timeout(Duration::from_secs(5)).unwrap();
        gitux_git::Repo::discover(root)
          .unwrap()
          .checkout("review")
          .unwrap();
      })
      .unwrap();

    rt.update(|s, _| {
      s.waker = Some(std::sync::Arc::new(|| {}));
      s.set_message("Commit this to main");
      s.commit();
    });
    assert!(rt.state.committing);
    release.send(()).unwrap();
    poll_until(&mut rt, |s| {
      !s.committing && s.head.as_deref() == Some("review")
    });
    assert_eq!(repo.git(&["rev-parse", "review"]), review);
    assert_eq!(repo.git(&["rev-parse", "main"]), main);
    assert_eq!(repo.git(&["diff", "--cached", "--name-only"]), "local.txt");
    assert_eq!(rt.state.message_text(), "Commit this to main");
    assert!(
      rt.state
        .notice
        .as_deref()
        .unwrap_or_default()
        .contains("HEAD changed")
    );
  }

  #[test]
  fn reopening_a_worktree_waits_for_its_existing_mailbox_without_blocking() {
    let repo = Scratch::new("reopen-mailbox");
    let mut rt = repo.runtime();
    rt.state.adopt_current_tab();
    let (release, gate) = std::sync::mpsc::channel();
    rt.state
      .repo
      .as_ref()
      .unwrap()
      .enqueue(move |_| {
        gate.recv_timeout(Duration::from_secs(5)).unwrap();
      })
      .unwrap();

    #[cfg(unix)]
    let path = {
      let alias = repo.dir.with_file_name("worktree-alias");
      std::os::unix::fs::symlink(&repo.dir, &alias).unwrap();
      alias
    };
    #[cfg(not(unix))]
    let path = repo.dir.clone();

    rt.update(|s, _| {
      s.waker = Some(std::sync::Arc::new(|| {}));
      s.settings.advanced.watch = false;
      s.settings.git.fetch_on_open = false;
      s.run(|r| r.create_branch("queued-before-close", false));
      s.close_tab(0);
      s.open_repo(&path);
      // Trying the canonical path also finds the already-open tab.
      s.open_repo(&repo.dir);
    });
    assert_eq!(rt.state.tabs.len(), 1);
    assert_eq!(rt.state.snapshot_revision, 0);
    let (sent, answer) = std::sync::mpsc::channel();
    rt.state
      .repo
      .as_ref()
      .unwrap()
      .enqueue(move |root| {
        let found = gitux_git::Repo::discover(root)
          .unwrap()
          .branches()
          .unwrap()
          .iter()
          .any(|b| b.name == "queued-before-close");
        sent.send(found).unwrap();
      })
      .unwrap();
    release.send(()).unwrap();
    assert!(answer.recv_timeout(Duration::from_secs(5)).unwrap());
    poll_until(&mut rt, |s| {
      s.branches.iter().any(|b| b.name == "queued-before-close")
    });
  }

  #[test]
  fn rejected_push_recovers_against_its_actual_destination() {
    let repo = Scratch::new("push-recovery");
    // Advance a custom destination, leaving the branch's configured upstream
    // alone.
    repo.git(&["switch", "-qc", "their-work"]);
    repo.commit("theirs");
    let theirs = repo.git(&["rev-parse", "HEAD"]);
    repo.git(&["push", "-q", "origin", "HEAD:review"]);
    repo.git(&["switch", "-q", "main"]);
    let upstream = repo.git(&["rev-parse", "origin/main"]);
    repo.commit("ours");
    repo.git(&["config", "pull.ff", "only"]);
    let mut rt = repo.runtime();
    rt.update(|s, _| s.refs_ui.pull.rebase = true);
    press(&mut rt, "op:push");
    rt.update(|s, _| s.refs_ui.push.target = TextEdit::new("review"));
    settle(&mut rt);
    press(&mut rt, "push-go");
    wait_for_job(&mut rt);

    assert!(rt.find("notice-recover:Pull").is_some());
    press(&mut rt, "notice-recover:ForcePush");
    wait_for_job(&mut rt);
    assert!(matches!(
      rt.state.confirm,
      Some(Confirm::Refs(RefConfirm::ForcePush { .. }))
    ));
    assert!(rt.state.op.is_none());
    press(&mut rt, "confirm-cancel");
    press(&mut rt, "notice-recover:PullAndPush");
    finish_job(&mut rt);

    assert_eq!(repo.git(&["log", "-1", "--format=%s"]), "ours");
    assert_eq!(repo.git(&["rev-parse", "HEAD^"]), theirs);
    assert_eq!(
      repo.origin("refs/heads/review"),
      Some(repo.git(&["rev-parse", "HEAD"]))
    );
    assert_eq!(repo.origin("refs/heads/main"), Some(upstream));
  }

  #[test]
  fn pull_and_push_refuses_split_fetch_and_push_repositories() {
    let repo = Scratch::new("split-recovery-endpoints");
    let push = repo.dir.with_file_name("push.git");
    repo.git(&[
      "clone",
      "-q",
      "--bare",
      repo.bare.to_str().unwrap(),
      push.to_str().unwrap()
    ]);
    repo.git(&["remote", "add", "publish", push.to_str().unwrap()]);
    repo.git(&["switch", "-qc", "their-work"]);
    repo.commit("push repository tip");
    let theirs = repo.git(&["rev-parse", "HEAD"]);
    repo.git(&["push", "-q", "publish", "HEAD:main"]);
    repo.commit("private fetch-only commit");
    repo.git(&["push", "-q", "origin", "HEAD:main"]);
    repo.git(&["switch", "-q", "main"]);
    repo.commit("ours");
    let ours = repo.git(&["rev-parse", "HEAD"]);
    repo.git(&[
      "remote",
      "set-url",
      "--push",
      "origin",
      push.to_str().unwrap()
    ]);
    let mut rt = repo.runtime();
    rt.update(|s, _| s.push_branch("main"));
    wait_for_job(&mut rt);
    press(&mut rt, "notice-recover:PullAndPush");
    wait_for_job(&mut rt);

    assert!(
      rt.state
        .notice
        .as_ref()
        .is_some_and(|text| text.contains("one shared fetch and push URL"))
    );
    assert_eq!(repo.git(&["rev-parse", "main"]), ours);
    assert_eq!(
      repo.git(&["--git-dir", push.to_str().unwrap(), "rev-parse", "main"]),
      theirs
    );
  }

  #[cfg(unix)]
  #[test]
  fn recovery_rechecks_head_after_waiting_for_fetch() {
    use std::os::unix::fs::PermissionsExt;
    let repo = Scratch::new("checkout-during-recovery-fetch");
    repo.git(&["switch", "-qc", "their-work"]);
    repo.commit("theirs");
    repo.git(&["push", "-q", "origin", "HEAD:main"]);
    repo.git(&["switch", "-q", "main"]);
    repo.commit("ours");
    repo.git(&["branch", "other"]);
    let ours = repo.git(&["rev-parse", "HEAD"]);
    let mut rt = repo.runtime();
    rt.update(|s, _| s.push_branch("main"));
    wait_for_job(&mut rt);

    let dir = repo.dir.parent().unwrap();
    let upload = dir.join("upload");
    std::fs::write(
      &upload,
      r#"#!/bin/sh
dir=$(dirname "$0")
touch "$dir/fetch-started"
while test -d "$dir" && ! test -f "$dir/release-fetch"; do
  sleep 0.02
done
exec git-upload-pack "$@"
"#
    )
    .unwrap();
    std::fs::set_permissions(&upload, std::fs::Permissions::from_mode(0o755)).unwrap();
    repo.git(&[
      "config",
      "remote.origin.uploadpack",
      upload.to_str().unwrap()
    ]);
    press(&mut rt, "notice-recover:PullAndPush");

    let deadline = Instant::now() + Duration::from_secs(10);
    while !dir.join("fetch-started").exists() {
      assert!(Instant::now() < deadline, "recovery fetch never started");
      std::thread::sleep(Duration::from_millis(20));
    }
    rt.update(|s, _| s.pick_branch("other"));
    assert_eq!(repo.git(&["branch", "--show-current"]), "main");

    // An external Git process can still switch branches during the fetch.
    repo.git(&["switch", "-q", "other"]);
    std::fs::write(dir.join("release-fetch"), "").unwrap();
    wait_for_job(&mut rt);
    assert_eq!(
      rt.state.notice.as_deref(),
      Some("Check out main and try again.")
    );
    assert_eq!(repo.git(&["rev-parse", "main"]), ours);
    assert_eq!(repo.git(&["rev-parse", "other"]), ours);
    assert!(
      repo
        .git(&["for-each-ref", "refs/gitux/recovery"])
        .is_empty()
    );
  }

  #[test]
  fn stale_lease_uses_the_fetched_tip_with_a_custom_refspec() {
    let repo = Scratch::new("stale-recovery");
    repo.commit("theirs");
    repo.git(&["push", "-q", "origin", "main"]);
    let theirs = repo.git(&["rev-parse", "HEAD"]);
    repo.git(&["reset", "-q", "--hard", "HEAD^"]);
    repo.commit("ours");
    let ours = repo.git(&["rev-parse", "HEAD"]);
    // Git's implicit lease finds the tracking ref through this refspec.
    repo.git(&[
      "config",
      "remote.origin.fetch",
      "+refs/heads/*:refs/remotes/custom/*"
    ]);
    repo.git(&["update-ref", "-d", "refs/remotes/origin/main"]);
    repo.git(&["update-ref", "refs/remotes/custom/main", "HEAD^"]);
    let mut rt = repo.runtime();
    rt.update(|s, _| {
      s.start_job(RemoteJob::Push {
        remote: "origin".into(),
        branch: "main".into(),
        target: "main".into(),
        set_upstream: false,
        tags: false,
        force_with_lease: true,
        lease_expected: None
      })
    });
    wait_for_job(&mut rt);

    assert!(
      rt.state
        .notice
        .as_ref()
        .is_some_and(|text| text.contains("stale info")),
      "{:?}",
      rt.state.notice
    );
    press(&mut rt, "notice-recover:FetchAndRetry");
    wait_for_job(&mut rt);
    assert_eq!(repo.git(&["rev-parse", "custom/main"]), theirs);
    assert_eq!(
      repo.origin("refs/heads/main").as_deref(),
      Some(theirs.as_str())
    );
    assert!(matches!(
      rt.state.confirm,
      Some(Confirm::Refs(RefConfirm::ForcePush { .. }))
    ));
    // A new push updates the tracking ref after confirmation opened.
    repo.git(&["switch", "-qc", "their-work", "custom/main"]);
    repo.commit("theirs again");
    repo.git(&["push", "-q", "origin", "HEAD:main"]);
    let newer = repo.git(&["rev-parse", "HEAD"]);
    repo.git(&["switch", "-q", "main"]);
    press(&mut rt, "confirm-ok");
    wait_for_job(&mut rt);
    assert_eq!(
      repo.origin("refs/heads/main").as_deref(),
      Some(newer.as_str())
    );
    press(&mut rt, "notice-recover:FetchAndRetry");
    wait_for_job(&mut rt);
    press(&mut rt, "confirm-ok");
    finish_job(&mut rt);
    assert_eq!(repo.origin("refs/heads/main"), Some(ours));
  }

  #[test]
  fn a_diverged_pull_can_merge_then_open_or_abort_the_conflict() {
    let repo = Scratch::new("pull-conflict-recovery");
    let file = repo.dir.join("file.txt");
    std::fs::write(&file, "base\n").unwrap();
    repo.git(&["add", "file.txt"]);
    repo.git(&["commit", "-qm", "base"]);
    repo.git(&["switch", "-qc", "their-work"]);
    std::fs::write(&file, "theirs\n").unwrap();
    repo.git(&["commit", "-qam", "theirs"]);
    repo.git(&["push", "-q", "origin", "HEAD:main"]);
    repo.git(&["switch", "-q", "main"]);
    std::fs::write(&file, "ours\n").unwrap();
    repo.git(&["commit", "-qam", "ours"]);
    repo.git(&["config", "merge.ff", "only"]);
    let mut rt = repo.runtime();
    press(&mut rt, "op:pull");
    press(&mut rt, "pull-go");
    wait_for_job(&mut rt);

    assert!(
      rt.find("notice-recover:PullRebase").is_some(),
      "{:?}",
      rt.state.notice
    );
    press(&mut rt, "notice-recover:PullMerge");
    wait_for_job(&mut rt);
    assert!(
      rt.find("notice-recover:OpenConflicts").is_some(),
      "{:?}",
      rt.state.notice
    );
    press(&mut rt, "notice-recover:OpenConflicts");
    assert_eq!(rt.state.page, crate::Page::Changes);
    assert!(rt.state.in_progress.merge.is_some());

    press(&mut rt, "notice-recover:Abort");
    press(&mut rt, "confirm-ok");
    assert!(rt.state.in_progress.op.is_none());
    assert_eq!(std::fs::read_to_string(file).unwrap(), "ours\n");
  }

  #[test]
  fn a_protected_push_can_create_a_new_remote_branch() {
    let repo = Scratch::new("protected-push-recovery");
    let hook = repo.bare.join("hooks/update");
    std::fs::write(
      &hook,
      r#"#!/bin/sh
if test "$1" = refs/heads/main; then
  echo 'protected branch' >&2
  exit 1
fi
"#
    )
    .unwrap();
    #[cfg(unix)]
    {
      use std::os::unix::fs::PermissionsExt;
      std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let old = repo.origin("refs/heads/main");
    repo.git(&["branch", "existing"]);
    repo.git(&["push", "-q", "origin", "existing"]);
    repo.commit("ours");
    let mut rt = repo.runtime();
    rt.update(|s, _| s.push_branch("main"));
    wait_for_job(&mut rt);
    press(&mut rt, "notice-recover:PushNewBranch");
    type_text(&mut rt, "review/ours");
    press(&mut rt, "ref-dialog-ok");
    wait_for_job(&mut rt);
    assert_eq!(
      rt.state.notice.as_deref(),
      Some("Pushed review/ours to origin.")
    );
    assert_eq!(repo.origin("refs/heads/main"), old);
    assert_eq!(
      repo.origin("refs/heads/review/ours"),
      Some(repo.git(&["rev-parse", "main"]))
    );
    assert_eq!(
      repo.git(&["rev-parse", "--abbrev-ref", "@{upstream}"]),
      "origin/main"
    );

    rt.update(|s, _| s.open_push_new_branch("origin".into(), "main".into(), "main".into()));
    settle(&mut rt);
    type_text(&mut rt, "existing");
    press(&mut rt, "ref-dialog-ok");
    wait_for_job(&mut rt);
    assert!(
      rt.state
        .notice
        .as_ref()
        .is_some_and(|text| text.contains("stale info"))
    );
    assert_eq!(repo.origin("refs/heads/existing"), old);
  }

  #[test]
  fn review_links_use_the_push_remote_and_original_destination() {
    let repo = Scratch::new("review-links");
    let mut rt = repo.runtime();
    for (url, expected) in [
      ("git@github.com:acme/repo.git", "https://github.com/acme/repo/compare/release%2Fnext...review%2Fours?expand=1"),
      ("git@gitlab.com:acme/group/repo.git", "https://gitlab.com/acme/group/repo/-/merge_requests/new?merge_request%5Bsource_branch%5D=review%2Fours&merge_request%5Btarget_branch%5D=release%2Fnext")
    ] {
      repo.git(&["remote", "set-url", "--push", "origin", url]);
      rt.update(|s, _| s.show_review_offer("origin", "release/next", "review/ours"));
      settle(&mut rt);
      press(&mut rt, "notice-review");
      assert_eq!(rt.state.forge.opened.last().map(String::as_str), Some(expected));
    }
  }

  #[test]
  fn pulling_without_an_upstream_can_publish_and_track_the_branch() {
    let repo = Scratch::new("upstream-recovery");
    repo.git(&["switch", "-qc", "topic"]);
    let mut rt = repo.runtime();
    press(&mut rt, "op:pull");
    press(&mut rt, "pull-go");
    wait_for_job(&mut rt);
    press(&mut rt, "notice-recover:SetUpstream");
    finish_job(&mut rt);
    assert_eq!(
      repo.git(&["rev-parse", "--abbrev-ref", "@{upstream}"]),
      "origin/topic"
    );
  }

  #[test]
  fn discard_checkout_refuses_a_tag_that_replaced_the_branch() {
    let repo = Scratch::new("checkout-branch-deleted");
    let file = repo.dir.join("file.txt");
    std::fs::write(&file, "base").unwrap();
    repo.git(&["add", "file.txt"]);
    repo.git(&["commit", "-qm", "base"]);
    repo.git(&["switch", "-qc", "other"]);
    std::fs::write(&file, "other").unwrap();
    repo.git(&["commit", "-qam", "other"]);
    repo.git(&["switch", "-q", "main"]);
    std::fs::write(&file, "keep my edits").unwrap();
    let mut rt = repo.runtime();
    rt.update(|s, _| s.pick_branch("other"));
    settle(&mut rt);
    press(&mut rt, "notice-recover:DiscardAndCheckout");
    repo.git(&["tag", "other", "other"]);
    repo.git(&["branch", "-D", "other"]);
    press(&mut rt, "confirm-ok");

    assert_eq!(
      rt.state.notice.as_deref(),
      Some("Branch other no longer exists.")
    );
    assert_eq!(repo.git(&["branch", "--show-current"]), "main");
    assert_eq!(std::fs::read_to_string(file).unwrap(), "keep my edits");
  }

  #[test]
  fn blocked_checkout_can_stash_or_discard_then_retry() {
    for discard in [false, true] {
      let repo = Scratch::new(if discard {
        "checkout-discard"
      } else {
        "checkout-stash"
      });
      repo.git(&["switch", "-qc", "other"]);
      std::fs::write(repo.dir.join("file.txt"), "other").unwrap();
      repo.git(&["add", "file.txt"]);
      repo.git(&["commit", "-qm", "file"]);
      repo.git(&["switch", "-q", "main"]);
      std::fs::write(repo.dir.join("file.txt"), "untracked").unwrap();
      let mut rt = repo.runtime();
      rt.update(|s, _| s.pick_branch("other"));
      settle(&mut rt);
      assert_eq!(rt.state.head.as_deref(), Some("main"));
      if discard {
        press(&mut rt, "notice-recover:DiscardAndCheckout");
        assert_eq!(
          std::fs::read_to_string(repo.dir.join("file.txt")).unwrap(),
          "untracked"
        );
        press(&mut rt, "confirm-ok");
        assert!(rt.state.stashes.is_empty());
      } else {
        press(&mut rt, "notice-recover:StashAndCheckout");
        assert_eq!(rt.state.stashes.len(), 1);
        assert_eq!(repo.git(&["show", "stash@{0}^3:file.txt"]), "untracked");
      }
      assert_eq!(rt.state.head.as_deref(), Some("other"));
      assert_eq!(
        std::fs::read_to_string(repo.dir.join("file.txt")).unwrap(),
        "other"
      );
    }
  }

  #[test]
  fn ahead_and_behind_show_on_the_branch_and_the_toolbar() {
    let repo = Scratch::new("counts");
    repo.commit("two");
    repo.commit("three");
    let mut rt = repo.runtime();
    assert_eq!(rt.state.head_tracking(), (2, 0));
    assert!(rt.find("tracking:main").is_some());
    assert!(rt.find("badge:push").is_some());
    assert!(rt.find("badge:pull").is_none(), "nothing to pull");

    // A plain click on push opens its options; Push sends the two commits.
    press(&mut rt, "op:push");
    assert_eq!(rt.state.refs_ui.popover, Some(OpPopover::Push));
    assert_eq!(rt.state.refs_ui.push.remote.as_deref(), Some("origin"));
    assert_eq!(rt.state.refs_ui.push.target.text, "main");
    press(&mut rt, "push-go");
    finish_job(&mut rt);
    assert_eq!(
      repo.origin("refs/heads/main"),
      Some(repo.git(&["rev-parse", "main"]))
    );
    assert_eq!(rt.state.head_tracking(), (0, 0));
    assert!(
      rt.find("tracking:main").is_none(),
      "level with its upstream"
    );
    assert!(rt.find("badge:push").is_none());
  }

  #[test]
  fn force_with_lease_asks_first_and_tags_go_along() {
    let repo = Scratch::new("force");
    repo.git(&[
      "commit",
      "-q",
      "--amend",
      "--allow-empty",
      "-m",
      "rewritten"
    ]);
    repo.git(&["tag", "v1"]);
    let mut rt = repo.runtime();
    assert_eq!(rt.state.head_tracking(), (1, 1));
    assert!(rt.find("badge:pull").is_some());

    press(&mut rt, "op:push");
    press(&mut rt, "push-tags");
    press(&mut rt, "push-force");
    press(&mut rt, "push-go");
    assert!(
      matches!(
        rt.state.confirm,
        Some(Confirm::Refs(RefConfirm::ForcePush { .. }))
      ),
      "a forced push asks first"
    );
    assert!(rt.state.op.is_none());
    press(&mut rt, "confirm-ok");
    finish_job(&mut rt);
    assert_eq!(
      repo.origin("refs/heads/main"),
      Some(repo.git(&["rev-parse", "main"]))
    );
    assert!(repo.origin("refs/tags/v1").is_some());
  }

  #[test]
  fn pull_rebases_with_autostash_and_fetch_prunes() {
    let repo = Scratch::new("pull");
    // Someone else pushes, and deletes a branch we've fetched.
    let other = repo.dir.with_file_name("other");
    let in_other = |args: &[&str]| {
      let ok = Command::new("git")
        .args(["-c", "user.name=O", "-c", "user.email=o@example.com"])
        .args(args)
        .current_dir(&other)
        .status()
        .unwrap();
      assert!(ok.success(), "{args:?}");
    };
    let cloned = Command::new("git")
      .args([
        "clone",
        "-q",
        repo.bare.to_str().unwrap(),
        other.to_str().unwrap()
      ])
      .status();
    assert!(cloned.unwrap().success());
    in_other(&["push", "-q", "origin", "main:doomed"]);
    repo.git(&["fetch", "-q"]);
    in_other(&["commit", "-q", "--allow-empty", "-m", "theirs"]);
    in_other(&["push", "-q", "origin", "main", ":doomed"]);
    repo.commit("ours");
    std::fs::write(repo.dir.join("dirty.txt"), "x").unwrap();
    repo.git(&["add", "dirty.txt"]);

    let mut rt = repo.runtime();
    assert!(rt.state.remotes.iter().any(|r| r == "origin/doomed"));
    press(&mut rt, "op:fetch");
    assert!(
      rt.state.refs_ui.fetch.all && rt.state.refs_ui.fetch.prune,
      "all remotes, pruned, by default"
    );
    press(&mut rt, "fetch-go");
    finish_job(&mut rt);
    assert!(
      !rt.state.remotes.iter().any(|r| r == "origin/doomed"),
      "pruned"
    );
    assert_eq!(rt.state.head_tracking(), (1, 1));

    press(&mut rt, "op:pull");
    rt.update(|s, _| s.refs_ui.pull.rebase = true);
    press(&mut rt, "pull-autostash");
    assert!(rt.state.refs_ui.pull.autostash);
    press(&mut rt, "pull-go");
    finish_job(&mut rt);
    assert_eq!(
      repo
        .git(&["log", "--format=%s"])
        .lines()
        .collect::<Vec<_>>(),
      ["ours", "theirs", "first"]
    );
    assert!(repo.dir.join("dirty.txt").exists());
    assert_eq!(rt.state.head_tracking(), (1, 0));
  }

  #[test]
  fn branch_menu_renames_deletes_and_sets_upstreams() {
    let repo = Scratch::new("branch");
    repo.git(&["branch", "topic"]);
    repo.git(&["switch", "-q", "topic"]);
    repo.commit("unmerged");
    repo.git(&["switch", "-q", "main"]);
    let mut rt = repo.runtime();

    // Rename inline.
    right_click(&mut rt, "branch:topic");
    press(&mut rt, "menu:rename");
    assert!(rt.find("rename-field").is_some());
    assert!(
      rt.find("branch:topic").is_none(),
      "the field replaces the row"
    );
    type_text(&mut rt, "feature");
    rt.key(KeyEvent::from(Key::Enter));
    settle(&mut rt);
    assert_eq!(rt.state.notice, None);
    assert!(rt.state.refs_ui.renaming.is_none());
    assert!(
      rt.state.branches.iter().any(|b| b.name == "feature"),
      "{:?}",
      rt.state.branches
    );

    // Escape cancels a rename.
    right_click(&mut rt, "branch:feature");
    press(&mut rt, "menu:rename");
    type_text(&mut rt, "zz");
    rt.key(KeyEvent::from(Key::Escape));
    settle(&mut rt);
    assert!(rt.state.refs_ui.renaming.is_none());

    // Push sets an upstream; then unset and set it again from the submenu.
    right_click(&mut rt, "branch:feature");
    press(&mut rt, "menu:push-branch");
    finish_job(&mut rt);
    assert_eq!(
      rt.state.refs_info.tracking["feature"].upstream,
      "origin/feature"
    );
    right_click(&mut rt, "branch:feature");
    rt.update(|s, _| s.refs_ui.sub = Some("upstream".into()));
    settle(&mut rt);
    press(&mut rt, "menu:unset-upstream");
    assert!(!rt.state.refs_info.tracking.contains_key("feature"));
    right_click(&mut rt, "branch:feature");
    rt.update(|s, _| s.refs_ui.sub = Some("upstream".into()));
    settle(&mut rt);
    press(&mut rt, "menu:upstream:origin/main");
    assert_eq!(
      rt.state.refs_info.tracking["feature"].upstream,
      "origin/main"
    );
    assert!(
      rt.find("tracking:feature").is_some(),
      "one ahead of origin/main"
    );

    // New branch from it, without checking out.
    right_click(&mut rt, "branch:feature");
    press(&mut rt, "menu:branch-from");
    assert!(rt.find("ref-dialog-ok").is_some());
    type_text(&mut rt, "copy");
    press(&mut rt, "ref-dialog-checkout");
    press(&mut rt, "ref-dialog-ok");
    assert_eq!(rt.state.notice, None);
    assert!(rt.state.refs_ui.dialog.is_none());
    assert_eq!(
      repo.git(&["rev-parse", "copy"]),
      repo.git(&["rev-parse", "feature"])
    );
    assert_eq!(rt.state.head.as_deref(), Some("main"));

    // Compare jumps to the tip.
    right_click(&mut rt, "branch:feature");
    press(&mut rt, "menu:show");
    let at = rt
      .state
      .selected
      .map(|i| rt.state.commits[i].summary.clone());
    assert_eq!(at.as_deref(), Some("unmerged"));

    // Deleting a merged branch just does it; an unmerged one asks to force.
    repo.git(&["branch", "merged"]);
    rt.update(|s, _| s.refresh());
    settle(&mut rt);
    right_click(&mut rt, "branch:merged");
    press(&mut rt, "menu:delete");
    assert!(rt.state.confirm.is_none());
    assert!(rt.state.branches.iter().all(|b| b.name != "merged"));
    right_click(&mut rt, "branch:copy");
    press(&mut rt, "menu:delete");
    assert!(
      matches!(&rt.state.confirm, Some(Confirm::Refs(RefConfirm::ForceDeleteBranch(b))) if b == "copy")
    );
    press(&mut rt, "confirm-ok");
    assert!(rt.state.branches.iter().all(|b| b.name != "copy"));

    // Rebase main onto feature: main gains its commit.
    right_click(&mut rt, "branch:feature");
    press(&mut rt, "menu:rebase");
    assert_eq!(rt.state.notice, None);
    assert_eq!(
      repo.git(&["rev-parse", "main"]),
      repo.git(&["rev-parse", "feature"])
    );
  }

  #[test]
  fn remotes_are_added_folded_edited_renamed_and_removed() {
    let repo = Scratch::new("remotes");
    let mut rt = repo.runtime();
    assert!(rt.find("remote:origin/main").is_some());

    press(&mut rt, "remote-group:origin");
    assert!(rt.find("remote:origin/main").is_none(), "folded");
    press(&mut rt, "remote-group:origin");
    assert!(rt.find("remote:origin/main").is_some());

    press(&mut rt, "remote-add-menu");
    press(&mut rt, "remote-add");
    type_text(&mut rt, "mirror");
    press(&mut rt, "ref-dialog-field:1");
    type_text(&mut rt, repo.bare.to_str().unwrap());
    press(&mut rt, "ref-dialog-ok");
    assert_eq!(rt.state.notice, None);
    let names: Vec<_> = rt
      .state
      .refs_info
      .remotes
      .iter()
      .map(|r| r.name.as_str())
      .collect();
    assert_eq!(names, ["mirror", "origin"]);
    assert!(rt.find("remote-group:mirror").is_some());

    right_click(&mut rt, "remote-group:mirror");
    press(&mut rt, "menu:remote-fetch");
    finish_job(&mut rt);
    assert!(rt.find("remote:mirror/main").is_some(), "fetched");

    right_click(&mut rt, "remote-group:mirror");
    press(&mut rt, "menu:remote-url");
    type_text(&mut rt, "/elsewhere");
    press(&mut rt, "ref-dialog-ok");
    assert_eq!(rt.state.refs_info.remotes[0].url, "/elsewhere");

    right_click(&mut rt, "remote-group:mirror");
    press(&mut rt, "menu:remote-rename");
    type_text(&mut rt, "backup");
    press(&mut rt, "ref-dialog-ok");
    assert_eq!(rt.state.refs_info.remotes[0].name, "backup");
    assert!(
      rt.find("remote:backup/main").is_some(),
      "its branches moved"
    );

    right_click(&mut rt, "remote-group:backup");
    press(&mut rt, "menu:remote-remove");
    assert!(matches!(
      rt.state.confirm,
      Some(Confirm::Refs(RefConfirm::RemoveRemote(_)))
    ));
    press(&mut rt, "confirm-ok");
    assert_eq!(rt.state.refs_info.remotes.len(), 1);
    assert!(rt.find("remote-group:backup").is_none());
  }

  #[test]
  fn tag_menu_pushes_deletes_and_copies() {
    let repo = Scratch::new("tags");
    repo.git(&["tag", "v1"]);
    let mut rt = repo.runtime();
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);

    right_click(&mut rt, "tag:v1");
    press(&mut rt, "menu:tag-push");
    finish_job(&mut rt);
    assert!(repo.origin("refs/tags/v1").is_some());

    right_click(&mut rt, "tag:v1");
    press(&mut rt, "menu:tag-copy");
    assert_eq!(clipboard.text().as_deref().map(String::as_str), Some("v1"));

    right_click(&mut rt, "tag:v1");
    press(&mut rt, "menu:tag-delete-remote");
    press(&mut rt, "confirm-ok");
    finish_job(&mut rt);
    assert!(repo.origin("refs/tags/v1").is_none());
    assert_eq!(rt.state.tags, ["v1"], "the local tag stays");

    right_click(&mut rt, "tag:v1");
    press(&mut rt, "menu:tag-delete");
    assert!(matches!(
      rt.state.confirm,
      Some(Confirm::Refs(RefConfirm::DeleteTag(_)))
    ));
    press(&mut rt, "confirm-ok");
    assert!(rt.state.tags.is_empty());
  }
}
