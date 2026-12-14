//! gitux: a native Git client. `cargo run -p gitux [path]` opens the repository
//! containing `path` (default: the current directory); `-- --snap gitux.png`
//! renders it headless, and `--scene selected` shows the newest commit
//! selected, `--scene diff` the diff of its first modified file, `--scene
//! changes` the Local Changes page.

#![forbid(unsafe_code)]

mod activity;
mod bisect;
mod branch_picker;
mod changes;
mod ci;
mod clone;
mod commit_menu;
mod commit_tree;
mod confirm;
mod detail;
mod diff_tools;
mod errors;
mod file_view;
mod filetree;
mod forge;
mod forge_create;
mod forge_detail;
mod git_actor;
mod git_requests;
mod gitlab;
mod gitlab_view;
mod history;
mod icons;
mod ignore;
mod landing;
mod layout;
mod lines;
mod media;
mod merge_view;
mod modal;
mod operation;
mod palette;
mod patches;
mod picks;
mod platform;
mod publish;
mod rebase;
mod recovery;
mod reflog;
mod refs_menu;
mod repos;
mod rewrite;
mod settings;
mod sidebar;
mod signature;
mod style;
mod submodules;
mod tabs;
mod toolbar;
mod tools;

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use git_actor::GitActor;
use git_requests::{GitRequests, ReadKind};
use gitux_git::graph::{self, GraphRow};
use gitux_git::rebase::TodoAction;
use gitux_git::{
  Branch, ChangeKind, CommitDetail, CommitSummary, FileChange, FileVersions, RemoteOp, Repo, Side,
  Stash, Status
};
use rune::{AppSpec, Cx, El, Latest, PointerPress, TextEdit, Tx, Waker, col, row, text, tok};
use rune_kit::diff::DiffState;

/// How many commits the history list loads.
const LOG_LIMIT: usize = 500;

/// A Local Changes list's tree: the list, a fingerprint of its files and folds,
/// its rows.
type ChangeTree = (&'static str, u64, std::rc::Rc<Vec<filetree::Row>>);

/// The main area's two pages, as Fork's sidebar switches between them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Page {
  /// The working copy: unstaged and staged files and the commit box.
  Changes,
  /// The commit history with the detail pane.
  #[default]
  History
}

/// Everything the window shows that comes from the repository, read in one go:
/// on the UI thread after gitux changes something, on a worker when the file
/// watcher sees a change.
struct Snapshot {
  revision: u64,
  name: String,
  branches: Vec<Branch>,
  remotes: Vec<String>,
  tags: Vec<String>,
  head: Option<String>,
  head_id: Option<String>,
  status: Status,
  stashes: Vec<Stash>,
  worktrees: Vec<gitux_git::Worktree>,
  submodules: Vec<gitux_git::Submodule>,
  commits: Vec<CommitSummary>,
  graph: Vec<GraphRow>,
  operation: Option<gitux_git::Operation>,
  merge_message: Option<String>,
  bisect: Option<gitux_git::bisect::Bisect>,
  uses_lfs: bool,
  lfs_missing: bool,
  refs_info: gitux_git::RefsInfo
}

impl Snapshot {
  fn read(repo: &Repo) -> Result<Snapshot, gitux_git::Error> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static REVISION: AtomicU64 = AtomicU64::new(1);
    let commits = repo.log(LOG_LIMIT)?;
    let operation = repo.operation();
    let uses_lfs = repo.uses_lfs();
    let kind = operation.as_ref().map(|op| op.kind);
    let merge_message = (kind == Some(gitux_git::OperationKind::Merge))
      .then(|| repo.merge_message())
      .flatten();
    let bisect = (kind == Some(gitux_git::OperationKind::Bisect))
      .then(|| repo.bisect())
      .flatten();
    Ok(Snapshot {
      revision: REVISION.fetch_add(1, Ordering::Relaxed),
      name: repo.name(),
      branches: repo.branches()?,
      remotes: repo.remote_branches()?,
      tags: repo.tags()?,
      head: repo.head_branch()?,
      head_id: repo.resolve("HEAD").ok(),
      status: repo.status()?,
      stashes: repo.stashes()?,
      worktrees: repo.worktrees().unwrap_or_default(),
      submodules: repo.submodules().unwrap_or_default(),
      graph: graph::layout(&commits),
      operation,
      merge_message,
      bisect,
      uses_lfs,
      lfs_missing: uses_lfs && !gitux_git::lfs::lfs_installed(),
      refs_info: repo.refs_info()?,
      commits
    })
  }
}

struct RemoteCompletion {
  result: recovery::RemoteResult,
  snapshot: Result<Snapshot, String>
}

/// How long the watcher waits for a burst of file events to end before
/// rereading.
const WATCH_DEBOUNCE: Duration = Duration::from_millis(300);

/// What the window shows: a snapshot read from the repository, reread after
/// every change gitux makes or the file watcher sees, and what the user has
/// selected.
#[derive(Default)]
struct State {
  repo: Option<GitActor>,
  snapshot_revision: u64,
  git_requests: GitRequests,
  committing: bool,
  pending_clipboard: Option<String>,
  page: Page,
  name: String,
  branches: Vec<Branch>,
  /// Remote-tracking branches and tags, for the sidebar.
  remotes: Vec<String>,
  tags: Vec<String>,
  head: Option<String>,
  head_id: Option<String>,
  commits: Vec<CommitSummary>,
  /// The branch graph's slice for each of `commits`, and how many lanes it is
  /// wide.
  graph: Vec<GraphRow>,
  graph_width: usize,
  error: Option<String>,
  /// Index into `commits`.
  selected: Option<usize>,
  /// The selected commit's details, or why they couldn't be read.
  detail: Option<Result<CommitDetail, String>>,
  /// Index into the selected commit's files; its diff replaces the commit info.
  selected_file: Option<usize>,
  /// The selected file's diff, or why it couldn't be read.
  diff: DiffState,
  diff_error: Option<String>,
  /// The change and file versions the diff was built from, to build it again
  /// when its options change.
  diff_source: Option<(FileChange, FileVersions)>,
  /// An image diff's two sides, decoding or decoded.
  diff_images: Option<diff_tools::Images>,
  /// A sound diff's two sides, decoding or decoded.
  diff_sounds: Option<media::Sounds>,
  /// The sound playing or paused, in either diff.
  playing: Option<media::Playing>,
  /// How many sounds had finished decoding when `poll` last looked.
  sounds_decoded: usize,
  /// SVG files show as their text diff rather than as pictures.
  svg_as_text: bool,
  /// Decodes images for image diffs; set once the window has a waker.
  images: Option<rune::image::ImageCache>,
  /// Which run of changes the previous/next buttons last went to.
  diff_nav: Option<usize>,
  /// The context-lines list under the diff bar's ± button is open.
  diff_context_menu: bool,
  /// The repository's working trees, the main one first.
  worktrees: Vec<gitux_git::Worktree>,
  /// The stash whose changes show in the commit panel.
  shown_stash: Option<usize>,
  submodules: Vec<gitux_git::Submodule>,
  /// The sidebar's filter: only refs, stashes, worktrees and submodules
  /// containing it show.
  sidebar_filter: TextEdit,
  /// Which of the commit panel's tabs shows.
  commit_tab: detail::CommitTab,
  /// The file picked in the commit panel's File Tree, kept from commit to
  /// commit.
  tree_pick: Option<String>,
  tree_cache: commit_tree::Cache,
  /// The toolbar's repository actions menu is open.
  actions_menu: bool,
  /// Manage Git Ignore, while it is open.
  ignore: Option<ignore::IgnoreDialog>,
  /// The working copy's changes.
  status: Status,
  /// The change shown on the Local Changes page: the anchor of the selection.
  selected_change: Option<(Side, String)>,
  /// Every file selected in `selected_change`'s list, the anchor too:
  /// Ctrl-click adds and removes one, Shift-click takes the run from the
  /// anchor.
  picked: Vec<String>,
  commit_message: TextEdit,
  /// The commit message's description, under the summary line in
  /// `commit_message`.
  commit_body: TextEdit,
  /// The last git command's failure, shown in a bar until dismissed.
  notice: Option<String>,
  failed_notice: Option<recovery::FailedNotice>,
  review_offer: Option<recovery::ReviewOffer>,
  /// Watches the working tree and git directory; dropping it stops the events.
  watcher: Option<notify::RecommendedWatcher>,
  /// The watcher being set up on a background thread, until `poll` installs it.
  watch_setup: Option<mpsc::Receiver<Result<notify::RecommendedWatcher, String>>>,
  /// A message per file event that matters, for `poll` to reread on.
  events: Option<mpsc::Receiver<()>>,
  /// Debounces watcher events before requesting a read from the actor.
  watch_refresh: Latest<()>,
  /// Wakes the window from other threads (set in `setup`).
  waker: Option<Waker>,
  /// The fetch, pull or push running in the background, and where its result
  /// arrives.
  op: Option<(RemoteOp, mpsc::Receiver<RemoteCompletion>)>,
  /// The New Branch bar's name field, while the bar is open.
  new_branch: Option<TextEdit>,
  /// The branch switcher's filter, while its list is open.
  branch_picker: Option<TextEdit>,
  /// The branch whose context menu is open, and where it was opened.
  branch_menu: Option<(String, PointerPress)>,
  /// Stash entries, newest first.
  stashes: Vec<Stash>,
  /// The stash whose context menu is open, and where it was opened.
  stash_menu: Option<(usize, PointerPress)>,
  /// The Stash bar's message field, while the bar is open.
  stash_message: Option<TextEdit>,
  /// The unstaged file whose context menu is open, and where it was opened.
  /// Whether the commit box amends HEAD instead of making a new commit.
  amend: bool,
  /// The history's search field; rows that don't match every word are hidden.
  search: TextEdit,
  /// The history table's row spacing and columns, and where they're saved (none
  /// in tests). Repositories opened recently, newest first, and where that list
  /// is saved (none in tests).
  recent: Vec<PathBuf>,
  recent_path: Option<PathBuf>,
  /// The open repository tabs; this state is tab `active_tab`'s. Saved to
  /// `tabs_path` (none in tests).
  tabs: Vec<tabs::Tab>,
  active_tab: usize,
  tabs_path: Option<PathBuf>,
  /// Whether the tab bar's + popover is open.
  tab_menu: bool,
  /// A destructive action waiting for confirmation in a dialog.
  confirm: Option<confirm::Confirm>,
  /// The command palette, quick open or shortcut sheet, when one is open.
  palette: palette::Palette,
  /// The commit whose context menu is open in the history, and where it was
  /// opened.
  commit_menu: Option<commit_menu::Open>,
  /// The bar over the history for branching, tagging or resetting at a commit.
  commit_form: Option<commit_menu::Form>,
  /// The Interactive Rebase dialog, while it is open.
  rebase: Option<rebase::Rebase>,
  /// File History and Blame, shown in place of the main column while open.
  file_view: file_view::FileView,
  /// The merge, rebase, cherry-pick, revert or bisect in progress, and its
  /// conflicts.
  in_progress: operation::InProgress,
  /// Upstreams with ahead/behind counts, and the remotes.
  refs_info: gitux_git::RefsInfo,
  /// Branch, remote and tag management: menus, dialogs, push/pull/fetch
  /// options.
  refs_ui: refs_menu::RefsUi,
  /// Pane widths the user dragged; the window's, shared by every tab.
  widths: layout::Widths,
  /// Folded sidebar sections (`section:Branches`) and branch folders
  /// (`folder:feature`).
  folded: std::collections::HashSet<String>,
  /// The tab last scrolled into view, and how many tabs there were then.
  revealed_tab: Option<(usize, usize)>,
  /// The Local Changes trees last laid out, by list, with a fingerprint of what
  /// they were made from: a big working tree's folders are worked out again
  /// only when it changes.
  change_trees: std::cell::RefCell<Vec<ChangeTree>>,
  /// The preferences, saved to `settings_path` (none in tests); the window's,
  /// shared by every tab.
  settings: settings::Settings,
  settings_path: Option<PathBuf>,
  /// The Settings dialog while it is open, and the page it was last left on.
  prefs: Option<settings::view::Dialog>,
  prefs_section: Option<&'static str>,
  /// When this tab last fetched, for fetching in the background.
  last_fetch: Option<std::time::Instant>,
  /// Reflog, bisect, patches, clone and the other git tools (`tools`).
  tools: tools::Tools,
  /// GitHub: the pull requests, CI and the pull request panel.
  forge: forge::ForgeUi,
  /// GitLab: the project the remotes point at, its merge requests, issues and
  /// pipelines.
  gitlab: gitlab::GitLab,
  /// The selected commit's CI runs, from GitHub or GitLab.
  ci: Option<ci::CommitCi>,
  /// The Activity Log, while open.
  activity: Option<activity::ActivityLog>
}

/// Watches `dir` and everything under it. When some folder inside can't be read
/// (a container's data directory, say), the one recursive watch fails as a
/// whole, so `dir` is watched on its own and each folder in it git doesn't
/// ignore is tried the same way; one nobody can read is left out.
fn watch_tree(w: &mut impl notify::Watcher, root: &std::path::Path, dir: &std::path::Path) {
  if w.watch(dir, notify::RecursiveMode::Recursive).is_ok() {
    return;
  }
  w.unwatch(dir).ok();
  if w.watch(dir, notify::RecursiveMode::NonRecursive).is_err() {
    return;
  }
  for child in gitux_git::watchable_dirs(root, dir) {
    watch_tree(w, root, &child);
  }
}

impl State {
  fn load(path: PathBuf) -> Self {
    match Self::try_load(&path) {
      Ok(s) => s,
      Err(e) => State {
        name: "No repository".into(),
        error: Some(e.to_string()),
        ..State::default()
      }
    }
  }

  fn try_load(path: &Path) -> Result<Self, gitux_git::Error> {
    Self::load_actor(GitActor::open(path)?, None)
  }

  fn load_actor(repo: GitActor, waker: Option<Waker>) -> Result<Self, gitux_git::Error> {
    let mut s = State {
      watch_refresh: Latest::default().debounce(WATCH_DEBOUNCE),
      name: gitux_git::display_name(repo.root()),
      repo: Some(repo.clone()),
      waker,
      ..State::default()
    };
    if s.waker.is_some() {
      s.refresh();
    } else {
      s.apply(repo.transaction(Snapshot::read)?);
    }
    Ok(s)
  }

  /// Rereads the repository now, after gitux changed it.
  fn refresh(&mut self) {
    self.request_git(
      Some(ReadKind::Snapshot),
      Snapshot::read,
      |s, result| match result {
        Ok(snapshot) => s.apply(snapshot),
        Err(error) => s.notice = Some(error.to_string())
      }
    );
  }

  /// Starts watching the repository: file events wake the window, and `poll`
  /// rereads it in the background when they matter.
  fn watch(&mut self, waker: Waker) {
    self.watch_refresh.set_waker(waker.clone());
    self.waker = Some(waker.clone());
    self.images = Some(rune::image::ImageCache::new(waker.clone()));
    // A diff shown before the window was up (a scene) gets its images now.
    self.load_diff_images(diff_tools::Which::Commit);
    self.load_diff_images(diff_tools::Which::File);
    self.forge_online();
    if !self.settings.advanced.watch {
      return;
    }
    let Some(repo) = self.repo.clone() else {
      return;
    };
    let (send, recv) = mpsc::channel();
    self.events = Some(recv);
    let (done, setup) = mpsc::channel();
    let wake = self.waker.clone();
    // Build the watcher away from the UI. Its filter is initialized through
    // the repository mailbox before it starts receiving events.
    std::thread::spawn(move || {
      let installed = (|| {
        let mut filter = repo
          .transaction(|r| Ok(gitux_git::ChangeFilter::new(r)))
          .map_err(|e| e.to_string())?;
        let watcher = notify::recommended_watcher(move |ev: notify::Result<notify::Event>| {
          let Ok(ev) = ev else { return };
          if matches!(ev.kind, notify::EventKind::Access(_)) || ev.paths.is_empty() {
            return;
          }
          if filter.relevant(&ev.paths) && send.send(()).is_ok() {
            waker();
          }
        });
        let mut watcher = watcher.map_err(|e| e.to_string())?;
        watch_tree(&mut watcher, repo.root(), repo.root());
        Ok(watcher)
      })();
      if done.send(installed).is_ok() &&
        let Some(wake) = wake
      {
        wake();
      }
    });
    self.watch_setup = Some(setup);
  }

