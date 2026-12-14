//! Confirmation for actions that throw work away: discarding changes and
//! dropping stashes. The action waits in `State::confirm` until the dialog's
//! button runs it.

use gitux_git::{FileChange, Stash};
use rune::El;
use rune_kit::Kit;

use crate::State;

/// An action waiting for the user to confirm it.
#[derive(Debug, Clone)]
pub enum Confirm {
  /// Throw away these unstaged changes.
  Discard(Vec<FileChange>),
  DiscardCheckout(gitux_git::Checkout),
  /// Delete this stash.
  DropStash(Stash),
  /// Discard the lines selected in the diff; how many changed lines that is.
  DiscardLines(usize),
  /// A commit-menu action in the history.
  Commit(crate::commit_menu::Pending),
  /// Abort the merge, rebase, cherry-pick, revert or bisect in progress.
  AbortOperation(gitux_git::OperationKind),
  /// Delete a branch, tag or remote, or force push.
  Refs(crate::refs_menu::RefConfirm)
}

impl Confirm {
  fn title(&self, s: &State) -> String {
    match self {
      Confirm::Discard(files) if files.len() == 1 => {
        format!("Discard changes to {}?", files[0].path)
      }
      Confirm::Discard(files) => format!("Discard changes to {} files?", files.len()),
      Confirm::DiscardCheckout(target) => {
        format!("Discard changes and check out {}?", target.target())
      }
      Confirm::DropStash(stash) => format!("Drop {}?", stash.refname()),
      Confirm::DiscardLines(1) => "Discard 1 changed line?".into(),
      Confirm::DiscardLines(n) => format!("Discard {n} changed lines?"),
      Confirm::Commit(p) => p.title(s),
      Confirm::AbortOperation(kind) => format!("Abort the {}?", kind.noun().to_lowercase()),
      Confirm::Refs(c) => c.title()
    }
  }

  fn description(&self) -> String {
    match self {
      Confirm::Discard(_) => "Unstaged edits are lost and untracked files are deleted. Staged \
                              changes stay. This cannot be undone."
        .into(),
      Confirm::DiscardCheckout(_) => "Staged and unstaged changes will be lost. Untracked files \
                                      in the way may be overwritten. This cannot be undone."
        .into(),
      Confirm::DropStash(stash) => {
        format!("“{}” is deleted. This cannot be undone.", stash.message)
      }
      Confirm::DiscardLines(_) => "The working file goes back to its staged text on these lines. \
                                   This cannot be undone."
        .into(),
      Confirm::Commit(p) => p.description(),
      Confirm::AbortOperation(gitux_git::OperationKind::Bisect) => {
        "HEAD goes back to where the bisect started and its good and bad marks are forgotten."
          .into()
      }
      Confirm::AbortOperation(_) => "The branch and working copy go back to how they were before \
                                     it started. Conflicts resolved so far are lost."
        .into(),
      Confirm::Refs(c) => c.description()
    }
  }

  fn button(&self) -> &'static str {
    match self {
      Confirm::Discard(_) => "Discard",
      Confirm::DiscardCheckout(_) => "Discard & Checkout",
      Confirm::DropStash(_) => "Drop Stash",
      Confirm::DiscardLines(_) => "Discard Lines",
      Confirm::Commit(p) => p.button(),
      Confirm::AbortOperation(gitux_git::OperationKind::Bisect) => "Stop Bisecting",
      Confirm::AbortOperation(_) => "Abort",
      Confirm::Refs(c) => c.button()
    }
  }
}

impl State {
  /// Runs the confirmed action and closes the dialog.
  pub(crate) fn confirmed(&mut self) {
    let Some(action) = self.confirm.take() else {
      return;
    };
    match action {
      Confirm::Discard(files) => {
        self.run_then(
          move |r| r.discard(&files),
          |s, ok| {
            if ok {
              s.selected_change = None;
              s.clear_diff();
            }
          }
        );
      }
      Confirm::DiscardCheckout(target) => self.discard_and_checkout(target),
      Confirm::DiscardLines(_) => self.apply_lines(crate::lines::LineAction::Discard),
      Confirm::DropStash(stash) => {
        self.run(move |r| r.stash_drop(stash.index));
      }
      Confirm::Commit(p) => self.commit_confirmed(p),
      Confirm::AbortOperation(_) => self.abort_operation(),
      Confirm::Refs(c) => self.confirmed_ref(c)
    }
  }
}

pub fn view(s: &State, k: &Kit, layer: &mut Vec<El>) {
  use crate::modal::{Modal, Tone, button};
  let Some(action) = &s.confirm else { return };
  Modal::new("confirm", action.title(s), &crate::icons::WARNING, |s| {
    s.confirm = None
  })
  .tint(crate::style::danger())
  .description(action.description())
  .action(
    button("confirm-cancel", "Cancel", Tone::Plain).on_press(|s: &mut State| s.confirm = None)
  )
  .action(
    button("confirm-ok", action.button(), Tone::Danger).on_press(|s: &mut State| s.confirmed())
  )
  .build(k, layer);
}
