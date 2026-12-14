use std::path::Path;

use gitux_git::{ChangeKind, Checkout, RemoteJob, Repo};

use crate::confirm::Confirm;
use crate::errors::Recovery::{self, *};
use crate::{Page, State};

pub(crate) enum RemoteTask {
  Git(RemoteJob),
  Pull {
    branch: String,
    target: Option<(String, String)>,
    rebase: bool,
    autostash: bool,
    retry: Option<RemoteJob>
  },
  FetchLease(RemoteJob),
  VerifiedPush {
    job: RemoteJob,
    endpoint: String
  }
}

pub(crate) enum AfterRemote {
  ConfirmForcePush {
    job: RemoteJob,
    endpoint: String
  },
  OfferReview {
    remote: String,
    base: String,
    target: String
  }
}

pub(crate) enum Source {
  Checkout(Checkout),
  Remote {
    job: RemoteJob,
    head: Option<String>
  },
  RecoveryPull {
    branch: String,
    target: Option<(String, String)>
  }
}

/// Only use the context while its original failure is still in the notice bar.
pub(crate) struct FailedNotice {
  message: String,
  source: Source
}

pub(crate) struct ReviewOffer {
  pub message: String,
  pub link: Option<(&'static str, String)>
}

pub(crate) type RemoteResult = Result<Option<AfterRemote>, (String, Option<Box<Source>>)>;

fn check_head(root: &Path, expected: &str) -> Result<Repo, (String, Option<Box<Source>>)> {
  let repo = Repo::discover(root).map_err(|e| (e.to_string(), None))?;
  let head = repo.head_branch().map_err(|e| (e.to_string(), None))?;
  if head.as_deref() != Some(expected) {
    return Err((format!("Check out {expected} and try again."), None));
  }
  Ok(repo)
}

impl RemoteTask {
  pub(crate) fn run(
    self, root: &Path, starting_head: Option<String>, after: Option<AfterRemote>
  ) -> RemoteResult {
    match self {
      Self::Git(job) => run_job(root, job, starting_head, after),
      Self::Pull { branch, target, rebase, autostash, retry } => {
        let repo = check_head(root, &branch)?;
        let (remote, source, endpoint) = if let Some((remote, target)) = &target {
          let endpoint = repo
            .recovery_endpoint(remote)
            .map_err(|e| (e.to_string(), None))?;
          (
            remote.clone(),
            format!("refs/heads/{target}"),
            Some(endpoint)
          )
        } else {
          let (remote, source) = repo
            .recovery_upstream(&branch)
            .map_err(|e| (e.to_string(), None))?;
          (remote, source, None)
        };
        let tip = repo
          .fetch_recovery_tip(&remote, &source)
          .map_err(|e| (e.to_string(), None))?;
        if let Some(endpoint) = &endpoint {
          verify_endpoint(&repo, &remote, endpoint)?;
        }
        let repo = check_head(root, &branch)?;
        repo
          .integrate_recovery_tip(&tip, rebase, autostash)
          .map_err(|e| {
            (
              e.to_string(),
              Some(Box::new(Source::RecoveryPull {
                branch: branch.clone(),
                target
              }))
            )
          })?;
        if let Some(push) = retry {
          let repo = check_head(root, &branch)?;
          let status = repo.status().map_err(|e| (e.to_string(), None))?;
          if status
            .unstaged
            .iter()
            .any(|f| f.kind == ChangeKind::Conflicted)
          {
            return Err((
              "Merge conflict in the working tree after pulling.".into(),
              None
            ));
          }
          if let Some(endpoint) = &endpoint {
            verify_endpoint(&repo, &remote, endpoint)?;
          }
          return run_job(root, push, starting_head, None);
        }
        Ok(None)
      }
      Self::FetchLease(mut job) => {
        let RemoteJob::Push {
          remote, target, force_with_lease, lease_expected, ..
        } = &mut job
        else {
          return Ok(None);
        };
        let repo = Repo::discover(root).map_err(|e| (e.to_string(), None))?;
        let endpoint = repo
          .recovery_endpoint(remote)
          .map_err(|e| (e.to_string(), None))?;
        let tip = repo
          .fetch_recovery_tip(remote, &format!("refs/heads/{target}"))
          .map_err(|e| (e.to_string(), None))?;
        verify_endpoint(&repo, remote, &endpoint)?;
        *force_with_lease = true;
        *lease_expected = Some(tip);
        Ok(Some(AfterRemote::ConfirmForcePush { job, endpoint }))
      }
      Self::VerifiedPush { job, endpoint } => {
        if let RemoteJob::Push { remote, .. } = &job {
          let repo = Repo::discover(root).map_err(|e| (e.to_string(), None))?;
          verify_endpoint(&repo, remote, &endpoint)?;
        }
        run_job(root, job, starting_head, after)
      }
    }
  }
}

fn verify_endpoint(
  repo: &Repo, remote: &str, expected: &str
) -> Result<(), (String, Option<Box<Source>>)> {
  let url = repo
    .recovery_endpoint(remote)
    .map_err(|e| (e.to_string(), None))?;
  if url != expected {
    return Err((
      format!("The URL for {remote} changed. Try the original operation again."),
      None
    ));
  }
  Ok(())
}

fn run_job(
  root: &Path, job: RemoteJob, head: Option<String>, after: Option<AfterRemote>
) -> RemoteResult {
  job
    .run(root)
    .map_err(|e| (e.to_string(), Some(Box::new(Source::Remote { job, head }))))?;
  Ok(after)
}

impl State {
  pub(crate) fn clear_notice(&mut self) {
    self.notice = None;
    self.failed_notice = None;
    self.review_offer = None;
  }