  fn repository_job_running(&self) -> bool {
    self.op.is_some() || self.forge.checking_out.is_some() || self.gitlab.checking_out
  }

  /// Takes the watcher's events and any finished background reread. Returns
  /// whether the state changed.
  fn poll(&mut self) -> bool {
    let mut remote = false;
    if let Some((_, rx)) = &self.op {
      match rx.try_recv() {
        Ok(completed) => {
          self.finish_remote(completed);
          remote = true;
        }
        Err(mpsc::TryRecvError::Disconnected) => {
          self.op = None;
          self.failure("The repository worker stopped.".into(), None);
          remote = true;
        }
        Err(mpsc::TryRecvError::Empty) => {}
      }
    }
    let forge = self.forge_poll();
    let replies = self.poll_git_requests() | commit_tree::poll(self) | ignore::poll(self);
    let mut changed = false;
    if let Some(setup) = &self.watch_setup &&
      let Ok(w) = setup.try_recv()
    {
      self.watch_setup = None;
      match w {
        // Anything that changed while the watch was being set up went unseen:
        // reread.
        Ok(w) => {
          self.watcher = Some(w);
          changed = true;
        }
        Err(e) => self.notice = Some(format!("Not watching for changes: {e}"))
      }
    }
    if let Some(events) = &self.events {
      while events.try_recv().is_ok() {
        changed = true;
      }
    }
    if self.repo.is_some() && changed {
      self.watch_refresh.request((), |()| ());
    }
    let refresh = self.watch_refresh.take().is_some();
    if refresh && !self.repository_job_running() {
      self.refresh();
    }
    remote || forge || replies || refresh
  }

  /// Selects the commit `name` (a branch, remote branch or tag) points at, on
  /// the History page, and scrolls it into view.
  fn jump_to(&mut self, name: &str, tx: &mut Tx) {
    let Some(i) = self
      .commits
      .iter()
      .position(|c| c.labels.iter().any(|l| l.name == name))
    else {
      return;
    };
    self.set_page(Page::History);
    self.select(i);
    tx.scroll_into_view(format!("commit:{}", self.commits[i].id));
  }

  fn finish_remote(&mut self, RemoteCompletion { result, snapshot }: RemoteCompletion) {
    self.op = None;
    if !matches!(
      result,
      Ok(Some(recovery::AfterRemote::ConfirmForcePush { .. }))
    ) {
      self.clear_notice();
    }
    match snapshot {
      Ok(snapshot) => self.apply(snapshot),
      Err(error) => self.notice = Some(error)
    }
    match result {
      Err((message, source)) => self.failure(message, source.map(|source| *source)),
      Ok(Some(recovery::AfterRemote::ConfirmForcePush { job, endpoint })) => {
        self.confirm = Some(confirm::Confirm::Refs(refs_menu::RefConfirm::ForcePush {
          job,
          endpoint: Some(endpoint)
        }));
      }
      Ok(Some(recovery::AfterRemote::OfferReview { remote, base, target })) => {
        self.show_review_offer(&remote, &base, &target);
      }
      _ => {}
    }
    self.forge_refresh();
  }

  /// Creates the branch named in the New Branch bar at HEAD and checks it out.
  fn create_branch(&mut self) {
    let Some(name) = self.new_branch.as_ref().map(|e| e.text.trim().to_string()) else {
      return;
    };
    if name.is_empty() {
      self.notice = Some("Name the branch first.".into());
      return;
    }
    self.checkout_then(
      gitux_git::Checkout::NewBranch { name, base: None },
      |s, ok| {
        if ok || s.can_recover(errors::Recovery::StashAndCheckout) {
          s.new_branch = None;
        }
      }
    );
  }

  /// Stashes every change with the message in the Stash bar, then closes the
  /// bar.
  fn stash(&mut self) {
    let Some(message) = self
      .stash_message
      .as_ref()
      .map(|e| e.text.trim().to_string())
    else {
      return;
    };
    if self.status.is_clean() {
      self.notice = Some("Nothing to stash, working tree clean.".into());
      return;
    }
    self.run_then(
      move |r| r.stash_save(&message),
      |s, ok| {
        if ok {
          s.stash_message = None;
          s.selected_change = None;
          s.clear_diff();
        }
      }
    );
  }

  /// Shows `snap`, keeping the selected commit, file and change where they
  /// still exist.
  fn apply(&mut self, snap: Snapshot) {
    if snap.revision <= self.snapshot_revision {
      return;
    }
    self.snapshot_revision = snap.revision;
    let selected_id = self
      .selected
      .and_then(|i| self.commits.get(i))
      .map(|c| c.id.clone());
    self.name = snap.name;
    self.branches = snap.branches;
    self.remotes = snap.remotes;
    self.tags = snap.tags;
    self.head = snap.head;
    self.head_id = snap.head_id;
    self.status = snap.status;
    let stash_changed = self.shown_stash.is_some() && self.stashes != snap.stashes;
    self.stashes = snap.stashes;
    if stash_changed {
      self.shown_stash = None;
      self.detail = None;
      self.selected_file = None;
      self.cancel_git_read(ReadKind::Commit);
      self.clear_diff();
    }
    self.worktrees = snap.worktrees;
    self.submodules = snap.submodules;
    self.refs_info = snap.refs_info;
    self.graph_width = snap.graph.iter().map(GraphRow::width).max().unwrap_or(0);
    self.graph = snap.graph;
    self.commits = snap.commits;
    self.apply_operation(snap.operation, snap.merge_message);
    self.apply_tool_status(snap.bisect, snap.uses_lfs, snap.lfs_missing);
    self.forge_detect();

    self.selected = selected_id
      .as_ref()
      .and_then(|id| self.commits.iter().position(|c| &c.id == id));
    if self.selected.is_none() && selected_id.is_some() {
      self.cancel_git_read(ReadKind::Commit);
      self.detail = None;
      self.selected_file = None;
      if self.page == Page::History {
        self.clear_diff();
      }
    }
    if self.page == Page::Changes {
      // The selection keeps the files still on its side; the anchor moves to
      // one of them when its own file left.
      match self.selected_change.take() {
        Some((side, path)) => {
          let here = |p: &String| self.status.side(side).iter().any(|f| &f.path == p);
          let keep: Vec<String> = self.picked.iter().filter(|p| here(p)).cloned().collect();
          let anchor = if here(&path) {
            Some(path)
          } else {
            keep.first().cloned()
          };
          match anchor {
            Some(a) => {
              self.select_change(side, &a);
              if keep.contains(&a) {
                self.picked = keep;
              }
            }
            None => self.clear_diff()
          }
        }
        None => self.clear_diff()
      }
    }
  }

  fn run(&mut self, work: impl FnOnce(&Repo) -> Result<(), gitux_git::Error> + Send + 'static) {
    self.run_then(work, |_, _| {});
  }

  fn run_then(
    &mut self, work: impl FnOnce(&Repo) -> Result<(), gitux_git::Error> + Send + 'static,
    finish: impl FnOnce(&mut State, bool) + 'static
  ) {
    self.request_git(
      None,
      move |repo| {
        let result = work(repo);
        Ok((result, Snapshot::read(repo)))
      },
      move |s, outcome| {
        s.clear_notice();
        let ok = match outcome {
          Ok((result, snapshot)) => {
            let ok = result.is_ok();
            s.notice = result.err().map(|error| error.to_string());
            match snapshot {
              Ok(snapshot) => s.apply(snapshot),
              Err(error) => s.notice = Some(error.to_string())
            }
            ok
          }
          Err(error) => {
            s.notice = Some(error.to_string());
            false
          }
        };
        finish(s, ok);
      }
    );
  }

  fn set_page(&mut self, page: Page) {
    // Going to a page shows it: an open file view or commit form closes.
    self.close_file_view();
    self.commit_form = None;
    if self.page == page {
      return;
    }
    self.page = page;
    self.selected_file = None;
    self.selected_change = None;
    self.clear_diff();
  }

  fn clear_diff(&mut self) {
    self.cancel_git_read(ReadKind::Diff);
    self.diff.set_files(Vec::new());
    self.diff_error = None;
    self.diff_source = None;
    self.diff_images = None;
    self.diff_sounds = None;
    if self
      .playing
      .as_ref()
      .is_some_and(|p| p.which == diff_tools::Which::Commit)
    {
      self.playing = None;
    }
    self.diff_nav = None;
  }

  /// Shows the diff between the two sides of `change`, or why they couldn't be
  /// read.
  fn show_diff(&mut self, versions: Result<FileVersions, gitux_git::Error>, change: &FileChange) {
    match versions {
      Ok(v) => {
        self.diff_source = Some((change.clone(), v));
        self.rebuild_diff();
        self.load_diff_images(diff_tools::Which::Commit);
        self.diff_error = None;
      }
      Err(e) => {
        self.clear_diff();
        self.diff_error = Some(e.to_string());
      }
    }
  }

  /// Selects commit `i` and reads its details. Out-of-range indexes are
  /// ignored.
  fn select(&mut self, i: usize) {
    let Some(c) = self.commits.get(i) else { return };
    if self.selected == Some(i) {
      return;
    }
    let id = c.id.clone();
    self.selected = Some(i);
    self.forge.open = None;
    self.forge.detail = None;
    self.shown_stash = None;
    self.gitlab.shown = None;
    self.detail = None;
    self.selected_file = None;
    self.clear_diff();
    let requested = id.clone();
    self.request_git(
      Some(ReadKind::Commit),
      move |repo| repo.commit(&id),
      move |s, result| {
        if s
          .selected
          .and_then(|i| s.commits.get(i))
          .is_some_and(|c| c.id == requested) &&
          s.shown_stash.is_none() &&
          s.gitlab.shown.is_none() &&
          s.forge.open.is_none()
        {
          s.detail = Some(result.map_err(|e| e.to_string()));
          s.check_signature();
          s.load_ci();
          s.open_first_change();
        }
      }
    );
  }

  /// On the Changes tab a commit opens on its first file's diff, as Fork's
  /// does.
  pub(crate) fn open_first_change(&mut self) {
    if self.commit_tab == detail::CommitTab::Changes &&
      matches!(&self.detail, Some(Ok(d)) if !d.files.is_empty())
    {
      self.toggle_file(0);
    }
  }

  /// Shows the diff of file `i` of the selected commit, or goes back to the
  /// commit info when it is already shown.
  fn toggle_file(&mut self, i: usize) {
    if self.selected_file == Some(i) {
      self.selected_file = None;
      self.clear_diff();
      return;
    }
    let Some(Ok(detail)) = &self.detail else {
      return;
    };
    let Some(change) = detail.files.get(i).cloned() else {
      return;
    };
    let id = detail.id.clone();
    self.selected_file = Some(i);
    self.clear_diff();
    let requested_file = change.clone();
    let requested_commit = id.clone();
    let page = self.page;
    self.request_git(
      Some(ReadKind::Diff),
      move |repo| repo.file_versions(&id, &change),
      move |s, result| {
        if s.page == page &&
          s.selected_file == Some(i) &&
          s.detail
            .as_ref()
            .and_then(|detail| detail.as_ref().ok())
            .is_some_and(|d| d.id == requested_commit)
        {
          s.show_diff(result, &requested_file);
        }
      }
    );
  }

  /// Moves the selection by `delta` rows, clamped to the list; with nothing
  /// selected, selects the first commit.
  /// Moves the selection `delta` rows through the commits the search leaves
  /// showing.
  fn step(&mut self, delta: isize) {
    let shown = self.visible();
    let Some(last) = shown.len().checked_sub(1) else {
      return;
    };
    let at = self
      .selected
      .and_then(|i| shown.iter().position(|&j| j == i));
    let pos = match at {
      Some(p) => p.saturating_add_signed(delta).min(last),
      None => 0
    };
    self.select(shown[pos]);
  }
}

fn startup() -> State {
  // A path on the command line opens (or switches to) that repository; without
  // one the last session's tabs come back as they were, falling back to the
  // working directory.
  let settings_path = settings::path();
  let (prefs, problem) = settings_path
    .as_deref()
    .map(settings::Settings::load)
    .unwrap_or_default();
  gitux_git::set_git_program(prefs.git_program());
  gitux_git::set_prefer_ssh(prefs.git.prefer_ssh);
  let tabs_path = tabs::path();
  let (saved, active) = match tabs_path.as_deref() {
    Some(p) if prefs.general.reopen_tabs => tabs::load(p),
    _ => (Vec::new(), 0)
  };
  let asked = rune::extra_args().first().map(PathBuf::from);
  let path = asked
    .clone()
    .or_else(|| saved.get(active).cloned())
    .or_else(|| std::env::current_dir().ok())
    .unwrap_or_else(|| PathBuf::from("."));
  // Started with no folder and no saved tab, from a folder that isn't a
  // repository (a launcher starts in the home folder): the landing screen, with
  // no note about it.
  let from_cwd = asked.is_none() && saved.get(active).is_none();
  let mut s = State::load(path);
  if from_cwd && s.repo.is_none() {
    s.error = None;
  }
  s.settings = prefs;
  s.settings_path = settings_path;
  if problem.is_some() {
    s.notice = problem;
  }
  s.seed_from_settings();
  if s.settings.git.fetch_on_open {
    s.fetch_in_background();
  } else {
    s.last_fetch = Some(std::time::Instant::now());
  }
  s.recent_path = repos::path();
  if let Some(p) = &s.recent_path {
    s.recent = repos::load(p);
  }
  s.tabs = saved.iter().map(|r| tabs::Tab::new(r)).collect();
  s.active_tab = active;
  s.tabs_path = tabs_path;
  s.widths = layout::Widths::load(layout::path());
  s.adopt_current_tab();
  s.remember_repo();
  s
}

