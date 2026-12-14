//! Each open working tree has a mailbox. Git commands and repository reads
//! run serially on its worker, including multi-step remote operations.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use gitux_git::{Error, Repo};

type Job = Box<dyn FnOnce(&Path) + Send>;

struct Mailbox {
  root: PathBuf,
  send: Sender<Job>
}

static WORKTREES: OnceLock<Mutex<HashMap<PathBuf, Weak<Mailbox>>>> = OnceLock::new();

/// A handle can travel with a parked tab or a background request.
#[derive(Clone)]
pub(crate) struct GitActor {
  mailbox: Arc<Mailbox>
}

fn stopped() -> Error {
  Error::Git("The repository worker stopped.".into())
}

impl GitActor {
  pub fn open(path: &Path) -> Result<Self, Error> {
    let repo = Repo::discover(path)?;
    let root = repo
      .root()
      .canonicalize()
      .map_err(|error| Error::Git(format!("Resolving the working tree: {error}")))?;
    let registry = WORKTREES.get_or_init(|| Mutex::new(HashMap::new()));
    let mut workers = registry.lock().map_err(|_| stopped())?;
    workers.retain(|_, mailbox| mailbox.strong_count() > 0);
    if let Some(mailbox) = workers.get(&root).and_then(Weak::upgrade) {
      return Ok(Self { mailbox });
    }
    let (send, jobs) = mpsc::channel::<Job>();
    let mailbox = Arc::new(Mailbox { root: root.clone(), send });
    workers.insert(root.clone(), Arc::downgrade(&mailbox));
    std::thread::Builder::new()
      .name("gitux-repository".into())
      .spawn(move || {
        for job in jobs {
          job(&root);
        }
      })
      .map_err(|e| Error::Git(format!("Starting the repository worker: {e}")))?;
    Ok(Self { mailbox })
  }

  pub fn root(&self) -> &Path {
    &self.mailbox.root
  }

  /// Queued and running jobs keep the mailbox discoverable even if its last
  /// tab closes. Dropping the last job and tab lets the worker exit.
  pub fn enqueue(&self, job: impl FnOnce(&Path) + Send + 'static) -> Result<(), Error> {
    let keep_alive = self.mailbox.clone();
    self
      .mailbox
      .send
      .send(Box::new(move |root| {
        job(root);
        drop(keep_alive);
      }))
      .map_err(|_| stopped())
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
