//! UI-side replies from the repository mailbox. Replacing a read drops its
//! reply and lets the actor skip it if it has not started.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};

use gitux_git::{Error, Repo};

use crate::State;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReadKind {
  Snapshot,
  Commit,
  Diff,
  Conflict,
  FileHistory,
  Blame,
  Revision,
  Reflog,
  RebasePlan,
  RewriteMessage,
  HeadMessage,
  Signature,
  Config,
  IgnoreEntries,
  CreateRequest
}

type ApplyReply = Box<dyn FnOnce(&mut State)>;

struct Pending {
  kind: Option<ReadKind>,
  canceled: Arc<AtomicBool>,
  poll: Box<dyn FnMut() -> Option<ApplyReply>>
}

impl Drop for Pending {
  fn drop(&mut self) {
    self.canceled.store(true, Ordering::Relaxed);
  }
}

#[derive(Default)]
pub(crate) struct GitRequests(Vec<Pending>);

impl State {
  pub(crate) fn cancel_git_read(&mut self, kind: ReadKind) {
    self.git_requests.0.retain(|p| p.kind != Some(kind));
  }

  pub(crate) fn request_git<T: Send + 'static>(
    &mut self, kind: Option<ReadKind>,
    work: impl FnOnce(&Repo) -> Result<T, Error> + Send + 'static,
    finish: impl FnOnce(&mut State, Result<T, Error>) + 'static
  ) {
    let Some(repo) = self.repo.clone() else {
      return;
    };
    let Some(wake) = self.waker.clone() else {
      // Startup and single-frame exports have no event loop yet.
      finish(self, repo.transaction(work));
      return;
    };
    if let Some(kind) = kind {
      self.cancel_git_read(kind);
    }
    let canceled = Arc::new(AtomicBool::new(false));
    let skip = canceled.clone();
    let cancel_on_drop = kind.is_some();
    let (reply, response) = mpsc::channel();
    if let Err(error) = repo.enqueue(move |root| {
      if (!cancel_on_drop || !skip.load(Ordering::Relaxed)) &&
        reply
          .send(Repo::discover(root).and_then(|repo| work(&repo)))
          .is_ok()
      {
        wake();
      }
    }) {
      finish(self, Err(error));
      return;
    }
    let mut finish = Some(finish);
    self.git_requests.0.push(Pending {
      kind,
      canceled,
      poll: Box::new(move || {
        let result = match response.try_recv() {
          Ok(result) => result,
          Err(mpsc::TryRecvError::Empty) => return None,
          Err(mpsc::TryRecvError::Disconnected) => {
            Err(Error::Git("The repository worker stopped.".into()))
          }
        };
        let finish = finish.take()?;
        Some(Box::new(move |state| finish(state, result)))
      })
    });
  }

  pub(crate) fn poll_git_requests(&mut self) -> bool {
    let mut replies = Vec::new();
    self.git_requests.0.retain_mut(|p| match (p.poll)() {
      Some(reply) => {
        replies.push(reply);
        false
      }
      None => true
    });
    let changed = !replies.is_empty();
    for reply in replies {
      reply(self);
    }
    changed
  }
}

/// A read initiated while building a view with only an immutable State.
pub(crate) struct ViewRead<K, T> {
  ready: Option<(K, Result<T, Error>)>,
  pending: Option<ViewPending<K, T>>
}

struct ViewPending<K, T> {
  key: K,
  reply: mpsc::Receiver<Result<T, Error>>,
  canceled: Arc<AtomicBool>
}

impl<K, T> Drop for ViewPending<K, T> {
  fn drop(&mut self) {
    self.canceled.store(true, Ordering::Relaxed);
  }
}

impl<K, T> Default for ViewRead<K, T> {
  fn default() -> Self {
    Self { ready: None, pending: None }
  }
}

impl<K: Clone + PartialEq, T: Send + 'static> ViewRead<K, T> {
  pub(crate) fn get(
    &mut self, s: &State, key: K, work: impl FnOnce(&Repo) -> Result<T, Error> + Send + 'static
  ) -> Option<&Result<T, Error>> {
    if self
      .pending
      .as_ref()
      .is_some_and(|pending| pending.key != key)
    {
      self.pending = None;
    }
    if self.cached(&key).is_none() && self.pending.is_none() {
      let repo = s.repo.as_ref()?;
      if let Some(wake) = s.waker.clone() {
        let (reply, receive) = mpsc::channel();
        let canceled = Arc::new(AtomicBool::new(false));
        let skip = canceled.clone();
        match repo.enqueue(move |root| {
          if !skip.load(Ordering::Relaxed) &&
            reply
              .send(Repo::discover(root).and_then(|repo| work(&repo)))
              .is_ok()
          {
            wake();
          }
        }) {
          Ok(()) => self.pending = Some(ViewPending { key: key.clone(), reply: receive, canceled }),
          Err(error) => self.ready = Some((key.clone(), Err(error)))
        }
      } else {
        self.ready = Some((key.clone(), repo.transaction(work)));
      }
    }
    self.cached(&key)
  }

  pub(crate) fn cached(&self, key: &K) -> Option<&Result<T, Error>> {
    self
      .ready
      .as_ref()
      .filter(|(current, _)| current == key)
      .map(|(_, result)| result)
  }

  pub(crate) fn poll(&mut self) -> bool {
    let Some(pending) = &self.pending else {
      return false;
    };
    let result = match pending.reply.try_recv() {
      Ok(result) => result,
      Err(mpsc::TryRecvError::Empty) => return false,
      Err(mpsc::TryRecvError::Disconnected) => {
        Err(Error::Git("The repository worker stopped.".into()))
      }
    };
    self.ready = Some((pending.key.clone(), result));
    self.pending = None;
    true
  }
}