/// The last failure with any recovery actions, or an offer to review a branch
/// pushed during recovery.
fn notice(s: &State, msg: &str, t: &tok::Theme) -> El {
  let review = s.review_offer.as_ref().filter(|offer| offer.message == msg);
  let explained = errors::explain(msg);
  let mut words = col().grow(1.0).min_w(0.0).gap(3.0);
  let raw_ink = match &explained {
    Some(x) => {
      words = words
        .child(
          text(x.title.clone())
            .key("notice-title")
            .font(rune::TextStyle::new(13.0, 600.0))
            .color(t.text)
            .w_full()
            .wrap()
        )
        .child(
          text(x.hint.clone())
            .key("notice-hint")
            .font(style::BODY)
            .color(style::dim())
            .w_full()
            .wrap()
        );
      style::faint()
    }
    None => t.text
  };
  // Git's message, its first lines: the log holds all of it.
  let lines: Vec<&str> = msg.trim().lines().collect();
  let mut raw = lines.iter().take(4).copied().collect::<Vec<_>>().join("\n");
  if lines.len() > 4 {
    raw.push_str("\n…");
  }
  words = words.child(
    text(raw)
      .font(style::MONO_SMALL)
      .color(raw_ink)
      .w_full()
      .wrap_anywhere()
  );
  let small_button = |key: &str, label: &str| {
    row()
      .key(key.to_string())
      .h(24.0)
      .px(10.0)
      .radius(4.0)
      .items_center()
      .hover(style::danger().alpha(0.18))
      .child(
        text(label.to_string())
          .font(style::SMALL)
          .color(style::dim())
      )
  };
  let mut actions = row().flex_wrap().gap(4.0).items_center();
  let mut has_recovery = false;
  if let Some(x) = explained {
    for &action in x.actions.iter().filter(|&&a| s.can_recover(a)) {
      has_recovery = true;
      actions = actions.child(
        small_button(&format!("notice-recover:{action:?}"), action.label())
          .on_press(move |s: &mut State| s.recover(action))
      );
    }
  }
  if let Some((label, url)) = review.and_then(|offer| offer.link.clone()) {
    has_recovery = true;
    actions = actions
      .child(small_button("notice-review", label).on_press(move |s: &mut State| s.open_url(&url)));
  }
  if review.is_none() {
    actions = actions.child(
      small_button("notice-log", "Show Log").on_press(|s: &mut State| {
        s.clear_notice();
        s.open_activity(activity::Show::Failed);
      })
    );
  }
  actions = actions.child(small_button("notice-dismiss", "Dismiss").on_press(State::clear_notice));
  let color = if review.is_some() {
    style::edge()
  } else {
    style::danger()
  };
  let mut bar = row()
    .key("notice")
    .w_full()
    .px(12.0)
    .py(8.0)
    .gap(12.0)
    .items_start()
    .fill(color.alpha(0.14))
    .border_sides([1.0, 0.0, 0.0, 0.0], color.alpha(0.6));
  if review.is_none() {
    bar = bar.child(rune::icon(&icons::WARNING, 16.0).color(color).mt(1.0));
  }
  if has_recovery {
    bar.child(words.child(actions.w_full()))
  } else {
    bar.child(words).child(actions)
  }
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
  let t = style::theme();
  cx.reduced_motion(true);
  cx.zoom(s.settings.appearance.zoom as f32 / 100.0);
  let k = style::kit(cx.system_dark());
  let mut overlays = Vec::new();
  use style::{GAP, island};
  let mut main = col()
    .key("main")
    .grow(1.0)
    .min_w(0.0)
    .h_full()
    .min_h(0.0)
    .gap(GAP);
  if let Some(banner) = operation::banner(s, &k, &t) {
    main = main.child(island(banner));
  }
  match s.page {
    _ if s.file_view.is_open() => main = main.child(file_view::view(s, cx, &t, &mut overlays)),
    Page::History => {
      if let Some(bar) = commit_menu::bar(s, &k, &t) {
        main = main.child(island(bar));
      }
      // The history takes what the details, at their dragged height, leave.
      let mut split = col()
        .key("history-split")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(island(
          history::view(s, &k, &t, &mut overlays)
            .grow(1.0)
            .min_h(80.0)
        ));
      if s.forge.open.is_some() {
        split = forge_detail::panel(split, s, &k);
      } else if s.gitlab.shown.is_some() {
        split = gitlab_view::panel(split, s, cx, &t);
      } else if s.detail.is_some() {
        split = detail::panel(split, s, cx, &t, &mut overlays);
      }
      main = main.child(split);
    }
    Page::Changes => main = main.child(changes::view(s, cx, &t, &mut overlays))
  }
  if let Some(msg) = &s.notice {
    main = main.child(island(notice(s, msg, &t)));
  }
  // Two rows on the well above the islands: the tab row is the window's title
  // bar (it moves the window and ends in the window buttons); the repository
  // row under it holds the repository switcher, lined up with the sidebar, and
  // the toolbar. On macOS the toolbar is the title bar: the traffic lights sit
  // at its start, and its empty stretches move the window.
  let mac = cfg!(target_os = "macos");
  let lead = if mac { cx.chrome_insets().leading } else { 0.0 };
  let repo_row = row()
    .key("repo-row")
    .w_full()
    .px(GAP)
    .pt(2.0)
    .gap(GAP)
    .items_start()
    .min_h(style::BAR_H)
    .child(
      col()
        .grow(1.0)
        .min_w(0.0)
        .child(toolbar::view(s, &k, &t, &mut overlays))
    );
  let mut top = col().w_full();
  // On Windows, a drawn title band that moves the window and ends in its
  // buttons.
  if cfg!(target_os = "windows") {
    top = top.child(
      row()
        .key("tab-row")
        .w_full()
        .h(tabs::TAB_H)
        .items_center()
        .window_drag()
        .child(rune::el().grow(1.0).h(tabs::TAB_H))
        .child(window_controls(cx.is_maximized()))
    );
  }
  // The open repositories, on a row of their own across the window.
  let mut tab_row = row()
    .key("tab-row-strip")
    .w_full()
    // Flush with the window's edges (past the traffic lights on a Mac).
    .pl(lead)
    .child(tabs::strip(s, &k, &mut overlays));
  if mac {
    tab_row = tab_row.window_drag();
  }
  // The welcome screen has its own Open, Clone and New: without a repository
  // there's no toolbar, and without other tabs no tab row either.
  let top = if s.repo.is_some() {
    top.child(tab_row).child(repo_row)
  } else if !s.tabs.is_empty() {
    top.child(tab_row)
  } else {
    top
  };
  let panes = row()
    .key("panes")
    .w_full()
    .grow(1.0)
    .min_h(0.0)
    .px(GAP)
    .pb(GAP);
  // No repository: the landing screen takes the whole window below the toolbar.
  let panes = if s.repo.is_none() {
    let _ = main;
    panes.child(island(landing::view(s).grow(1.0)).grow(1.0).self_stretch())
  } else {
    panes
      .child(island(sidebar::view(s, &k, &t, &mut overlays)))
      .child(layout::grip(layout::Pane::Sidebar))
      .child(main)
  };
  let body = col()
    .w_full()
    .h_full()
    .fill(style::well())
    .gap(GAP)
    .child(top)
    .child(panes);
  confirm::view(s, &k, &mut overlays);
  ignore::view(s, &k, &mut overlays);
  activity::view(s, &k, &mut overlays);
  palette::view(s, &k, &mut overlays);
  rebase::view(s, &k, &mut overlays);
  settings::view::view(s, &k, &mut overlays);
  tools::view(s, &k, &mut overlays);
  forge_create::view(s, &k, &mut overlays);
  publish::view(s, &k, &mut overlays);
  rewrite::view(s, &k, &mut overlays);
  gitlab_view::create_dialog(s, &k, &mut overlays);
  // No motion anywhere: hovers and presses cut, and every spring, fade, layout
  // move and overlay transition runs on a clock a thousand times fast, so it
  // lands the next frame. Scrolling keeps the window's clock and the caret is
  // steady under reduced motion.
  rune_kit::root(body, overlays)
    .hover_motion_within(rune::Anim::INSTANT, rune::Anim::INSTANT)
    .time_scale(1000.0)
}

/// Keys no focused control took: the palette's shortcuts and Escape for
/// whatever is on top, then Escape closing File History or Blame.
pub(crate) fn on_key(s: &mut State, ev: &rune::KeyEvent, tx: &mut Tx) -> bool {
  palette::on_key(s, ev, tx) || file_view::on_key(s, ev, tx) || diff_keys(s, ev, tx)
}

/// F7 and Shift+F7 step through a shown diff's changes; Ctrl+C copies its
/// selected lines.
fn diff_keys(s: &mut State, ev: &rune::KeyEvent, tx: &mut Tx) -> bool {
  // Whichever diff shows: the file history's, or the commit's.
  let w = s.active_diff();
  if s.diff_of(w).files().is_empty() {
    return false;
  }
  match &ev.key {
    rune::Key::Function(7) => {
      s.jump_change(if ev.mods.shift { -1 } else { 1 }, tx);
      true
    }
    rune::Key::Text(t)
      if t.eq_ignore_ascii_case("c") && ev.mods.cmd && s.diff_of(w).selection().is_some() =>
    {
      s.copy_selected_lines(tx);
      true
    }
    _ => false
  }
}

/// Each frame's poll: background results, the watcher, and the tab strip
/// following the active tab.
fn poll_app(s: &mut State, _: f64, tx: &mut Tx) -> bool {
  let revealed = s.reveal_tab(tx);
  let fetched = s.auto_fetch();
  let rechecked = s.recheck_ci();
  let gitlab = s.poll_gitlab();
  let sound = s.poll_sound();
  let changed = s.poll() | s.poll_clone() | s.poll_publish();
  if let Some(message) = s.pending_clipboard.take() {
    tx.copy(message);
  }
  changed || revealed || fetched || gitlab || sound || rechecked
}

/// Wakes the window every half minute, so fetching in the background and
/// rereading running CI happen while it is idle.
fn tick(waker: Waker) {
  std::thread::spawn(move || {
    loop {
      std::thread::sleep(Duration::from_secs(30));
      waker();
    }
  });
}

/// The logo, a commit ring and its lane drawn as a g: `assets/logo.svg`,
/// rendered at 512 px.
const LOGO: &[u8] = include_bytes!("../assets/logo.png");

fn main() {
  // Find gh, glab and editors installed with mise, asdf and the like when
  // started from a desktop launcher, whose PATH lacks their folders.
  if let Some(path) =
    platform::extend_path(std::env::var_os("PATH").as_deref(), &platform::tool_dirs())
  {
    gitux_log::set_search_path(path);
  }
  let spec = AppSpec::<State> {
    setup: Some(|s, waker| {
      tick(waker.clone());
      s.watch(waker);
    }),
    poll: Some(poll_app),
    on_key: Some(on_key),
    scenes: &[
      ("selected", |s| s.select(0)),
      ("clone", |s| {
        s.open_clone();
        if let Some(d) = &mut s.tools.clone {
          d.url = TextEdit::new("git@example.com:team/app.git");
        }
      }),
      ("publish", |s| {
        s.open_publish(Some(publish::Service::GitHub))
      }),
      ("push", |s| {
        s.toggle_popover(refs_menu::popover_for(gitux_git::RemoteOp::Push))
      }),
      ("context-menu", |s| {
        if let Some(id) = s.commits.get(2).map(|c| c.id.clone()) {
          s.commit_menu = Some((id, rune::PointerPress { x: 640.0, y: 160.0 }));
        }
      }),
      ("reword", |s| {
        if let Some(id) = s.commits.get(1).map(|c| c.id.clone()) {
          s.open_reword(&id);
        }
      }),
      ("commit-menu", |s| {
        if let Some(id) = s.commits.get(1).map(|c| c.id.clone()) {
          s.commit_menu = Some((id, rune::PointerPress { x: 700.0, y: 120.0 }));
        }
      }),
      ("reflog", |s| {
        s.open_reflog("HEAD");
        if let Some(d) = &mut s.tools.reflog {
          d.selected = Some(1);
        }
      }),
      ("diff", |s| {
        s.select(0);
        // GITUX_SCENE_FILE picks the file; otherwise the first one modified.
        let want = std::env::var("GITUX_SCENE_FILE").ok();
        let modified = match &s.detail {
          Some(Ok(d)) => d.files.iter().position(|f| match &want {
            Some(p) => &f.path == p,
            None => f.kind == ChangeKind::Modified
          }),
          _ => None
        };
        let i = modified.unwrap_or(0);
        if s.selected_file != Some(i) {
          s.toggle_file(i);
        }
      }),
      ("menu", |s| {
        let other = s
          .branches
          .iter()
          .find(|b| !b.is_head)
          .map(|b| b.name.clone());
        if let Some(b) = other {
          s.branch_menu = Some((b, PointerPress { x: 120.0, y: 360.0 }));
        }
      }),
      ("notice", |s| {
        s.set_page(Page::Changes);
        s.notice = Some(
          "error: Your local changes to the following files would be overwritten by checkout"
            .into()
        );
      }),
      ("discard", |s| {
        s.set_page(Page::Changes);
        s.ask_discard(None);
      }),
      ("amend", |s| {
        s.set_page(Page::Changes);
        s.toggle_amend();
      }),
      ("stash", |s| {
        let mut e = TextEdit::default();
        e.focused = true;
        s.stash_message = Some(e);
      }),
      ("search", |s| {
        s.search.text = "graph".into();
        s.search.focused = true;
        s.step(0);
      }),
      ("lines", |s| {
        use rune_kit::diff::{LineRange, LineRef, Side as DiffSide};
        s.set_page(Page::Changes);
        let first = s
          .status
          .unstaged
          .iter()
          .find(|f| f.kind == ChangeKind::Modified)
          .map(|f| f.path.clone());
        if let Some(path) = first {
          s.select_change(Side::Unstaged, &path);
          let start = LineRef::new(DiffSide::Old, 1);
          let end = LineRef::new(DiffSide::New, 1);
          s.diff
            .set_selection(Some(LineRange { file: 0, start, end }));
        }
      }),
      ("tabs", |s| {
        s.adopt_current_tab();
        for name in [
          "rune",
          "site",
          "dotfiles",
          "pulse",
          "3knock",
          "continuum",
          "kit",
          "coffer"
        ] {
          s.tabs
            .push(tabs::Tab::new(Path::new(&format!("/tmp/{name}"))));
        }
      }),
      ("branches", |s| s.branch_picker = Some(TextEdit::default())),
      ("commit-menu", |s| {
        if let Some(i) = commit_menu::scene_commit(s) {
          s.select(i);
          s.commit_menu = Some((s.commits[i].id.clone(), PointerPress { x: 420.0, y: 150.0 }));
        }
      }),
      ("commit-reset", |s| {
        if let Some(i) = commit_menu::scene_commit(s) {
          let id = s.commits[i].id.clone();
          s.open_form(&id, commit_menu::FormKind::Reset);
        }
      }),
      // The dialog from the fourth commit down.
      ("rebase-from", |s| {
        let base = s.commits.get(3).or(s.commits.last()).map(|c| c.id.clone());
        if let Some(id) = base {
          s.rebase_from(&id);
        }
      }),
      ("rebase-plan", |s| {
        let base = s.commits.get(4).or(s.commits.last()).map(|c| c.id.clone());
        if let Some(id) = base {
          s.rebase_from(&id);
        }
        if let Some(rb) = &mut s.rebase {
          let ids: Vec<String> = rb.items.iter().map(|i| i.id.clone()).collect();
          let actions = [
            TodoAction::Reword,
            TodoAction::Fixup,
            TodoAction::Drop,
            TodoAction::Pick
          ];
          for (id, a) in ids.iter().zip(actions).rev() {
            rb.set_action(id, a);
          }
        }
      }),
      ("pull-request", forge::scene),
      ("error", |s| {
        s.run(|r| r.checkout("no-such-branch"));
      }),
      ("activity", |s| {
        // Something that fails, to show a failure opened.
        s.run(|r| r.checkout("no-such-branch"));
        s.notice = None;
        s.open_activity(activity::Show::All);
        if let Some(a) = &mut s.activity {
          a.open = gitux_log::entries()
            .iter()
            .rev()
            .find(|e| !e.outcome.ok())
            .map(|e| e.id);
        }
      }),
      ("ci", |s| {
        s.commit_tab = detail::CommitTab::Commit;
        forge::ci_scene(s);
        s.select(0);
      }),
      ("create-pull-request", |s| {
        s.forge_use(
          "origin",
          std::sync::Arc::new(gitux_forge_github::fixtures::client())
        );
        s.open_create_pr();
      }),
      ("blame", |s| file_view::scene(s, file_view::FileTab::Blame)),
      ("file-history", |s| {
        file_view::scene(s, file_view::FileTab::History)
      }),
      ("push", |s| s.toggle_popover(refs_menu::OpPopover::Push)),
      ("pull", |s| s.toggle_popover(refs_menu::OpPopover::Pull)),
      ("fetch", |s| {
        s.refs_ui.fetch.all = false;
        s.toggle_popover(refs_menu::OpPopover::Fetch);
      }),
      ("branch-menu", |s| {
        let other = s
          .branches
          .iter()
          .find(|b| !b.is_head)
          .map(|b| b.name.clone());
        if let Some(b) = other {
          s.branch_menu = Some((b, PointerPress { x: 120.0, y: 140.0 }));
          s.refs_ui.sub = Some("upstream".into());
        }
      }),
      ("rename", |s| {
        if let Some(b) = s.branches.first().map(|b| b.name.clone()) {
          let mut e = TextEdit::new(&b);
          e.focused = true;
          s.refs_ui.renaming = Some((b, e));
        }
      }),
      ("remote-menu", |s| {
        if let Some(r) = s.refs_info.remotes.first().map(|r| r.name.clone()) {
          s.refs_ui.remote_menu = Some((r, PointerPress { x: 120.0, y: 200.0 }));
        }
        if let Some(r) = s.refs_info.remotes.get(1).map(|r| r.name.clone()) {
          s.refs_ui.collapsed.insert(r);
        }
      }),
      ("tag-menu", |s| {
        if let Some(t) = s.tags.first().cloned() {
          s.refs_ui.tag_menu = Some((t, PointerPress { x: 120.0, y: 380.0 }));
        }
      }),
      ("add-remote", |s| {
        s.refs_ui.dialog = Some(refs_menu::RefDialog::AddRemote {
          name: TextEdit::new("mirror"),
          url: TextEdit::default()
        });
      }),
      ("changes", |s| {
        s.set_page(Page::Changes);
        let first = s
          .status
          .unstaged
          .first()
          .map(|f| (Side::Unstaged, f.path.clone()));
        let first = first.or_else(|| {
          s.status
            .staged
            .first()
            .map(|f| (Side::Staged, f.path.clone()))
        });
        if let Some((side, path)) = first {
          s.select_change(side, &path);
        }
      }),
      ("palette", |s| {
        s.palette.open(palette::Mode::Commands);
        s.palette.query = TextEdit::new("ch");
        s.palette.query.focused = true;
      }),
      ("quick", |s| s.palette.open(palette::Mode::Quick)),
      ("shortcuts", |s| s.palette.open(palette::Mode::Shortcuts)),
      ("conflict", |s| {
        s.set_page(Page::Changes);
        let last = s.in_progress.files.last().map(|f| f.path.clone());
        if let Some(path) = last {
          s.select_conflict(&path);
          let hunk = s.in_progress.merge.as_ref().and_then(|m| {
            m.chunks
              .iter()
              .position(|c| matches!(c, merge_view::Chunk::Conflict { .. }))
          });
          if let Some(i) = hunk {
            s.pick_hunk(i, Some(merge_view::Pick::Theirs));
          }
        }
      }),
      ("conflict-menu", |s| {
        s.set_page(Page::Changes);
        let first = s.in_progress.files.first().map(|f| f.path.clone());
        if let Some(path) = first {
          s.in_progress.menu = Some((path, PointerPress { x: 560.0, y: 120.0 }));
        }
      }),
      ("abort", |s| s.ask_abort()),
      ("settings", |s| s.open_settings(None)),
      // GITUX_SCENE_SECTION picks the page: appearance, git, diff, commit,
      // keyboard…
      ("settings-page", |s| {
        let want = std::env::var("GITUX_SCENE_SECTION").unwrap_or_default();
        let id = settings::view::SECTIONS
          .iter()
          .find(|x| x.id == want)
          .map_or("git", |x| x.id);
        s.open_settings(Some(id));
      }),
      ("gitlab", |s| gitlab::scene(s, false)),
      ("gitlab-create", |s| gitlab::scene(s, true)),
      ("ignore", |s| {
        s.set_page(Page::Changes);
        let path = s
          .status
          .unstaged
          .first()
          .map(|f| f.path.clone())
          .unwrap_or_else(|| "build/out/app.log".into());
        s.open_ignore(Some((&path, false)));
      })
    ],
    families: (style::sans_family(), "ui-monospace"),
    ..AppSpec::new("gitux", (1100.0, 700.0), startup, view)
  };
  // On Linux the desktop draws the window's frame and title bar. On macOS the
  // toolbar is the title bar, the traffic lights at its start. On Windows gitux
  // draws a band that moves the window and holds square window buttons.
  // Windows say they are `gitux`, matching the installed `gitux.desktop`, so
  // the desktop shows its name and icon for them.
  rune::set_app_id("gitux");
  // The window's icon, where the desktop has no entry for gitux to take one
  // from.
  if let Err(e) = rune::set_app_icon(LOGO) {
    eprintln!("gitux: no window icon: {e}");
  }
  let app = rune::App::new(spec);
  #[cfg(target_os = "macos")]
  let app = app.titlebar(rune::Titlebar::new(style::BAR_H + 4.0));
  #[cfg(target_os = "windows")]
  let app = app.titlebar(
    rune::Titlebar::new(tabs::TAB_H)
      .controls(false)
      .own_frame(true)
  );
  app.font_smoothing(style::font_smoothing()).run();
}