  pub(crate) fn failure(&mut self, message: String, source: Option<Source>) {
    self.clear_notice();
    self.failed_notice = source.map(|source| FailedNotice { message: message.clone(), source });
    self.notice = Some(message);
  }

  pub(crate) fn checkout(&mut self, target: Checkout) {
    self.checkout_then(target, |_, _| {});
  }

  pub(crate) fn checkout_then(
    &mut self, target: Checkout, finish: impl FnOnce(&mut State, bool) + 'static
  ) {
    self.run_checkout(target, None, finish);
  }

  pub(crate) fn discard_and_checkout(&mut self, target: Checkout) {
    self.run_checkout(target, Some(DiscardAndCheckout), |_, _| {});
  }

  fn run_checkout(
    &mut self, target: Checkout, recovery: Option<Recovery>,
    finish: impl FnOnce(&mut State, bool) + 'static
  ) {
    if self.recovery_pull_running() {
      finish(self, false);
      return;
    }
    let checkout = target.clone();
    self.request_git(
      None,
      move |repo| {
        let result = if recovery == Some(StashAndCheckout) {
          repo
            .stash_save(&format!("Before checking out {}", checkout.target()))
            .and_then(|()| checkout.run(repo, false))
        } else {
          checkout.run(repo, recovery == Some(DiscardAndCheckout))
        };
        Ok((result, crate::Snapshot::read(repo)))
      },
      move |s, outcome| {
        let ok = match outcome {
          Ok((result, snapshot)) => {
            s.clear_notice();
            match snapshot {
              Ok(snapshot) => s.apply(snapshot),
              Err(error) => s.notice = Some(error.to_string())
            }
            match result {
              Ok(()) => true,
              Err(error) => {
                s.failure(error.to_string(), Some(Source::Checkout(target)));
                false
              }
            }
          }
          Err(error) => {
            s.failure(error.to_string(), None);
            false
          }
        };
        finish(s, ok);
      }
    );
  }

  fn recovery_source(&self) -> Option<&Source> {
    let fail = self.failed_notice.as_ref()?;
    (self.notice.as_deref() == Some(fail.message.as_str())).then_some(&fail.source)
  }

  pub(crate) fn can_recover(&self, action: Recovery) -> bool {
    let source = self.recovery_source();
    let idle = self.op.is_none();
    let can_pull = idle && self.in_progress.op.is_none();
    let push = match source {
      Some(Source::Remote {
        job: RemoteJob::Push { branch, target, tags, .. }, ..
      }) => {
        // A tag rejection from a push that includes tags need not be a branch
        // rejection.
        !tags ||
          self.notice.as_ref().is_some_and(|message| {
            message.lines().any(|line| {
              (line.contains("[rejected]") || line.contains("[remote rejected]")) &&
                line.split_once(" -> ").is_some_and(|(left, right)| {
                  right.split_whitespace().next() == Some(target.as_str()) &&
                    left.split_whitespace().last() == Some(branch.as_str())
                })
            })
          })
      }
      _ => false
    };
    match action {
      PullAndPush | Pull => {
        can_pull &&
          push &&
          matches!(
            source,
            Some(Source::Remote { job: RemoteJob::Push { branch, .. }, .. })
              if Some(branch) == self.head.as_ref()
          )
      }
      ForcePush | PushNewBranch => idle && push,
      FetchAndRetry => {
        idle &&
          push &&
          matches!(
            source,
            Some(Source::Remote {
              job: RemoteJob::Push { force_with_lease: true, .. },
              ..
            })
          )
      }
      SetUpstream => {
        idle &&
          match source {
            Some(Source::Remote { job: RemoteJob::Push { set_upstream, .. }, .. }) => !set_upstream,
            Some(Source::Remote { job: RemoteJob::Pull { .. }, head }) => {
              head.as_ref().is_some_and(|branch| {
                Some(branch) == self.head.as_ref() &&
                  !self.refs_info.tracking.contains_key(branch) &&
                  self.refs_info.push_remote(branch).is_some()
              })
            }
            _ => false
          }
      }
      PullMerge | PullRebase => {
        can_pull &&
          match source {
            Some(Source::Remote { job: RemoteJob::Pull { .. }, head }) => {
              head.is_some() && head == &self.head
            }
            Some(Source::RecoveryPull { branch, .. }) => Some(branch) == self.head.as_ref(),
            _ => false
          }
      }
      StashAndCheckout | DiscardAndCheckout => {
        can_pull && matches!(source, Some(Source::Checkout(_)))
      }
      OpenConflicts => self.in_progress.op.is_some() || !self.in_progress.files.is_empty(),
      Abort => idle && self.in_progress.op.is_some(),
      GitSettings => true
    }
  }

