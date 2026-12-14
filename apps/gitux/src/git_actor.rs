//! Each open working tree has a mailbox. Git commands and repository reads
//! run serially on its worker, including multi-step remote operations.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};

use gitux_git::{Error, Repo};

type Job = Box<dyn FnOnce(&Path) + Send>;

/// A handle can travel with a parked tab or a background request. The worker
/// exits when the last sender is dropped.
#[derive(Clone)]
pub(crate) struct GitActor {
  root: PathBuf,
  mailbox: Sender<Job>
}

fn stopped() -> Error {
  Error::Git("The repository worker stopped.".into())
}

impl GitActor {
  pub fn open(path: &Path) -> Result<Self, Error> {
    let path = path.to_path_buf();
    let (ready, root) = mpsc::sync_channel(0);
    let (mailbox, jobs) = mpsc::channel::<Job>();
    std::thread::Builder::new()
      .name("gitux-repository".into())
      .spawn(
        move || match Repo::discover(&path).map(|repo| repo.root().to_path_buf()) {
          Ok(root) => {
            if ready.send(Ok(root.clone())).is_err() {
              return;
            }
            for job in jobs {
              job(&root);
            }
          }
          Err(error) => {
            ready.send(Err(error)).ok();
          }
        }
      )
      .map_err(|e| Error::Git(format!("Starting the repository worker: {e}")))?;
    Ok(Self {
      root: root.recv().map_err(|_| stopped())??,
      mailbox
    })
  }

  pub fn root(&self) -> &Path {
    &self.root
  }

  /// Schedule a whole operation. Jobs receive the worker's repository path,
  /// and can invoke helpers that open Git or run a CLI command there.
  pub fn enqueue(&self, job: impl FnOnce(&Path) + Send + 'static) -> Result<(), Error> {
    self.mailbox.send(Box::new(job)).map_err(|_| stopped())
  }

  /// Wait for a reply when the UI needs the result before changing its state.
  /// Long-running jobs use enqueue and deliver their result via the frame poll.
  pub fn call<T: Send + 'static>(
    &self, job: impl FnOnce(&Path) -> T + Send + 'static
  ) -> Result<T, Error> {
    let (reply, result) = mpsc::sync_channel(0);
    self.enqueue(move |root| {
      reply.send(job(root)).ok();
    })?;
    result.recv().map_err(|_| stopped())
  }

  /// Reopen the handle inside the mailbox so Git config edits and external
  /// changes are visible to subsequent requests.
  pub fn transaction<T: Send + 'static>(
    &self, job: impl FnOnce(&Repo) -> Result<T, Error> + Send + 'static
  ) -> Result<T, Error> {
    self.call(move |root| job(&Repo::discover(root)?))?
  }
}

// Most commands take only text. Copy it before sending the request.
macro_rules! text_requests {
  ($(fn $name:ident($($arg:ident),*) -> $result:ty;)*) => {$(
    pub fn $name(&self, $($arg: &str),*) -> Result<$result, Error> {
      $(let $arg = $arg.to_owned();)*
      self.transaction(move |repo| repo.$name($(&$arg),*))
    }
  )*};
}

use gitux_git::bisect::{Bisect, Mark};
use gitux_git::blame::{BlameLine, FileRevision};
use gitux_git::patches::Applied;
use gitux_git::rebase::{RebaseEnd, TodoItem};
use gitux_git::reflog::ReflogEntry;
use gitux_git::signature::SignatureCheck;
use gitux_git::{CommitDetail, FileChange, FileVersions, ResetMode, Side, Take};

impl GitActor {
  text_requests! {
    fn abort_operation() -> ();
    fn add_remote(name, url) -> ();
    fn commit(id) -> CommitDetail;
    fn commit_message(id) -> String;
    fn create_tag(name, id, message) -> ();
    fn delete_branch(name) -> ();
    fn delete_tag(name) -> ();
    fn file_at(rev, path) -> Vec<u8>;
    fn force_delete_branch(name) -> ();
    fn full_message(id) -> String;
    fn merge(name) -> ();
    fn push_url(name) -> String;
    fn rebase_onto(onto) -> ();
    fn rebase_todo(base) -> Vec<TodoItem>;
    fn remove_remote(name) -> ();
    fn rename_branch(old, new) -> ();
    fn rename_remote(old, new) -> ();
    fn resolve(spec) -> String;
    fn reword_commit(id, message) -> ();
    fn set_remote_url(name, url) -> ();
    fn set_upstream(branch, upstream) -> ();
    fn skip_operation() -> ();
    fn stash_save(message) -> ();
    fn tree_paths(rev) -> Vec<String>;
    fn unset_upstream(branch) -> ();
    fn verify_commit(id) -> Option<SignatureCheck>;
  }