/// Minimise, maximise or restore, and close, square at the title bar's height.
fn window_controls(maximized: bool) -> El {
  let button = |key: &'static str, icon: &'static rune::Icon, hover: rune::Color| {
    rune::el()
      .key(key)
      .w(40.0)
      .h(tabs::TAB_H)
      .center()
      .hover(hover)
      .press(hover)
      .child(style::glyph(icon, style::dim()))
  };
  let (max_icon, max_label) = if maximized {
    (&icons::RESTORE, "Restore")
  } else {
    (&icons::MAXIMIZE, "Maximize")
  };
  row()
    .key("window-controls")
    .child(
      button("window-minimize", &icons::MINIMIZE, style::raised())
        .label("Minimize")
        .on_press_tx_any(|tx| tx.minimize())
    )
    .child(
      button("window-maximize", max_icon, style::raised())
        .label(max_label)
        .on_press_tx_any(|tx| tx.toggle_maximized())
    )
    .child(
      button("window-close", &icons::CLOSE, style::danger().alpha(0.85))
        .label("Close")
        .on_press_tx_any(|tx| tx.close_window())
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
  use rune::{Env, Key, KeyEvent, Runtime};

  use super::*;

  fn here() -> State {
    State::load(PathBuf::from(env!("CARGO_MANIFEST_DIR")))
  }

  /// Clicks the element keyed `key`, then lets layout springs settle so later
  /// lookups see where things end up.
  fn press(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..60 {
      rt.frame(1.0 / 60.0);
    }
  }

  /// Frames the window still wants after clicking `key`: with motion off, a
  /// click lands within a few frames instead of a 0.3 s spring.
  fn frames_after_click(rt: &mut Runtime<State>, key: &str) -> usize {
    let (x, y) = rt.find(key).unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    (0..60).take_while(|_| rt.frame(1.0 / 60.0)).count()
  }

  #[test]
  #[cfg(target_os = "windows")]
  fn the_title_bar_has_window_buttons() {
    let env = Env { system_dark: true, scale: 2.0 };
    let mut rt = Runtime::new(here(), view, (1100.0, 700.0), env);
    rt.frame(0.0);
    for key in ["window-minimize", "window-maximize", "window-close"] {
      let (x, y) = rt.find(key).expect(key);
      assert!(
        y < tabs::TAB_H && x > 900.0,
        "{key} sits in the title bar's right end"
      );
    }
  }

  #[test]
  fn clicking_a_parent_selects_it_and_files_show_line_counts() {
    let s = here();
    let first = s.commits[0].id.clone();
    let parent = s.commits[0].parents[0].clone();
    let at = s
      .commits
      .iter()
      .position(|c| c.id == parent)
      .expect("parent is loaded");
    let env = Env { system_dark: true, scale: 2.0 };
    let mut rt = Runtime::new(s, view, (1100.0, 700.0), env);
    rt.frame(0.0);
    press(&mut rt, &format!("commit:{first}"));
    let Some(Ok(d)) = &rt.state.detail else {
      panic!("detail loads")
    };
    assert!(
      d.files.iter().any(|f| d.stats.contains_key(&f.path)),
      "line counts for the changed files"
    );
    press(&mut rt, "commit-tab:commit");
    press(&mut rt, &format!("parent:{parent}"));
    assert_eq!(rt.state.selected, Some(at));
  }

  #[test]
  fn the_logo_is_a_square_png_big_enough_for_a_window_icon() {
    assert_eq!(&LOGO[..8], b"\x89PNG\r\n\x1a\n");
    let side = |at: usize| u32::from_be_bytes(LOGO[at..at + 4].try_into().unwrap());
    assert_eq!((side(16), side(20)), (512, 512));
  }

  #[test]
  fn without_a_repository_the_landing_screen_offers_the_way_in() {
    let repo = Scratch::new("landing");
    let empty = std::env::temp_dir().join(format!("gitux-not-a-repo-{}", std::process::id()));
    std::fs::create_dir_all(&empty).unwrap();
    let env = Env { system_dark: true, scale: 2.0 };
    let mut s = State::load(empty.clone());
    assert!(s.repo.is_none());
    s.recent = vec![PathBuf::from("/nowhere/gone"), repo.0.clone()];
    let mut rt = Runtime::new(s, view, (1100.0, 700.0), env);
    rt.frame(0.0);
    let shown = |rt: &Runtime<State>, key: &str| {
      rt.elements()
        .iter()
        .any(|e| !e.exiting && e.key.as_deref() == Some(key))
    };
    for key in [
      "landing",
      "landing-open",
      "landing-clone",
      "landing-new",
      "landing-note"
    ] {
      assert!(shown(&rt, key), "{key} shows");
    }
    assert!(
      !shown(&rt, "sidebar") && !shown(&rt, "history"),
      "no empty sidebar or history"
    );
    assert!(
      !shown(&rt, "toolbar") && !shown(&rt, "tab-strip"),
      "no empty toolbar or tab row"
    );
    let note = rt
      .elements()
      .into_iter()
      .find(|e| e.key.as_deref() == Some("landing-note"))
      .and_then(|e| e.text)
      .unwrap();
    assert!(
      note.ends_with("isn't a git repository."),
      "a short note: {note}"
    );
    assert!(
      !shown(&rt, "landing-recent:/nowhere/gone"),
      "a vanished repository isn't offered"
    );
    press(&mut rt, &format!("landing-recent:{}", repo.0.display()));
    assert!(rt.state.repo.is_some(), "a recent repository opens");
    assert!(shown(&rt, "sidebar") && !shown(&rt, "landing"));
    std::fs::remove_dir_all(&empty).ok();
  }

  #[test]
  fn clicks_land_without_animating() {
    let s = here();
    let first = s.commits[0].id.clone();
    let env = Env { system_dark: true, scale: 2.0 };
    let mut rt = Runtime::new(s, view, (1100.0, 700.0), env);
    rt.frame(0.0);
    for key in [
      "nav:changes".to_owned(),
      "nav:history".to_owned(),
      format!("commit:{first}")
    ] {
      let n = frames_after_click(&mut rt, &key);
      // A spring runs ~18 frames; a virtual list mounting its rows and its
      // scroll bar measuring them take a few, more for a longer first diff.
      assert!(n <= 5, "{key} kept animating for {n} frames");
    }
  }

  #[test]
  fn clicking_a_commit_opens_its_details_and_arrows_move_the_selection() {
    let s = here();
    assert!(s.commits.len() >= 2, "this checkout has history");
    let first = s.commits[0].id.clone();
    let second = s.commits[1].id.clone();

    let env = Env { system_dark: true, scale: 2.0 };
    let mut rt = Runtime::new(s, view, (1100.0, 700.0), env);
    rt.frame(0.0);
    assert!(
      rt.find("detail").is_none(),
      "no pane until a commit is selected"
    );

    press(&mut rt, &format!("commit:{first}"));
    assert_eq!(rt.state.selected, Some(0));
    let Some(Ok(d)) = &rt.state.detail else {
      panic!("details read")
    };
    assert_eq!(d.id, first);
    assert!(rt.find("detail").is_some());

    rt.key(KeyEvent::from(Key::Down));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.selected, Some(1));
    let Some(Ok(d)) = &rt.state.detail else {
      panic!("details read")
    };
    assert_eq!(d.id, second);

    rt.key(KeyEvent::from(Key::Up));
    rt.key(KeyEvent::from(Key::Up));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.selected, Some(0), "clamped at the top");

    // The same three ways close it as close a blame's commit: the ×, Escape,
    // clicking again.
    press(&mut rt, "commit-close");
    assert!(rt.state.detail.is_none() && rt.state.selected.is_none());
    assert!(rt.find("detail").is_none());
    press(&mut rt, &format!("commit:{first}"));
    rt.on_key = Some(on_key);
    rt.key(KeyEvent::from(Key::Escape));
    rt.frame(1.0 / 60.0);
    assert!(rt.state.detail.is_none(), "Escape closes it");
    press(&mut rt, &format!("commit:{first}"));
    press(&mut rt, &format!("commit:{first}"));
    assert!(rt.state.detail.is_none(), "clicking it again closes it");
  }

  #[test]
  fn clicking_a_changed_file_shows_its_diff_and_clicking_again_hides_it() {
    let mut s = here();
    s.select(0);
    let Some(Ok(d)) = &s.detail else {
      panic!("details read")
    };
    let path = d.files[0].path.clone();

    let env = Env { system_dark: true, scale: 2.0 };
    let mut rt = Runtime::new(s, view, (1100.0, 700.0), env);
    rt.frame(0.0);
    assert!(rt.find("detail-info").is_none(), "Changes is the first tab");

    assert_eq!(
      rt.state.selected_file,
      Some(0),
      "the first file's diff opens"
    );
    assert_eq!(rt.state.diff.files().len(), 1);
    assert!(rt.state.diff_error.is_none());

    press(&mut rt, &format!("file:{path}"));
    assert_eq!(rt.state.selected_file, None);
    press(&mut rt, &format!("file:{path}"));
    assert_eq!(rt.state.selected_file, Some(0));

    // The Commit tab shows the message; File Tree lists the tree and shows a
    // file from it.
    press(&mut rt, "commit-tab:commit");
    assert!(rt.find("detail-info").is_some());
    press(&mut rt, "commit-tab:tree");
    assert!(
      rt.find("folder-row:tree:apps/gitux").is_some(),
      "folders start shut"
    );
    assert!(rt.find("folder-row:tree:apps/gitux/src").is_none());
    press(&mut rt, "folder-row:tree:apps/gitux");
    press(&mut rt, "tree-file:apps/gitux/Cargo.toml");
    assert_eq!(rt.state.tree_pick.as_deref(), Some("apps/gitux/Cargo.toml"));
    assert!(rt.find("line:0").is_some(), "the file's lines show");
  }

  /// A throwaway repository with one commit on `main`, a branch `other`, an
  /// edited file and an untracked one; removed on drop.
  struct Scratch(PathBuf);

  impl Scratch {
    fn new(name: &str) -> Self {
      let dir = std::env::temp_dir().join(format!("gitux-ui-{name}-{}", std::process::id()));
      std::fs::remove_dir_all(&dir).ok();
      std::fs::create_dir_all(&dir).unwrap();
      let s = Scratch(dir);
      s.git(&["init", "-q", "-b", "main"]);
      for (k, v) in [
        ("user.name", "Tester"),
        ("user.email", "t@example.com"),
        ("commit.gpgsign", "false")
      ] {
        s.git(&["config", k, v]);
      }
      std::fs::write(s.0.join("a.txt"), "one\n").unwrap();
      s.git(&["add", "-A"]);
      s.git(&["commit", "-q", "-m", "first"]);
      s.git(&["branch", "other"]);
      std::fs::write(s.0.join("a.txt"), "two\n").unwrap();
      std::fs::write(s.0.join("new.txt"), "hi\n").unwrap();
      s
    }

    fn git(&self, args: &[&str]) {
      let ok = std::process::Command::new("git")
        .args(args)
        .current_dir(&self.0)
        .status()
        .unwrap()
        .success();
      assert!(ok, "git {args:?}");
    }
  }

  impl Drop for Scratch {
    fn drop(&mut self) {
      std::fs::remove_dir_all(&self.0).ok();
    }
  }

  /// A 16-bit mono PCM WAV of `secs` of a sine at `hz`.
  fn wav(secs: f32, hz: f32) -> Vec<u8> {
    let rate = 8000u32;
    let n = (secs * rate as f32) as u32;
    let mut b = Vec::new();
    b.extend(b"RIFF");
    b.extend((36 + n * 2).to_le_bytes());
    b.extend(b"WAVEfmt ");
    b.extend(16u32.to_le_bytes());
    b.extend(1u16.to_le_bytes());
    b.extend(1u16.to_le_bytes());
    b.extend(rate.to_le_bytes());
    b.extend((rate * 2).to_le_bytes());
    b.extend(2u16.to_le_bytes());
    b.extend(16u16.to_le_bytes());
    b.extend(b"data");
    b.extend((n * 2).to_le_bytes());
    for i in 0..n {
      let v = (i as f32 / rate as f32 * hz * std::f32::consts::TAU).sin() * 20000.0;
      b.extend((v as i16).to_le_bytes());
    }
    b
  }

  #[test]
  fn a_changed_sound_shows_both_sides_decoded() {
    let repo = Scratch::new("sound");
    std::fs::write(repo.0.join("hit.wav"), wav(0.5, 440.0)).unwrap();
    repo.git(&["add", "hit.wav"]);
    repo.git(&["commit", "-q", "-m", "add"]);
    std::fs::write(repo.0.join("hit.wav"), wav(1.25, 330.0)).unwrap();
    repo.git(&["add", "hit.wav"]);
    repo.git(&["commit", "-q", "-m", "change"]);
    let mut s = State::load(repo.0.clone());
    s.select(0);
    let i = match &s.detail {
      Some(Ok(d)) => d.files.iter().position(|f| f.path == "hit.wav").unwrap(),
      _ => panic!("no commit detail")
    };
    if s.selected_file != Some(i) {
      s.toggle_file(i);
    }
    assert_eq!(s.selected_file, Some(i));
    let (Some(old), Some(new)) = s.diff_sounds.clone().expect("a sound diff") else {
      panic!("both sides exist");
    };
    let read = |slot: &media::Slot| {
      for _ in 0..200 {
        if let Some(r) = slot.lock().unwrap().clone() {
          return r.unwrap();
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
      }
      panic!("never decoded");
    };
    let (a, b) = (read(&old), read(&new));
    assert_eq!(a.clip.duration().as_millis(), 500);
    assert_eq!(b.clip.duration().as_millis(), 1250);
    assert!(
      b.peaks.iter().all(|p| (0.5..=0.7).contains(p)),
      "{:?}",
      &b.peaks[..4]
    );
    assert!(s.diff_images.is_none(), "not an image");
  }

  #[test]
  fn several_working_tree_files_select_and_stage_together() {
    let repo = Scratch::new("multi");
    for name in ["b.txt", "c.txt", "d.txt"] {
      std::fs::write(repo.0.join(name), "x\n").unwrap();
    }
    let env = Env { system_dark: true, scale: 2.0 };
    let mut rt = Runtime::new(State::load(repo.0.clone()), view, (1100.0, 700.0), env);
    rt.frame(0.0);
    press(&mut rt, "nav:changes");
    let names = |v: &[String]| v.join(" ");
    let (plain, ctrl, shift) = (
      rune::Mods::default(),
      rune::Mods { ctrl: true, cmd: true, ..Default::default() },
      rune::Mods { shift: true, ..Default::default() }
    );

    press(&mut rt, "unstaged:a.txt");
    rt.update(|s, _| s.click_change(Side::Unstaged, "c.txt", shift));
    assert_eq!(
      names(&rt.state.targets(Side::Unstaged, "b.txt")),
      "a.txt b.txt c.txt",
      "Shift takes the run from the anchor"
    );
    assert_eq!(
      rt.state.selected_change,
      Some((Side::Unstaged, "a.txt".into())),
      "the anchor keeps its diff"
    );
    rt.update(|s, _| s.click_change(Side::Unstaged, "b.txt", ctrl));
    assert_eq!(
      names(&rt.state.targets(Side::Unstaged, "a.txt")),
      "a.txt c.txt",
      "Ctrl takes one out"
    );
    rt.update(|s, _| s.click_change(Side::Unstaged, "new.txt", ctrl));
    assert_eq!(
      names(&rt.state.targets(Side::Unstaged, "a.txt")),
      "a.txt c.txt new.txt",
      "Ctrl adds one"
    );
    assert_eq!(
      rt.state.selected_change,
      Some((Side::Unstaged, "new.txt".into())),
      "and shows it"
    );
    rt.frame(1.0 / 60.0);
    let picked: Vec<String> = rt
      .elements()
      .into_iter()
      .filter_map(|e| e.key)
      .filter(|k| {
        k.starts_with("unstaged:") && rt.state.is_picked(Side::Unstaged, &k["unstaged:".len()..])
      })
      .collect();
    assert_eq!(picked.len(), 3, "three rows draw selected");

    // The menu speaks for the selection; staging from one row stages them all.
    right_click(&mut rt, "unstaged:c.txt");
    let says = |rt: &Runtime<State>, words: &str| {
      rt.elements()
        .iter()
        .any(|e| !e.exiting && e.text.as_deref() == Some(words))
    };
    assert!(
      says(&rt, "Stage 3 Files") && says(&rt, "Discard 3 Files…"),
      "the menu counts the selection"
    );
    rt.update(|s, _| {
      s.file_view.menu = None;
      s.toggle_stage(Side::Unstaged, "c.txt");
    });
    let staged: Vec<String> = rt
      .state
      .status
      .staged
      .iter()
      .map(|f| f.path.clone())
      .collect();
    assert_eq!(names(&staged), "a.txt c.txt new.txt");
    assert_eq!(rt.state.status.unstaged.len(), 2, "b and d stay");
    assert_eq!(
      names(&rt.state.targets(Side::Staged, "a.txt")),
      "a.txt c.txt new.txt",
      "the selection follows them across"
    );

    // A plain click on one of them narrows to it; a plain click on it again
    // clears it.
    rt.update(|s, _| s.click_change(Side::Staged, "c.txt", plain));
    assert_eq!(names(&rt.state.targets(Side::Staged, "a.txt")), "a.txt");
    assert!(
      rt.state.is_picked(Side::Staged, "c.txt") && !rt.state.is_picked(Side::Staged, "a.txt")
    );
    rt.update(|s, _| s.click_change(Side::Staged, "c.txt", plain));
    assert!(rt.state.selected_change.is_none());

    // Discard asks about the whole selection.
    rt.update(|s, _| {
      s.click_change(Side::Unstaged, "b.txt", plain);
      s.click_change(Side::Unstaged, "d.txt", ctrl);
      s.ask_discard(Some("b.txt"));
    });
    let Some(crate::confirm::Confirm::Discard(files)) = &rt.state.confirm else {
      panic!("asks to discard")
    };
    assert_eq!(files.len(), 2);
  }

  #[test]
  fn stage_a_file_and_commit_it_from_the_local_changes_page() {
    let repo = Scratch::new("commit");
    let env = Env { system_dark: true, scale: 2.0 };
    let mut rt = Runtime::new(State::load(repo.0.clone()), view, (1100.0, 700.0), env);
    rt.frame(0.0);

    press(&mut rt, "nav:changes");
    assert_eq!(rt.state.page, Page::Changes);
    assert_eq!(rt.state.status.unstaged.len(), 2);

    press(&mut rt, "unstaged:a.txt");
    assert_eq!(
      rt.state.selected_change,
      Some((Side::Unstaged, "a.txt".into()))
    );
    assert_eq!(rt.state.diff.files().len(), 1);

    press(&mut rt, "unstaged-action:a.txt");
    assert_eq!(
      rt.state
        .status
        .staged
        .iter()
        .map(|f| f.path.as_str())
        .collect::<Vec<_>>(),
      ["a.txt"]
    );
    assert_eq!(
      rt.state.selected_change,
      Some((Side::Staged, "a.txt".into())),
      "the selection follows the file"
    );

    press(&mut rt, "commit");
    assert!(rt.state.notice.is_some(), "an empty message is refused");
    assert_eq!(rt.state.commits.len(), 1);

    rt.update(|s, _| s.commit_message = TextEdit::new("second"));
    rt.frame(1.0 / 60.0);
    press(&mut rt, "commit");
    assert_eq!(rt.state.notice, None);
    assert_eq!(rt.state.commits.len(), 2);
    assert_eq!(rt.state.commits[0].summary, "second");
    assert!(rt.state.status.staged.is_empty());
    assert_eq!(rt.state.status.unstaged.len(), 1, "new.txt stays unstaged");
    assert!(rt.state.commit_message.text.is_empty());
  }

  #[test]
  fn double_clicking_a_branch_checks_it_out_and_failures_show_a_notice() {
    let repo = Scratch::new("checkout");
    std::fs::write(repo.0.join("a.txt"), "one\n").unwrap(); // clean apart from new.txt
    let env = Env { system_dark: true, scale: 2.0 };
    let mut rt = Runtime::new(State::load(repo.0.clone()), view, (1100.0, 700.0), env);
    rt.frame(0.0);

    let (x, y) = rt.find("branch:other").unwrap();
    for _ in 0..2 {
      rt.pointer_down(x, y);
      rt.pointer_up(x, y);
    }
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.head.as_deref(), Some("other"));
    assert_eq!(rt.state.notice, None);

    rt.update(|s, _| {
      s.run(|r| r.checkout("no-such-branch"));
    });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.notice.is_some());
    assert!(rt.find("notice").is_some());
    // Explained in plain words over git's own message.
    assert!(rt.find("notice-title").is_some());
    // Show Log opens the failures, with the switch among them.
    press(&mut rt, "notice-log");
    assert_eq!(rt.state.notice, None);
    let a = rt.state.activity.as_ref().expect("the log opens");
    assert_eq!(a.show, activity::Show::Failed);
    assert!(
      activity::shown(a, gitux_log::entries())
        .iter()
        .any(|e| e.command.contains("no-such-branch"))
    );
    rt.update(|s, _| {
      s.activity = None;
      s.run(|r| r.checkout("no-such-branch"));
    });
    rt.frame(1.0 / 60.0);
    press(&mut rt, "notice-dismiss");
    assert_eq!(rt.state.notice, None, "Dismiss clears it");
  }

  #[test]
  fn edits_made_outside_gitux_show_up_without_a_click() {
    let repo = Scratch::new("watch");
    let mut s = State::load(repo.0.clone());
    let waker: Waker = std::sync::Arc::new(|| {});
    s.watch(waker);
    assert!(s.notice.is_none(), "{:?}", s.notice);
    assert_eq!(s.status.unstaged.len(), 2);

    std::fs::write(repo.0.join("third.txt"), "x\n").unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while s.status.unstaged.len() != 3 {
      assert!(
        std::time::Instant::now() < deadline,
        "the watcher never reread the repository"
      );
      s.poll();
      std::thread::sleep(Duration::from_millis(50));
    }

    // A commit from the command line moves HEAD; the history follows.
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-q", "-m", "from the terminal"]);
    while s.commits.first().map(|c| c.summary.as_str()) != Some("from the terminal") {
      assert!(
        std::time::Instant::now() < deadline,
        "the commit never showed up"
      );
      s.poll();
      std::thread::sleep(Duration::from_millis(50));
    }
    assert!(s.status.is_clean());
  }

  #[test]
  fn new_branch_bar_creates_and_checks_out_a_branch() {
    let repo = Scratch::new("newbranch");
    let env = Env { system_dark: true, scale: 2.0 };
    let mut rt = Runtime::new(State::load(repo.0.clone()), view, (1100.0, 700.0), env);
    rt.frame(0.0);

    press(&mut rt, "branch-switcher");
    press(&mut rt, "pick-new-branch");
    assert!(rt.find("new-branch-bar").is_some());
    rt.key(KeyEvent::from(Key::Text("feature/x".into())));
    for _ in 0..5 {
      rt.frame(1.0 / 60.0);
    }
    assert_eq!(
      rt.state.new_branch.as_ref().map(|e| e.text.as_str()),
      Some("feature/x"),
      "the field has focus"
    );
    press(&mut rt, "new-branch-create");
    assert_eq!(rt.state.notice, None);
    assert_eq!(rt.state.head.as_deref(), Some("feature/x"));
    assert!(rt.state.new_branch.is_none(), "the bar closes");
    assert!(rt.find("branch:feature/x").is_some());
  }

  #[test]
  fn a_branch_context_menu_merges_and_deletes() {
    let repo = Scratch::new("menu");
    repo.git(&["checkout", "-q", "other"]);
    std::fs::write(repo.0.join("o.txt"), "o\n").unwrap();
    repo.git(&["add", "o.txt"]);
    repo.git(&["commit", "-q", "-m", "on other"]);
    repo.git(&["checkout", "-q", "main"]);
    let env = Env { system_dark: true, scale: 2.0 };
    let mut rt = Runtime::new(State::load(repo.0.clone()), view, (1100.0, 700.0), env);
    rt.frame(0.0);

    // Clicking a branch jumps to its commit.
    press(&mut rt, "branch:other");
    let at = rt
      .state
      .selected
      .map(|i| rt.state.commits[i].summary.clone());
    assert_eq!(at.as_deref(), Some("on other"));

    let open_menu = |rt: &mut Runtime<State>| {
      let (x, y) = rt.find("branch:other").unwrap();
      rt.secondary_down(x, y);
      rt.secondary_up(x, y);
      for _ in 0..30 {
        rt.frame(1.0 / 60.0);
      }
    };
    open_menu(&mut rt);
    assert!(rt.state.branch_menu.is_some());
    press(&mut rt, "menu:merge");
    assert_eq!(rt.state.notice, None);
    assert!(rt.state.branch_menu.is_none());
    let main = rt
      .state
      .commits
      .iter()
      .find(|c| c.labels.iter().any(|l| l.name == "main"))
      .unwrap();
    assert_eq!(main.summary, "on other", "main fast-forwarded to other");

    open_menu(&mut rt);
    press(&mut rt, "menu:delete");
    assert_eq!(rt.state.notice, None);
    assert!(rt.state.branches.iter().all(|b| b.name != "other"));
    assert!(rt.find("branch:other").is_none());
  }

  #[test]
  fn push_runs_in_the_background_and_publishes_the_branch() {
    let repo = Scratch::new("push");
    let bare = repo.0.with_extension("bare");
    std::fs::remove_dir_all(&bare).ok();
    repo.git(&["init", "-q", "--bare", bare.to_str().unwrap()]);
    repo.git(&["remote", "add", "origin", bare.to_str().unwrap()]);

    let env = Env { system_dark: true, scale: 2.0 };
    let mut rt = Runtime::new(State::load(repo.0.clone()), view, (1100.0, 700.0), env);
    rt.frame(0.0);
    press(&mut rt, "op:push");
    press(&mut rt, "push-go");
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while rt.state.op.is_some() {
      assert!(std::time::Instant::now() < deadline, "push never finished");
      rt.update(|s, _| {
        s.poll();
      });
      std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(rt.state.notice, None);
    assert_eq!(
      rt.state.remotes,
      ["origin/main"],
      "the first push sets an upstream on origin"
    );
    let pushed = std::process::Command::new("git")
      .args([
        "--git-dir",
        bare.to_str().unwrap(),
        "rev-parse",
        "--verify",
        "-q",
        "refs/heads/main"
      ])
      .status()
      .unwrap();
    assert!(pushed.success());
    std::fs::remove_dir_all(&bare).ok();
  }

  fn right_click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap();
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    for _ in 0..30 {
      rt.frame(1.0 / 60.0);
    }
  }

  #[test]
  fn stash_from_the_toolbar_then_pop_and_drop_from_the_sidebar() {
    let repo = Scratch::new("stash");
    let env = Env { system_dark: true, scale: 2.0 };
    let mut rt = Runtime::new(State::load(repo.0.clone()), view, (1100.0, 700.0), env);
    rt.frame(0.0);

    press(&mut rt, "repo-actions");
    press(&mut rt, "action:stash");
    assert!(!rt.state.actions_menu, "the menu closes");
    assert!(rt.find("stash-bar").is_some());
    rt.key(KeyEvent::from(Key::Text("halfway".into())));
    for _ in 0..5 {
      rt.frame(1.0 / 60.0);
    }
    press(&mut rt, "stash-save");
    assert_eq!(rt.state.notice, None);
    assert!(rt.state.status.is_clean(), "everything went into the stash");
    assert!(rt.state.stash_message.is_none(), "the bar closes");
    assert_eq!(rt.state.stashes.len(), 1);
    assert!(rt.state.stashes[0].message.ends_with("halfway"));

    // Clicking the stash shows its changes in the commit panel; clicking again
    // closes them.
    press(&mut rt, "stash:0");
    assert_eq!(rt.state.shown_stash, Some(0));
    let Some(Ok(d)) = &rt.state.detail else {
      panic!("the stash's changes read")
    };
    assert!(
      d.files.iter().any(|f| f.path == "a.txt"),
      "the stashed edit shows"
    );
    assert!(rt.find("detail").is_some());
    press(&mut rt, "stash:0");
    assert!(rt.state.shown_stash.is_none() && rt.state.detail.is_none());

    right_click(&mut rt, "stash:0");
    press(&mut rt, "menu:stash-pop");
    assert_eq!(rt.state.notice, None);
    assert!(rt.state.stashes.is_empty());
    assert_eq!(rt.state.status.unstaged.len(), 2, "the changes are back");

    rt.update(|s, _| {
      s.stash_message = Some(TextEdit::default());
      s.stash();
    });
    rt.frame(1.0 / 60.0);
    right_click(&mut rt, "stash:0");
    press(&mut rt, "menu:stash-drop");
    assert!(rt.state.confirm.is_some(), "dropping asks first");
    assert_eq!(rt.state.stashes.len(), 1);
    press(&mut rt, "confirm-cancel");
    assert!(rt.state.confirm.is_none());
    assert_eq!(rt.state.stashes.len(), 1, "cancel keeps it");

    right_click(&mut rt, "stash:0");
    press(&mut rt, "menu:stash-drop");
    press(&mut rt, "confirm-ok");
    assert!(rt.state.stashes.is_empty());
  }

  #[test]
  fn discarding_asks_first_then_throws_away_unstaged_changes() {
    let repo = Scratch::new("discard");
    let env = Env { system_dark: true, scale: 2.0 };
    let mut rt = Runtime::new(State::load(repo.0.clone()), view, (1100.0, 700.0), env);
    rt.frame(0.0);
    press(&mut rt, "nav:changes");

    right_click(&mut rt, "unstaged:a.txt");
    assert!(rt.state.file_view.menu.is_some());
    press(&mut rt, "menu:discard");
    assert!(matches!(&rt.state.confirm, Some(confirm::Confirm::Discard(f)) if f.len() == 1));
    press(&mut rt, "confirm-ok");
    assert_eq!(rt.state.notice, None);
    assert_eq!(
      std::fs::read_to_string(repo.0.join("a.txt")).unwrap(),
      "one\n"
    );
    assert_eq!(
      rt.state
        .status
        .unstaged
        .iter()
        .map(|f| f.path.as_str())
        .collect::<Vec<_>>(),
      ["new.txt"]
    );

    press(&mut rt, "discard-all");
    press(&mut rt, "confirm-ok");
    assert!(
      !repo.0.join("new.txt").exists(),
      "untracked files are deleted"
    );
    assert!(rt.state.status.is_clean());
  }

  #[test]
  fn amend_prefills_the_last_message_and_rewrites_head() {
    let repo = Scratch::new("amend");
    let env = Env { system_dark: true, scale: 2.0 };
    let mut rt = Runtime::new(State::load(repo.0.clone()), view, (1100.0, 700.0), env);
    rt.frame(0.0);
    press(&mut rt, "nav:changes");

    press(&mut rt, "amend");
    assert!(rt.state.amend);
    assert_eq!(rt.state.commit_message.text, "first");
    press(&mut rt, "amend");
    assert!(!rt.state.amend);
    assert_eq!(
      rt.state.commit_message.text, "",
      "an untouched message goes away with amend"
    );

    press(&mut rt, "unstaged-action:a.txt");
    press(&mut rt, "amend");
    rt.update(|s, _| s.commit_message.text = "first, fixed".into());
    rt.frame(1.0 / 60.0);
    press(&mut rt, "commit");
    assert_eq!(rt.state.notice, None);
    assert!(!rt.state.amend, "amend turns off after committing");
    let main: Vec<_> = rt
      .state
      .commits
      .iter()
      .filter(|c| c.labels.iter().any(|l| l.name == "main"))
      .collect();
    assert_eq!(main[0].summary, "first, fixed");
    assert!(main[0].parents.is_empty(), "replaced, not stacked on top");
  }

  #[test]
  fn search_filters_the_history_and_arrows_walk_the_matches() {
    let repo = Scratch::new("search");
    repo.git(&["commit", "-q", "-am", "Tweak the parser"]);
    repo.git(&["commit", "-q", "--allow-empty", "-m", "Unrelated"]);
    repo.git(&["commit", "-q", "--allow-empty", "-m", "Parser speedup"]);
    let env = Env { system_dark: true, scale: 2.0 };
    let mut rt = Runtime::new(State::load(repo.0.clone()), view, (1100.0, 700.0), env);
    rt.frame(0.0);
    assert_eq!(rt.state.commits.len(), 4);

    press(&mut rt, "search");
    rt.key(KeyEvent::from(Key::Text("PARSER".into())));
    for _ in 0..5 {
      rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.search.text, "PARSER", "the field has focus");
    let shown: Vec<_> = rt
      .state
      .visible()
      .iter()
      .map(|&i| rt.state.commits[i].summary.clone())
      .collect();
    assert_eq!(
      shown,
      ["Parser speedup", "Tweak the parser"],
      "case is ignored"
    );
    let unrelated = rt
      .state
      .commits
      .iter()
      .find(|c| c.summary == "Unrelated")
      .unwrap()
      .id
      .clone();
    assert!(
      rt.find(&format!("commit:{unrelated}")).is_none(),
      "non-matches are hidden"
    );

    rt.key(KeyEvent::from(Key::Down));
    rt.key(KeyEvent::from(Key::Down));
    rt.frame(1.0 / 60.0);
    let selected = rt
      .state
      .selected
      .map(|i| rt.state.commits[i].summary.as_str());
    assert_eq!(
      selected,
      Some("Tweak the parser"),
      "the second match, skipping Unrelated"
    );

    rt.update(|s, _| s.search.text = "speedup main".into());
    assert_eq!(rt.state.visible().len(), 1, "ref names match too");

    rt.key(KeyEvent::from(Key::Escape));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.search.text, "");
    assert_eq!(rt.state.visible().len(), 4);
  }

  #[test]
  fn panels_close_the_same_ways_and_navigation_leaves_the_file_view() {
    let repo = Scratch::new("sweep");
    std::fs::write(repo.0.join("staged.txt"), "s\n").unwrap();
    repo.git(&["add", "staged.txt"]);
    let env = Env { system_dark: true, scale: 2.0 };
    let mut rt = Runtime::new(State::load(repo.0.clone()), view, (1100.0, 700.0), env);
    rt.on_key = Some(on_key);
    rt.frame(0.0);
    let esc = |rt: &mut Runtime<State>| {
      rt.key(KeyEvent::from(Key::Escape));
      rt.frame(1.0 / 60.0);
    };

    // A local change's diff closes on a second click, and on Escape.
    press(&mut rt, "nav:changes");
    press(&mut rt, "unstaged:a.txt");
    assert!(rt.state.selected_change.is_some());
    press(&mut rt, "unstaged:a.txt");
    assert!(rt.state.selected_change.is_none() && rt.state.diff.files().is_empty());
    press(&mut rt, "unstaged:a.txt");
    esc(&mut rt);
    assert!(rt.state.selected_change.is_none());

    // Staged rows can be unstaged from their menu.
    right_click(&mut rt, "staged:staged.txt");
    press(&mut rt, "menu:unstage");
    assert!(
      rt.state
        .status
        .unstaged
        .iter()
        .any(|f| f.path == "staged.txt")
    );

    // The sidebar leaves an open file view.
    rt.update(|s, _| s.open_file_view("a.txt", file_view::FileTab::History));
    rt.frame(1.0 / 60.0);
    press(&mut rt, "nav:history");
    assert!(
      !rt.state.file_view.is_open(),
      "All Commits shows the history"
    );

    // The Push shortcut opens its options, and Escape closes them.
    rt.update(|s, _| s.toggle_popover(refs_menu::popover_for(RemoteOp::Push)));
    rt.frame(1.0 / 60.0);
    assert!(rt.state.refs_ui.popover.is_some());
    esc(&mut rt);
    assert!(rt.state.refs_ui.popover.is_none());
  }

  #[test]
  fn switching_files_starts_the_next_diff_at_its_top() {
    let repo = Scratch::new("diffscroll");
    let long: String = (1..=400)
      .map(|i| format!("long {i} {}\n", "word ".repeat(80)))
      .collect();
    std::fs::write(repo.0.join("long.txt"), &long).unwrap();
    std::fs::write(repo.0.join("short.txt"), "s1\ns2\n").unwrap();
    repo.git(&["add", "-A"]);
    repo.git(&["commit", "-q", "-m", "files"]);
    std::fs::write(repo.0.join("long.txt"), long.replace("long ", "LONG ")).unwrap();
    std::fs::write(repo.0.join("short.txt"), "s1\nS2\n").unwrap();
    let env = Env { system_dark: true, scale: 2.0 };
    let mut st = State::load(repo.0.clone());
    st.settings.diff.wrap = true;
    let mut rt = Runtime::new(st, view, (1100.0, 700.0), env);
    rt.frame(0.0);
    press(&mut rt, "nav:changes");
    press(&mut rt, "unstaged:long.txt");
    // Scrolled down the long, wrapped diff.
    let (x, y) = rt.find("file-header").unwrap();
    for _ in 0..10 {
      rt.wheel(x + 100.0, y + 200.0, 400.0);
      rt.frame(1.0 / 60.0);
    }
    for _ in 0..60 {
      rt.frame(1.0 / 60.0);
    }
    let (sx, sy) = rt.find("unstaged:short.txt").unwrap();
    rt.pointer_down(sx, sy);
    rt.pointer_up(sx, sy);
    rt.frame(1.0 / 60.0);
    // The first code row's top, on the first frame and once everything has
    // settled.
    let first_row = |rt: &Runtime<State>| {
      rt.elements()
        .into_iter()
        .filter(|e| {
          !e.exiting &&
            e.key
              .as_deref()
              .is_some_and(|k| k.starts_with("df0.") && k != "df0")
        })
        .map(|e| e.rect[1])
        .fold(f32::MAX, f32::min)
    };
    let at_once = first_row(&rt);
    for _ in 0..30 {
      rt.frame(1.0 / 60.0);
    }
    assert_eq!(
      at_once,
      first_row(&rt),
      "the new diff draws in place on its first frame, with no jump"
    );
  }

  #[test]
  fn the_sidebar_filter_narrows_every_section() {
    let repo = Scratch::new("sidefilter");
    repo.git(&["tag", "v1"]);
    let env = Env { system_dark: true, scale: 2.0 };
    let mut rt = Runtime::new(State::load(repo.0.clone()), view, (1100.0, 700.0), env);
    rt.on_key = Some(on_key);
    rt.frame(0.0);
    assert!(
      rt.find("branch:main").is_some() &&
        rt.find("branch:other").is_some() &&
        rt.find("tag:v1").is_some()
    );
    rt.update(|s, _| s.sidebar_filter = TextEdit::new("OTH"));
    rt.frame(1.0 / 60.0);
    assert!(rt.find("branch:other").is_some(), "matches ignore case");
    assert!(rt.find("branch:main").is_none());
    assert!(
      rt.find("section:Tags").is_none(),
      "a section with no match hides"
    );
    press(&mut rt, "sidebar-filter-clear");
    assert!(rt.find("branch:main").is_some() && rt.find("tag:v1").is_some());
  }

  #[test]
  fn ignoring_a_file_offers_patterns_previews_and_adds_one() {
    let repo = Scratch::new("ignoreui");
    std::fs::create_dir_all(repo.0.join("logs")).unwrap();
    std::fs::write(repo.0.join("logs/run.log"), "x").unwrap();
    std::fs::write(repo.0.join("logs/old.log"), "x").unwrap();
    let env = Env { system_dark: true, scale: 2.0 };
    let mut rt = Runtime::new(State::load(repo.0.clone()), view, (1100.0, 700.0), env);
    rt.on_key = Some(on_key);
    rt.frame(0.0);
    press(&mut rt, "nav:changes");
    right_click(&mut rt, "unstaged:new.txt");
    press(&mut rt, "menu:ignore");
    let d = rt.state.ignore.as_ref().expect("the dialog opens");
    assert_eq!(d.pattern.text, "/new.txt", "the narrowest pattern first");

    // Picking "every .txt file" previews the untracked .txt files.
    press(&mut rt, "ignore-option:1");
    let d = rt.state.ignore.as_ref().unwrap();
    assert_eq!(d.pattern.text, "*.txt");
    assert!(
      d.preview
        .borrow()
        .cached(&d.pattern.text)
        .unwrap()
        .as_ref()
        .unwrap()
        .0
        .iter()
        .any(|p| p == "new.txt")
    );
    assert!(
      d.preview
        .borrow()
        .cached(&d.pattern.text)
        .unwrap()
        .as_ref()
        .unwrap()
        .1
        .iter()
        .any(|p| p == "a.txt"),
      "the tracked a.txt is listed apart"
    );

    // Escape closes it; reopened, adding writes .gitignore and the file leaves
    // the list.
    rt.key(KeyEvent::from(Key::Escape));
    rt.frame(1.0 / 60.0);
    assert!(rt.state.ignore.is_none());
    right_click(&mut rt, "unstaged:new.txt");
    press(&mut rt, "menu:ignore");
    press(&mut rt, "ignore-add");
    assert!(rt.state.ignore.is_none());
    assert_eq!(
      std::fs::read_to_string(repo.0.join(".gitignore")).unwrap(),
      "/new.txt\n"
    );
    assert!(rt.state.status.unstaged.iter().all(|f| f.path != "new.txt"));
  }

  #[test]
  fn manage_git_ignore_lists_and_removes_existing_patterns() {
    let repo = Scratch::new("ignorelist");
    std::fs::write(repo.0.join(".gitignore"), "# built\n/target/\n*.log\n").unwrap();
    std::fs::write(repo.0.join("run.log"), "x").unwrap();
    let env = Env { system_dark: true, scale: 2.0 };
    let mut rt = Runtime::new(State::load(repo.0.clone()), view, (1100.0, 760.0), env);
    rt.frame(0.0);
    rt.update(|s, _| s.open_ignore(None));
    rt.frame(1.0 / 60.0);
    let d = rt.state.ignore.as_ref().unwrap();
    assert_eq!(d.current(), ["/target/", "*.log"]);
    assert!(rt.find("ignore-entry:1").is_some());

    // A click previews what the pattern hides.
    press(&mut rt, "ignore-entry:1");
    let d = rt.state.ignore.as_ref().unwrap();
    assert_eq!(d.pattern.text, "*.log");
    assert!(
      d.preview
        .borrow()
        .cached(&d.pattern.text)
        .unwrap()
        .as_ref()
        .unwrap()
        .0
        .iter()
        .any(|p| p == "run.log")
    );

    // Its bin takes it out of the file, comments kept; run.log shows again.
    press(&mut rt, "ignore-remove:1");
    assert_eq!(rt.state.ignore.as_ref().unwrap().current(), ["/target/"]);
    assert_eq!(
      std::fs::read_to_string(repo.0.join(".gitignore")).unwrap(),
      "# built\n/target/\n"
    );
    assert!(rt.state.status.unstaged.iter().any(|f| f.path == "run.log"));

    // The exclude side lists its own file.
    press(&mut rt, "ignore-target:exclude");
    assert!(rt.state.ignore.as_ref().unwrap().current().is_empty());
  }

  #[test]
  fn the_diff_bar_steps_through_changes_and_changes_how_the_diff_reads() {
    let repo = Scratch::new("diffbar");
    let body: String = (1..=60).map(|i| format!("line {i}\n")).collect();
    std::fs::write(repo.0.join("a.txt"), &body).unwrap();
    repo.git(&["commit", "-q", "-am", "lines"]);
    let changed = body
      .replace("line 5\n", "line five\n")
      .replace("line 40\n", "    line 40\n");
    std::fs::write(repo.0.join("a.txt"), changed).unwrap();
    let env = Env { system_dark: true, scale: 2.0 };
    let mut rt = Runtime::new(State::load(repo.0.clone()), view, (1100.0, 700.0), env);
    let board = rune::clipboard::memory();
    rt.use_clipboard(&board);
    rt.frame(0.0);
    press(&mut rt, "nav:changes");
    press(&mut rt, "unstaged:a.txt");
    assert!(rt.find("diff-nav-count").is_some());

    press(&mut rt, "diff-next");
    assert_eq!(rt.state.diff_nav, Some(0));
    press(&mut rt, "diff-next");
    press(&mut rt, "diff-next");
    assert_eq!(
      rt.state.diff_nav,
      Some(0),
      "wraps round after the last change"
    );
    press(&mut rt, "diff-prev");
    assert_eq!(rt.state.diff_nav, Some(1));

    // Ignoring whitespace drops the reindented line, leaving one change.
    press(&mut rt, "diff-ws");
    assert!(rt.state.settings.diff.ignore_whitespace);
    assert_eq!(
      diff_tools::change_starts(&rt.state.diff.files()[0]).len(),
      1
    );
    press(&mut rt, "diff-ws");
    assert_eq!(
      diff_tools::change_starts(&rt.state.diff.files()[0]).len(),
      2
    );

    press(&mut rt, "diff-wrap");
    assert!(rt.state.settings.diff.wrap && rt.state.diff.wrap());

    press(&mut rt, "diff-context");
    press(&mut rt, "diff-context:10");
    assert_eq!(rt.state.settings.diff.context, 10);
    assert!(!rt.state.diff_context_menu);
    let first = &rt.state.diff.files()[0].hunks[0];
    assert_eq!(
      first.lines.first().and_then(|l| l.new),
      Some(1),
      "ten lines of context reach the top"
    );

    // Copy takes the selected lines' code alone; the header stages the whole
    // file.
    rt.update(|s, _| {
      use rune_kit::diff::{LineRange, LineRef, Side as DiffSide};
      s.diff.set_selection(Some(LineRange {
        file: 0,
        start: LineRef::new(DiffSide::New, 5),
        end: LineRef::new(DiffSide::New, 6)
      }));
    });
    rt.frame(2.0);
    press(&mut rt, "copy-lines");
    assert_eq!(
      board.text().as_deref().map(String::as_str),
      Some("line five\nline 6")
    );
    press(&mut rt, "header-stage");
    assert!(rt.state.status.staged.iter().any(|f| f.path == "a.txt"));
  }

  #[test]
  fn selected_lines_stage_unstage_and_discard_on_their_own() {
    use rune_kit::diff::{LineRange, LineRef, Side as DiffSide};
    let repo = Scratch::new("lines");
    std::fs::write(repo.0.join("a.txt"), "a\nb\nc\nd\ne\nf\ng\nh\n").unwrap();
    repo.git(&["commit", "-q", "-am", "letters"]);
    std::fs::write(repo.0.join("a.txt"), "a\nB\nc\nd\ne\nf\ng\nH\n").unwrap();
    let env = Env { system_dark: true, scale: 2.0 };
    let mut rt = Runtime::new(State::load(repo.0.clone()), view, (1100.0, 700.0), env);
    rt.frame(0.0);
    press(&mut rt, "nav:changes");
    press(&mut rt, "unstaged:a.txt");
    let pick = |old: u32, new: u32| {
      Some(LineRange {
        file: 0,
        start: LineRef::new(DiffSide::Old, old),
        end: LineRef::new(DiffSide::New, new)
      })
    };
    let index = |repo: &Scratch| {
      let out = std::process::Command::new("git")
        .args(["show", ":a.txt"])
        .current_dir(&repo.0)
        .output()
        .unwrap();
      String::from_utf8(out.stdout).unwrap()
    };

    rt.update(|s, _| s.diff.set_selection(pick(2, 2)));
    for _ in 0..30 {
      rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.selected_changes(), 2, "b and B");
    press(&mut rt, "stage-lines");
    assert_eq!(rt.state.notice, None);
    assert_eq!(
      index(&repo),
      "a\nB\nc\nd\ne\nf\ng\nh\n",
      "only the first change is staged"
    );
    assert_eq!(
      std::fs::read_to_string(repo.0.join("a.txt")).unwrap(),
      "a\nB\nc\nd\ne\nf\ng\nH\n"
    );

    press(&mut rt, "staged:a.txt");
    rt.update(|s, _| s.diff.set_selection(pick(2, 2)));
    for _ in 0..30 {
      rt.frame(1.0 / 60.0);
    }
    press(&mut rt, "unstage-lines");
    assert_eq!(index(&repo), "a\nb\nc\nd\ne\nf\ng\nh\n", "unstaged again");

    press(&mut rt, "unstaged:a.txt");
    rt.update(|s, _| s.diff.set_selection(pick(8, 8)));
    for _ in 0..30 {
      rt.frame(1.0 / 60.0);
    }
    press(&mut rt, "discard-lines");
    assert!(matches!(
      rt.state.confirm,
      Some(confirm::Confirm::DiscardLines(2))
    ));
    press(&mut rt, "confirm-ok");
    assert_eq!(
      std::fs::read_to_string(repo.0.join("a.txt")).unwrap(),
      "a\nB\nc\nd\ne\nf\ng\nh\n",
      "only H is undone"
    );
  }

  #[test]
  #[cfg(unix)]
  fn an_unreadable_folder_does_not_stop_watching() {
    use std::os::unix::fs::PermissionsExt;

    use notify::Watcher;
    let repo = Scratch::new("unreadable");
    let locked = repo.0.join("data/db");
    std::fs::create_dir_all(locked.join("inner")).unwrap();
    std::fs::write(repo.0.join(".gitignore"), "/data/\n").unwrap();
    let dirs = ["a", "m", "z", "src/deep"];
    for d in dirs {
      std::fs::create_dir_all(repo.0.join(d)).unwrap();
    }
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let unlock =
      || std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();

    let (tx, rx) = mpsc::channel();
    let mut w = notify::recommended_watcher(move |ev: notify::Result<notify::Event>| {
      if let Ok(ev) = ev {
        tx.send(ev.paths).ok();
      }
    })
    .unwrap();
    // A whole-tree watch fails on the locked folder, as it did on a container's
    // data directory.
    let mut probe = notify::recommended_watcher(|_: notify::Result<notify::Event>| {}).unwrap();
    if probe
      .watch(&repo.0, notify::RecursiveMode::Recursive)
      .is_ok()
    {
      // Running with the right to read anything (as root): nothing to show
      // here.
      unlock();
      return;
    }
    drop(probe);
    watch_tree(&mut w, &repo.0, &repo.0);
    for d in dirs {
      std::fs::write(repo.0.join(d).join("f.txt"), "x").unwrap();
    }
    let seen: Vec<_> =
      std::iter::from_fn(|| rx.recv_timeout(std::time::Duration::from_millis(500)).ok())
        .flatten()
        .collect();
    unlock();
    for d in dirs {
      assert!(
        seen.iter().any(|p| p.ends_with(format!("{d}/f.txt"))),
        "{d}/f.txt unseen: {seen:?}"
      );
    }
  }

  #[test]
  fn the_branch_switcher_checks_out_what_is_picked() {
    let repo = Scratch::new("picker");
    let env = Env { system_dark: true, scale: 2.0 };
    let mut rt = Runtime::new(State::load(repo.0.clone()), view, (1100.0, 700.0), env);
    rt.frame(0.0);
    assert_eq!(rt.state.head.as_deref(), Some("main"));

    press(&mut rt, "branch-switcher");
    assert!(rt.state.branch_picker.is_some());
    assert!(rt.find("pick-branch:main").is_some() && rt.find("pick-branch:other").is_some());
    press(&mut rt, "pick-branch:other");
    assert!(rt.state.branch_picker.is_none(), "picking closes the list");
    assert_eq!(rt.state.notice, None);
    assert_eq!(rt.state.head.as_deref(), Some("other"));

    press(&mut rt, "branch-switcher");
    rt.update(|s, _| s.branch_picker = Some(TextEdit::new("MAI")));
    rt.frame(1.0);
    assert!(
      rt.find("pick-branch:other").is_none(),
      "the filter hides what doesn't match"
    );
    press(&mut rt, "pick-new-branch");
    assert_eq!(
      rt.state.new_branch.as_ref().map(|e| e.text.as_str()),
      Some("MAI"),
      "New Branch starts from the filter"
    );
  }

  #[test]
  fn tree_mode_groups_folds_and_stages_folders() {
    let repo = Scratch::new("tree");
    for f in ["src/ui/view.rs", "src/ui/style.rs", "src/git.rs"] {
      let path = repo.0.join(f);
      std::fs::create_dir_all(path.parent().unwrap()).unwrap();
      std::fs::write(path, "x\n").unwrap();
    }
    let env = Env { system_dark: true, scale: 2.0 };
    let mut rt = Runtime::new(State::load(repo.0.clone()), view, (1100.0, 700.0), env);
    rt.update(|s, _| s.set_page(Page::Changes));
    rt.frame(0.0);
    assert!(
      rt.find("folder-row:unstaged:src").is_none(),
      "a flat list to start"
    );

    press(&mut rt, "file-mode");
    assert!(rt.state.widths.tree);
    assert!(rt.find("folder-row:unstaged:src").is_some());
    assert!(rt.find("folder-row:unstaged:src/ui").is_some());
    assert!(rt.find("unstaged:src/ui/view.rs").is_some());

    press(&mut rt, "folder-row:unstaged:src/ui");
    assert!(
      rt.find("unstaged:src/ui/view.rs").is_none(),
      "a folded folder hides its files"
    );
    assert!(rt.find("unstaged:src/git.rs").is_some());

    press(&mut rt, "unstaged-folder-action:src");
    let staged: Vec<&str> = rt
      .state
      .status
      .staged
      .iter()
      .map(|f| f.path.as_str())
      .collect();
    assert_eq!(
      staged,
      ["src/git.rs", "src/ui/style.rs", "src/ui/view.rs"],
      "the whole folder is staged"
    );
    assert!(
      rt.state
        .status
        .unstaged
        .iter()
        .all(|f| !f.path.starts_with("src/"))
    );
  }

  #[test]
  fn dragging_a_grip_resizes_its_pane() {
    let repo = Scratch::new("grip");
    let env = Env { system_dark: true, scale: 2.0 };
    let mut rt = Runtime::new(State::load(repo.0.clone()), view, (1100.0, 700.0), env);
    let mut now = 0.0;
    let mut drag = |rt: &mut Runtime<State>, key: &str, dx: f32| {
      let (x, y) = rt.find(key).expect(key);
      for (i, (px, down)) in [
        (x, false),
        (x, true),
        (x + dx / 2.0, true),
        (x + dx, true),
        (x + dx, false)
      ]
      .into_iter()
      .enumerate()
      {
        match i {
          0 => rt.pointer_move(px, y),
          1 => rt.pointer_down(px, y),
          _ if down => rt.pointer_move(px, y),
          _ => rt.pointer_up(px, y)
        }
        now += 16.0;
        rt.frame(now);
      }
    };
    rt.frame(0.0);
    let before = rt.state.widths.get(layout::Pane::Sidebar);
    let (x, _) = rt.find("grip:sidebar").expect("the sidebar has a grip");
    drag(&mut rt, "grip:sidebar", 60.0);
    assert_eq!(rt.state.widths.get(layout::Pane::Sidebar), before + 60.0);
    assert_eq!(
      rt.find("grip:sidebar").unwrap().0,
      x + 60.0,
      "the grip follows the pane's edge"
    );

    rt.update(|s, _| s.set_page(Page::Changes));
    rt.frame(500.0);
    drag(&mut rt, "grip:changes", -300.0);
    assert_eq!(
      rt.state.widths.get(layout::Pane::Changes),
      240.0,
      "no narrower than the least"
    );

    // The split between the unstaged and staged lists drags up and down.
    let before = rt.state.widths.get(layout::Pane::Staged);
    let (x, y0) = rt.find("grip:staged").expect("the staged list has a grip");
    rt.pointer_move(x, y0);
    rt.frame(600.0);
    rt.pointer_down(x, y0);
    rt.frame(616.0);
    rt.pointer_move(x, y0 - 40.0);
    rt.frame(632.0);
    rt.pointer_move(x, y0 - 80.0);
    rt.frame(648.0);
    rt.pointer_up(x, y0 - 80.0);
    rt.frame(664.0);
    assert_eq!(
      rt.state.widths.get(layout::Pane::Staged),
      before + 80.0,
      "dragging up makes the staged list taller"
    );
    assert_eq!(
      rt.find("grip:staged").unwrap().1,
      y0 - 80.0,
      "the grip follows"
    );

    // The commit box drags taller from its top edge, and the description fills
    // it.
    let height = |rt: &Runtime<State>| {
      rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("commit-body-well") && !e.exiting)
        .map(|e| e.rect[3])
    };
    let body_h = height(&rt).expect("the description");
    let before = rt.state.widths.get(layout::Pane::Commit);
    let (x, y0) = rt.find("grip:commit").expect("the commit box has a grip");
    rt.pointer_move(x, y0);
    rt.frame(700.0);
    rt.pointer_down(x, y0);
    rt.frame(716.0);
    rt.pointer_move(x, y0 - 30.0);
    rt.frame(732.0);
    rt.pointer_move(x, y0 - 60.0);
    rt.frame(748.0);
    rt.pointer_up(x, y0 - 60.0);
    rt.frame(764.0);
    assert_eq!(rt.state.widths.get(layout::Pane::Commit), before + 60.0);
    assert_eq!(
      height(&rt).unwrap(),
      body_h + 60.0,
      "the description takes the extra height"
    );

    rt.update(|s, _| {
      s.set_page(Page::History);
      s.select(0);
    });
    rt.frame(1000.0);
    let before = rt.state.widths.get(layout::Pane::Detail);
    let (x, y0) = rt.find("grip:detail").expect("the details have a grip");
    rt.pointer_move(x, y0);
    rt.frame(1016.0);
    rt.pointer_down(x, y0);
    rt.frame(1032.0);
    rt.pointer_move(x, y0 - 50.0);
    rt.frame(1048.0);
    rt.pointer_move(x, y0 - 100.0);
    rt.frame(1064.0);
    rt.pointer_up(x, y0 - 100.0);
    rt.frame(1080.0);
    assert_eq!(
      rt.state.widths.get(layout::Pane::Detail),
      before + 100.0,
      "dragging up makes the details taller"
    );
    assert_eq!(
      rt.find("grip:detail").unwrap().1,
      y0 - 100.0,
      "the grip follows"
    );
  }

  #[test]
  fn switching_tabs_moves_none_of_them() {
    let (a, b, c) = (
      Scratch::new("still-a"),
      Scratch::new("still-b"),
      Scratch::new("still-c")
    );
    let env = Env { system_dark: true, scale: 2.0 };
    let mut s = State::load(a.0.clone());
    s.adopt_current_tab();
    let mut rt = Runtime::new(s, view, (1100.0, 700.0), env);
    rt.frame(0.0);
    rt.update(|s, _| s.open_repo(&b.0));
    rt.update(|s, _| s.open_repo(&c.0));
    rt.frame(1.0 / 60.0);
    let rects = |rt: &Runtime<State>| -> Vec<[f32; 4]> {
      (0..3)
        .map(|i| {
          rt.elements()
            .into_iter()
            .find(|e| !e.exiting && e.key.as_deref() == Some(&format!("tab:{i}")))
            .unwrap()
            .rect
        })
        .collect()
    };
    let before = rects(&rt);
    for i in [0, 1, 2, 0] {
      press(&mut rt, &format!("tab:{i}"));
      assert_eq!(rt.state.active_tab, i);
      assert_eq!(rects(&rt), before, "tab {i} active moves no tab");
    }
  }

  #[test]
  fn too_many_tabs_scroll_and_keep_the_active_one_in_view() {
    let env = Env { system_dark: true, scale: 2.0 };
    let mut s = here();
    s.tabs = (0..14)
      .map(|i| tabs::Tab::new(Path::new(&format!("/tmp/gitux-many-{i}"))))
      .collect();
    s.active_tab = 13;
    s.adopt_current_tab();
    assert_eq!(s.active_tab, 14, "this repository is the last tab");
    let mut rt = Runtime::new(s, view, (1100.0, 700.0), env);
    rt.poll = Some(poll_app);
    for _ in 0..60 {
      rt.frame(1.0 / 60.0);
    }
    let rect = |rt: &Runtime<State>, key: &str| {
      rt.elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key))
        .map(|e| e.rect)
        .expect(key)
    };
    let view_r = rect(&rt, "tab-scroll");
    assert!(
      view_r[0] + view_r[2] <= 1100.0,
      "the strip stays inside the window"
    );
    assert!(view_r[2] > 900.0, "the tabs have a row of their own");
    let fetch = rect(&rt, "op:fetch");
    assert!(
      fetch[1] >= view_r[1] + view_r[3],
      "the toolbar sits under the tabs"
    );
    let widths: Vec<f32> = (0..15).map(|i| rect(&rt, &format!("tab:{i}"))[2]).collect();
    assert!(
      widths.iter().all(|w| (w - 120.0).abs() < 0.5),
      "crowded tabs stop at their minimum: {widths:?}"
    );
    let inside =
      |r: [f32; 4]| r[0] >= view_r[0] - 0.5 && r[0] + r[2] <= view_r[0] + view_r[2] + 0.5;
    assert!(
      inside(rect(&rt, "tab:14")),
      "the active tab at the end is scrolled into view"
    );
    assert!(
      !inside(rect(&rt, "tab:0")),
      "the first tabs are scrolled off"
    );
    rt.update(|s, _| s.active_tab = 0);
    for _ in 0..60 {
      rt.frame(1.0 / 60.0);
    }
    assert!(
      inside(rect(&rt, "tab:0")),
      "switching to the first tab scrolls back to it"
    );
  }

  #[test]
  fn refresh_picks_up_what_changed_outside_gitux() {
    let repo = Scratch::new("refresh");
    let env = Env { system_dark: true, scale: 2.0 };
    let mut rt = Runtime::new(State::load(repo.0.clone()), view, (1100.0, 700.0), env);
    rt.frame(0.0);
    let before = rt.state.status.unstaged.len();
    // Written behind gitux's back, with no watcher running.
    std::fs::write(repo.0.join("from-the-cli.txt"), "hi\n").unwrap();
    assert_eq!(rt.state.status.unstaged.len(), before);
    press(&mut rt, "toolbar-refresh");
    assert!(
      rt.state
        .status
        .unstaged
        .iter()
        .any(|f| f.path == "from-the-cli.txt")
    );
  }

  #[test]
  fn a_worktree_tab_shows_the_worktree_not_the_repository() {
    let repo = Scratch::new("wt-tab");
    let wt = repo.0.with_file_name(format!(
      "{}-agent-a1414848221033995",
      repo.0.file_name().unwrap().to_string_lossy()
    ));
    std::fs::remove_dir_all(&wt).ok();
    repo.git(&["worktree", "add", "-q", "-b", "wt", wt.to_str().unwrap()]);
    let env = Env { system_dark: true, scale: 2.0 };
    let mut s = State::load(repo.0.clone());
    s.tabs = vec![tabs::Tab::new(&wt)];
    s.active_tab = 0;
    s.adopt_current_tab();
    let mut rt = Runtime::new(s, view, (1100.0, 700.0), env);
    rt.frame(0.0);
    let leaf = wt.file_name().unwrap().to_string_lossy().into_owned();
    let texts: Vec<String> = rt.elements().into_iter().filter_map(|e| e.text).collect();
    assert!(texts.contains(&leaf), "the worktree's own name: {texts:?}");
    assert!(
      !texts.iter().any(|t| t.contains(" · ")),
      "not the repository's: {texts:?}"
    );
    std::fs::remove_dir_all(&wt).ok();
  }

  #[test]
  fn a_dirty_worktree_is_marked_and_opens_on_local_changes() {
    let repo = Scratch::new("wt-dirty");
    let wt = repo.0.with_file_name(format!(
      "{}-side",
      repo.0.file_name().unwrap().to_string_lossy()
    ));
    std::fs::remove_dir_all(&wt).ok();
    repo.git(&["worktree", "add", "-q", "-b", "side", wt.to_str().unwrap()]);
    std::fs::write(wt.join("wip.txt"), "wip\n").unwrap();
    let env = Env { system_dark: true, scale: 2.0 };
    let mut s = State::load(repo.0.clone());
    s.adopt_current_tab();
    let mut rt = Runtime::new(s, view, (1100.0, 700.0), env);
    rt.frame(0.0);
    let folder = wt.file_name().unwrap().to_string_lossy().into_owned();
    assert_eq!(rt.state.page, Page::History);
    assert!(
      rt.find(&format!("worktree-dirty:{folder}")).is_some(),
      "the dirty worktree has its dot"
    );
    press(&mut rt, &format!("worktree:{folder}"));
    let root = rt
      .state
      .repo
      .as_ref()
      .map(|r| std::fs::canonicalize(r.root()).unwrap());
    assert_eq!(
      root,
      Some(std::fs::canonicalize(&wt).unwrap()),
      "the worktree opened"
    );
    assert_eq!(rt.state.page, Page::Changes, "on Local Changes");
    assert!(
      !rt.state.recent.iter().any(|p| p.ends_with(&folder)),
      "a worktree stays out of the recent list"
    );
    assert!(crate::repos::is_linked_worktree(&wt) && !crate::repos::is_linked_worktree(&repo.0));
    assert!(rt.state.status.unstaged.iter().any(|f| f.path == "wip.txt"));
    std::fs::remove_dir_all(&wt).ok();
  }

  #[test]
  fn a_few_tabs_share_the_row_equally() {
    let env = Env { system_dark: true, scale: 2.0 };
    let mut s = here();
    s.tabs = (0..2)
      .map(|i| tabs::Tab::new(Path::new(&format!("/tmp/gitux-few-{i}-with-a-long-name"))))
      .collect();
    s.active_tab = 0;
    s.adopt_current_tab();
    let mut rt = Runtime::new(s, view, (1100.0, 700.0), env);
    rt.frame(0.0);
    let rect = |key: &str| {
      rt.elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key))
        .map(|e| e.rect)
        .expect(key)
    };
    let strip = rect("tab-scroll");
    let w: Vec<f32> = (0..3).map(|i| rect(&format!("tab:{i}"))[2]).collect();
    assert!(
      w.iter().all(|x| (x - w[0]).abs() < 0.5),
      "equal widths: {w:?}"
    );
    let used = w.iter().sum::<f32>() + 2.0 * 1.0;
    assert!(
      (used - strip[2]).abs() < 1.0,
      "together they fill the row: {used} of {}",
      strip[2]
    );
    // The name's box sits in the middle of its tab, so centred text is centred
    // on the tab.
    let name = rt
      .elements()
      .into_iter()
      .find(|e| e.text.as_deref() == Some("gitux-few-1-with-a-long-name"))
      .map(|e| e.rect)
      .expect("tab 1's name");
    let mid = |r: [f32; 4]| r[0] + r[2] / 2.0;
    let tab = (0..3)
      .map(|i| rect(&format!("tab:{i}")))
      .find(|t| t[0] <= name[0] && name[0] < t[0] + t[2])
      .expect("the name's tab");
    assert!(
      (mid(name) - mid(tab)).abs() < 0.5,
      "name centred: {name:?} in {tab:?}"
    );
  }

  #[test]
  fn tabs_keep_each_repository_as_it_was_left() {
    let first = Scratch::new("tabs-a");
    let second = Scratch::new("tabs-b");
    let env = Env { system_dark: true, scale: 2.0 };
    let mut s = State::load(first.0.clone());
    s.adopt_current_tab();
    let mut rt = Runtime::new(s, view, (1100.0, 700.0), env);
    rt.frame(0.0);
    let first_name = rt.state.name.clone();
    rt.update(|s, _| s.set_page(Page::Changes));

    rt.update(|s, _| s.open_repo(&second.0));
    assert_eq!(rt.state.tabs.len(), 2);
    assert_eq!(
      rt.state.active_tab, 1,
      "a new repository opens in a new tab"
    );
    assert_ne!(rt.state.name, first_name);
    assert_eq!(rt.state.page, Page::History, "the new tab starts fresh");
    rt.frame(1.0 / 60.0);
    assert!(rt.find("tab:0").is_some() && rt.find("tab:1").is_some());

    press(&mut rt, "tab:0");
    assert_eq!(rt.state.active_tab, 0);
    assert_eq!(rt.state.name, first_name);
    assert_eq!(
      rt.state.page,
      Page::Changes,
      "the first tab comes back as it was left"
    );
    assert!(rt.state.tabs[1].parked.is_some() && rt.state.tabs[0].parked.is_none());

    rt.update(|s, _| s.open_repo(&second.0));
    assert_eq!(
      (rt.state.tabs.len(), rt.state.active_tab),
      (2, 1),
      "an open repository switches to its tab"
    );
    rt.frame(1.0 / 60.0);

    press(&mut rt, "tab-close:1");
    assert_eq!((rt.state.tabs.len(), rt.state.active_tab), (1, 0));
    assert_eq!(rt.state.name, first_name);
    press(&mut rt, "tab-close:0");
    assert!(
      rt.state.tabs.is_empty() && rt.state.repo.is_none(),
      "closing the last tab leaves an empty window"
    );
  }

  #[test]
  fn open_a_repository_from_the_folder_picker_then_switch_back_from_recent() {
    let first = Scratch::new("switch-a");
    let second = Scratch::new("switch-b");
    let env = Env { system_dark: true, scale: 2.0 };
    let mut s = State::load(first.0.clone());
    s.remember_repo();
    let mut rt = Runtime::new(s, view, (1100.0, 700.0), env);
    rt.frame(0.0);
    let first_name = rt.state.name.clone();

    press(&mut rt, "tab-new");
    assert!(rt.state.tab_menu);
    press(&mut rt, "open-repo");
    assert!(rt.file_dialog().is_some(), "the folder picker is up");
    rt.resolve_file_dialog(Some(second.0.clone())).unwrap();
    for _ in 0..30 {
      rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.notice, None);
    assert_ne!(rt.state.name, first_name);
    assert!(!rt.state.tab_menu);
    assert_eq!(rt.state.recent.len(), 2);
    assert_eq!(
      rt.state.recent[0],
      second.0.canonicalize().unwrap(),
      "newest first"
    );

    press(&mut rt, "tab-new");
    let back = rt.state.recent[1].clone();
    press(&mut rt, &format!("recent:{}", back.display()));
    assert_eq!(rt.state.name, first_name);
    assert_eq!(rt.state.recent[0], back);

    let not_a_repo = std::env::temp_dir();
    rt.update(|s, _| s.open_repo(&not_a_repo));
    assert!(
      rt.state.notice.is_some(),
      "a folder outside any repository says so"
    );
    assert_eq!(rt.state.name, first_name, "and the open repository stays");
  }
}