  pub(crate) fn recover(&mut self, action: Recovery) {
    if !self.can_recover(action) {
      return;
    }
    match action {
      OpenConflicts => {
        self.set_page(Page::Changes);
        if let Some(path) = self.in_progress.files.first().map(|f| f.path.clone()) {
          self.select_conflict(&path);
        }
        return;
      }
      Abort => {
        self.ask_abort();
        return;
      }
      GitSettings => {
        self.open_settings(Some("git"));
        return;
      }
      _ => {}
    }

    let Some(source) = self.recovery_source() else {
      return;
    };
    match source {
      Source::Checkout(target) => {
        let target = target.clone();
        if action == StashAndCheckout {
          self.run_checkout(target, Some(StashAndCheckout), |_, _| {});
        } else {
          self.confirm = Some(Confirm::DiscardCheckout(target));
        }
      }
      Source::Remote { job, head } => self.recover_remote(action, job.clone(), head.clone()),
      Source::RecoveryPull { branch, target } => {
        self.start_recovery_pull(branch.clone(), target.clone(), action == PullRebase, None);
      }
    }
  }

  fn recover_remote(&mut self, action: Recovery, mut job: RemoteJob, head: Option<String>) {
    if let RemoteJob::Push {
      remote,
      branch,
      target,
      set_upstream,
      force_with_lease,
      ..
    } = &mut job
    {
      match action {
        PullAndPush | Pull => {
          let target = Some((remote.clone(), target.clone()));
          let branch = branch.clone();
          *force_with_lease = false;
          let retry = (action == PullAndPush).then_some(job);
          self.start_recovery_pull(branch, target, self.refs_ui.pull.rebase, retry);
        }
        ForcePush | FetchAndRetry => {
          self.start_remote_task(RemoteTask::FetchLease(job), None);
        }
        SetUpstream => {
          *set_upstream = true;
          if *force_with_lease {
            self.start_remote_task(RemoteTask::FetchLease(job), None);
          } else {
            self.start_job(job);
          }
        }
        PushNewBranch => self.open_push_new_branch(remote.clone(), branch.clone(), target.clone()),
        _ => {}
      }
    } else {
      match action {
        SetUpstream => {
          if let Some(branch) = head {
            self.push_branch(&branch);
          }
        }
        PullMerge | PullRebase => {
          if let Some(branch) = head {
            self.start_recovery_pull(branch, None, action == PullRebase, None);
          }
        }
        _ => {}
      }
    }
  }

  fn start_recovery_pull(
    &mut self, branch: String, target: Option<(String, String)>, rebase: bool,
    retry: Option<RemoteJob>
  ) {
    self.start_remote_task(
      RemoteTask::Pull {
        branch,
        target,
        rebase,
        autostash: self.refs_ui.pull.autostash,
        retry
      },
      None
    );
  }

  pub(crate) fn show_review_offer(&mut self, remote: &str, base: &str, target: &str) {
    let message = format!("Pushed {target} to {remote}.");
    self.notice = Some(message.clone());
    self.review_offer = Some(ReviewOffer { message: message.clone(), link: None });
    let (remote, base, target) = (remote.to_owned(), base.to_owned(), target.to_owned());
    let name = remote.clone();
    self.request_git(
      None,
      move |r| r.push_url(&name),
      move |s, result| {
        let Ok(url) = result else { return };
        if s.notice.as_deref() == Some(message.as_str()) {
          let link = s.review_link(&remote, &url, &base, &target);
          if let Some(offer) = &mut s.review_offer {
            offer.link = link;
          }
        }
      }
    );
  }

  fn review_link(
    &self, remote: &str, url: &str, base: &str, target: &str
  ) -> Option<(&'static str, String)> {
    use gitux_forge_gitlab::remote::{encode, is_gitlab, parse_remote};
    let matches_fetch = self
      .refs_info
      .remotes
      .iter()
      .any(|r| r.name == remote && r.url == url);
    let github = self
      .forge
      .remote
      .as_ref()
      .filter(|(name, _)| matches_fetch && name == remote)
      .map(|(_, forge)| forge.clone())
      .or_else(|| gitux_forge_github::parse_remote(url, &[]));
    let base = encode(base, false);
    let target = encode(target, false);
    if let Some(forge) = github {
      return Some((
        "Open Pull Request…",
        format!("{}/compare/{base}...{target}?expand=1", forge.web_url())
      ));
    }
    let gitlab = if matches_fetch && self.gitlab.remote.as_deref() == Some(remote) {
      self.gitlab.project.clone()
    } else {
      parse_remote(url).filter(|p| is_gitlab(&p.host, &[]))
    }?;
    Some((
      "Open Merge Request…",
      format!(
        "{}/-/merge_requests/new?merge_request%5Bsource_branch%5D={target}&merge_request%\
         5Btarget_branch%5D={base}",
        gitlab.web_url()
      )
    ))
  }
}
