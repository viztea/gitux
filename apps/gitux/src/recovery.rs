use std::path::Path;

use gitux_git::{ChangeKind, Checkout, RemoteJob, Repo};

use crate::confirm::Confirm;
use crate::errors::Recovery::{self, *};
use crate::refs_menu::RefConfirm;
use crate::{Page, State};

pub(crate) enum AfterRemote {
  Push(RemoteJob),
  ConfirmForcePush(RemoteJob),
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

pub(crate) fn run_remote(
  root: &Path, job: RemoteJob, starting_head: Option<String>, expected_head: Option<String>,
  after: Option<AfterRemote>
) -> RemoteResult {
  if let Some(expected) = &expected_head {
    check_head(root, expected)?;
  }
  job.run(root).map_err(|e| {
    (
      e.to_string(),
      Some(Box::new(Source::Remote {
        job,
        head: starting_head.clone()
      }))
    )
  })?;
  if let Some(AfterRemote::Push(push)) = after {
    if let RemoteJob::Push { branch, .. } = &push {
      let repo = check_head(root, branch)?;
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
    }
    return run_remote(root, push, starting_head, None, None);
  }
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

  pub(crate) fn checkout(&mut self, target: Checkout) -> bool {
    self.run_checkout(target, None)
  }

  pub(crate) fn discard_and_checkout(&mut self, target: Checkout) {
    self.run_checkout(target, Some(DiscardAndCheckout));
  }

  fn run_checkout(&mut self, target: Checkout, recovery: Option<Recovery>) -> bool {
    let Some(repo) = &self.repo else { return false };
    if recovery == Some(StashAndCheckout) &&
      let Err(e) = repo.stash_save(&format!("Before checking out {}", target.target()))
    {
      self.failure(e.to_string(), None);
      self.refresh();
      return false;
    }
    let result = target.run(repo, recovery == Some(DiscardAndCheckout));
    self.clear_notice();
    self.refresh();
    match result {
      Ok(()) => true,
      Err(e) => {
        self.failure(e.to_string(), Some(Source::Checkout(target)));
        false
      }
    }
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
            Some(Source::Remote {
              job: RemoteJob::Pull { .. } | RemoteJob::RecoveryPull { .. },
              head
            }) => head.as_ref().is_some_and(|branch| {
              Some(branch) == self.head.as_ref() &&
                !self.refs_info.tracking.contains_key(branch) &&
                self.refs_info.push_remote(branch).is_some()
            }),
            _ => false
          }
      }
      PullMerge | PullRebase => {
        can_pull &&
          matches!(
            source,
            Some(Source::Remote { job: RemoteJob::Pull { .. } | RemoteJob::RecoveryPull { .. }, head })
              if head.is_some() && head == &self.head
          )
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
          self.run_checkout(target, Some(StashAndCheckout));
        } else {
          self.confirm = Some(Confirm::DiscardCheckout(target));
        }
      }
      Source::Remote { job, head } => self.recover_remote(action, job.clone(), head.clone())
    }
  }

  fn recover_remote(&mut self, action: Recovery, mut job: RemoteJob, head: Option<String>) {
    let autostash = self.refs_ui.pull.autostash;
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
          let pull = RemoteJob::RecoveryPull {
            target: Some((remote.clone(), target.clone())),
            rebase: self.refs_ui.pull.rebase,
            autostash
          };
          let head = Some(branch.clone());
          // Integration never needs to repeat an overwrite.
          *force_with_lease = false;
          let after = (action == PullAndPush).then_some(AfterRemote::Push(job));
          self.start_job_followed_by(pull, head, after);
        }
        ForcePush => {
          self.confirm_recovery_force_push(job);
        }
        FetchAndRetry => {
          let fetch = RemoteJob::Fetch { remote: Some(remote.clone()), prune: false };
          self.start_job_followed_by(fetch, None, Some(AfterRemote::ConfirmForcePush(job)));
        }
        SetUpstream => {
          *set_upstream = true;
          if *force_with_lease {
            self.confirm_recovery_force_push(job);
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
          let target = match job {
            RemoteJob::RecoveryPull { target, .. } => target,
            _ => None
          };
          let pull = RemoteJob::RecoveryPull { target, rebase: action == PullRebase, autostash };
          self.start_job_followed_by(pull, head, None);
        }
        _ => {}
      }
    }
  }

  pub(crate) fn confirm_recovery_force_push(&mut self, mut job: RemoteJob) {
    let Some(repo) = &self.repo else { return };
    let RemoteJob::Push {
      remote, target, force_with_lease, lease_expected, ..
    } = &mut job
    else {
      return;
    };
    *force_with_lease = true;
    // Pin the displayed tip so a later fetch cannot silently expand this lease.
    *lease_expected = Some(
      repo
        .resolve(&format!("refs/remotes/{remote}/{target}"))
        .unwrap_or_default()
    );
    self.confirm = Some(Confirm::Refs(RefConfirm::ForcePush(job)));
  }

  pub(crate) fn show_review_offer(&mut self, remote: &str, base: &str, target: &str) {
    let link = self.review_link(remote, base, target);
    let message = format!("Pushed {target} to {remote}.");
    self.notice = Some(message.clone());
    self.review_offer = Some(ReviewOffer { message, link });
  }

  fn review_link(&self, remote: &str, base: &str, target: &str) -> Option<(&'static str, String)> {
    use gitux_forge_gitlab::remote::{encode, is_gitlab, parse_remote};
    let url = self.repo.as_ref()?.push_url(remote).ok()?;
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
      .or_else(|| gitux_forge_github::parse_remote(&url, &[]));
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
      parse_remote(&url).filter(|p| is_gitlab(&p.host, &[]))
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