#[cfg(test)]
mod perf {
  use rune::{Env, Runtime};

  use super::*;

  /// `GITUX_PERF_REPO=<path> cargo test --release -p gitux perf -- --ignored
  /// --nocapture`
  #[test]
  #[ignore]
  fn frame_times_on_a_big_repository() {
    let Ok(path) = std::env::var("GITUX_PERF_REPO") else {
      return;
    };
    let t = std::time::Instant::now();
    let state = State::load(path.into());
    eprintln!(
      "load: {:?} ({} unstaged)",
      t.elapsed(),
      state.status.unstaged.len()
    );
    let env = Env { system_dark: true, scale: 1.0 };
    let mut rt = Runtime::new(state, view, (1400.0, 900.0), env);
    rt.on_key = Some(on_key);
    for page in [Page::History, Page::Changes] {
      rt.state.set_page(page);
      let mut times = Vec::new();
      for i in 0..6 {
        let t = std::time::Instant::now();
        rt.invalidate();
        rt.frame(i as f64 / 60.0);
        times.push(t.elapsed());
      }
      eprintln!("{page:?}: {times:?}");
    }
    rt.state.widths.tree = !rt.state.widths.tree;
    let mut times = Vec::new();
    for i in 0..6 {
      let t = std::time::Instant::now();
      rt.invalidate();
      rt.frame(1.0 + i as f64 / 60.0);
      times.push(t.elapsed());
    }
    eprintln!("Changes, tree {}: {times:?}", rt.state.widths.tree);
  }
}