  pub fn add_ignore(&self, pattern: &str, local: bool) -> Result<(), Error> {
    let pattern = pattern.to_owned();
    self.transaction(move |repo| repo.add_ignore(&pattern, local))
  }

  pub fn apply_patch(&self, path: &Path) -> Result<Applied, Error> {
    let path = path.to_owned();
    self.transaction(move |repo| repo.apply_patch(&path))
  }

  pub fn bisect_mark(&self, mark: Mark, id: Option<&str>) -> Result<String, Error> {
    let id = id.map(str::to_owned);
    self.transaction(move |repo| repo.bisect_mark(mark, id.as_deref()))
  }

  pub fn blame(&self, path: &str, at: Option<&str>) -> Result<Vec<BlameLine>, Error> {
    let path = path.to_owned();
    let at = at.map(str::to_owned);
    self.transaction(move |repo| repo.blame(&path, at.as_deref()))
  }

  pub fn checkout(&self, name: &str) -> Result<(), Error> {
    let name = name.to_owned();
    self.transaction(move |repo| repo.checkout(&name))
  }

  pub fn cherry_pick_commits(&self, ids: &[&str]) -> Result<(), Error> {
    let ids: Vec<String> = ids.iter().map(|s| (*s).to_owned()).collect();
    self.transaction(move |repo| {
      repo.cherry_pick_commits(&ids.iter().map(String::as_str).collect::<Vec<_>>())
    })
  }

  pub fn continue_operation(&self, message: Option<&str>) -> Result<(), Error> {
    let message = message.map(str::to_owned);
    self.transaction(move |repo| repo.continue_operation(message.as_deref()))
  }

  pub fn create_branch_at(&self, name: &str, base: &str, checkout: bool) -> Result<(), Error> {
    let name = name.to_owned();
    let base = base.to_owned();
    self.transaction(move |repo| repo.create_branch_at(&name, &base, checkout))
  }

  pub fn create_commit(&self, message: &str, amend: bool) -> Result<(), Error> {
    let message = message.to_owned();
    self.transaction(move |repo| repo.create_commit(&message, amend))
  }

  pub fn discard(&self, changes: &[FileChange]) -> Result<(), Error> {
    let changes = changes.to_owned();
    self.transaction(move |repo| repo.discard(&changes))
  }

  pub fn drop_commits(&self, ids: &[&str]) -> Result<RebaseEnd, Error> {
    let ids: Vec<String> = ids.iter().map(|s| (*s).to_owned()).collect();
    self.transaction(move |repo| {
      repo.drop_commits(&ids.iter().map(String::as_str).collect::<Vec<_>>())
    })
  }

  pub fn file_history(&self, path: &str, limit: usize) -> Result<Vec<FileRevision>, Error> {
    let path = path.to_owned();
    self.transaction(move |repo| repo.file_history(&path, limit))
  }

  pub fn file_versions(&self, id: &str, change: &FileChange) -> Result<FileVersions, Error> {
    let id = id.to_owned();
    let change = change.to_owned();
    self.transaction(move |repo| repo.file_versions(&id, &change))
  }

  pub fn ignore_entries(&self, local: bool) -> Result<Vec<String>, Error> {
    self.transaction(move |repo| repo.ignore_entries(local))
  }

  pub fn ignore_preview(
    &self, pattern: &str, limit: usize
  ) -> Result<(Vec<String>, Vec<String>), Error> {
    let pattern = pattern.to_owned();
    self.transaction(move |repo| repo.ignore_preview(&pattern, limit))
  }

  pub fn mark_resolved(&self, paths: &[&str]) -> Result<(), Error> {
    let paths: Vec<String> = paths.iter().map(|s| (*s).to_owned()).collect();
    self.transaction(move |repo| {
      repo.mark_resolved(&paths.iter().map(String::as_str).collect::<Vec<_>>())
    })
  }

  pub fn reflog(&self, refname: &str, limit: usize) -> Result<Vec<ReflogEntry>, Error> {
    let refname = refname.to_owned();
    self.transaction(move |repo| repo.reflog(&refname, limit))
  }

  pub fn remove_ignore(&self, pattern: &str, local: bool) -> Result<(), Error> {
    let pattern = pattern.to_owned();
    self.transaction(move |repo| repo.remove_ignore(&pattern, local))
  }

  pub fn reset_to(&self, id: &str, mode: ResetMode) -> Result<(), Error> {
    let id = id.to_owned();
    self.transaction(move |repo| repo.reset_to(&id, mode))
  }

  pub fn resolve_with(&self, path: &str, contents: &[u8]) -> Result<(), Error> {
    let path = path.to_owned();
    let contents = contents.to_owned();
    self.transaction(move |repo| repo.resolve_with(&path, &contents))
  }

  pub fn revert_commits(&self, ids: &[&str]) -> Result<(), Error> {
    let ids: Vec<String> = ids.iter().map(|s| (*s).to_owned()).collect();
    self.transaction(move |repo| {
      repo.revert_commits(&ids.iter().map(String::as_str).collect::<Vec<_>>())
    })
  }

  pub fn run_interactive_rebase(&self, base: &str, items: &[TodoItem]) -> Result<RebaseEnd, Error> {
    let base = base.to_owned();
    let items = items.to_owned();
    self.transaction(move |repo| repo.run_interactive_rebase(&base, &items))
  }

  pub fn save_patches(&self, ids: &[&str], dir: &Path) -> Result<Vec<PathBuf>, Error> {
    let ids: Vec<String> = ids.iter().map(|s| (*s).to_owned()).collect();
    let dir = dir.to_owned();
    self.transaction(move |repo| {
      repo.save_patches(&ids.iter().map(String::as_str).collect::<Vec<_>>(), &dir)
    })
  }

  pub fn squash_commits(&self, ids: &[&str], message: &str) -> Result<(), Error> {
    let ids: Vec<String> = ids.iter().map(|s| (*s).to_owned()).collect();
    let message = message.to_owned();
    self.transaction(move |repo| {
      repo.squash_commits(
        &ids.iter().map(String::as_str).collect::<Vec<_>>(),
        &message
      )
    })
  }

  pub fn squash_message(&self, ids: &[&str]) -> Result<String, Error> {
    let ids: Vec<String> = ids.iter().map(|s| (*s).to_owned()).collect();
    self.transaction(move |repo| {
      repo.squash_message(&ids.iter().map(String::as_str).collect::<Vec<_>>())
    })
  }

  pub fn stage(&self, paths: &[&str]) -> Result<(), Error> {
    let paths: Vec<String> = paths.iter().map(|s| (*s).to_owned()).collect();
    self.transaction(move |repo| repo.stage(&paths.iter().map(String::as_str).collect::<Vec<_>>()))
  }

  pub fn stash_apply(&self, index: usize) -> Result<(), Error> {
    self.transaction(move |repo| repo.stash_apply(index))
  }

  pub fn stash_drop(&self, index: usize) -> Result<(), Error> {
    self.transaction(move |repo| repo.stash_drop(index))
  }

  pub fn stash_pop(&self, index: usize) -> Result<(), Error> {
    self.transaction(move |repo| repo.stash_pop(index))
  }

  pub fn take(&self, side: Take, paths: &[&str]) -> Result<(), Error> {
    let paths: Vec<String> = paths.iter().map(|s| (*s).to_owned()).collect();
    self.transaction(move |repo| {
      repo.take(side, &paths.iter().map(String::as_str).collect::<Vec<_>>())
    })
  }

  pub fn unstage(&self, paths: &[&str]) -> Result<(), Error> {
    let paths: Vec<String> = paths.iter().map(|s| (*s).to_owned()).collect();
    self
      .transaction(move |repo| repo.unstage(&paths.iter().map(String::as_str).collect::<Vec<_>>()))
  }

  pub fn working_versions(&self, side: Side, change: &FileChange) -> Result<FileVersions, Error> {
    let change = change.to_owned();
    self.transaction(move |repo| repo.working_versions(side, &change))
  }

  pub fn bisect(&self) -> Option<Bisect> {
    self
      .transaction(move |repo| Ok(repo.bisect()))
      .unwrap_or_default()
  }

  pub fn head_message(&self) -> Option<String> {
    self
      .transaction(move |repo| Ok(repo.head_message()))
      .unwrap_or_default()
  }

  pub fn is_merged(&self, name: &str) -> bool {
    let name = name.to_owned();
    self
      .transaction(move |repo| Ok(repo.is_merged(&name)))
      .unwrap_or_default()
  }

  pub fn merge_message(&self) -> Option<String> {
    self
      .transaction(move |repo| Ok(repo.merge_message()))
      .unwrap_or_default()
  }

  pub fn rebase_in_progress(&self) -> bool {
    self
      .transaction(move |repo| Ok(repo.rebase_in_progress()))
      .unwrap_or_default()
  }

  pub fn uses_lfs(&self) -> bool {
    self
      .transaction(move |repo| Ok(repo.uses_lfs()))
      .unwrap_or_default()
  }
}
