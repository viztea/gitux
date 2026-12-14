//! A merge, rebase, cherry-pick, revert or bisect in progress: the banner over
//! the main column with Continue, Skip (rebase only) and Abort, and the
//! Conflicts list on the Local Changes page with Take Ours, Take Theirs and
//! Mark Resolved per file. Selecting a conflict opens the merge
//! view (`merge_view`) in place of the diff.

use gitux_git::{ChangeKind, FileChange, Operation, OperationKind, Take};
use rune::{El, PointerPress, ScrollSpec, Tx, col, el, row, text, tok};
use rune_kit::{Button, ButtonVariant, Kit, MenuItem, context_menu};

use crate::confirm::Confirm;
use crate::merge_view::Merge;
use crate::style::{self, EDGE, GUTTER, ICON_GAP, MenuGlyph, ROW_H};
use crate::{State, detail, icons};

/// The operation in progress and its conflicted files, read with each snapshot.
#[derive(Default)]
pub struct InProgress {
  pub op: Option<Operation>,
  /// Unmerged files, by path. They're taken out of `status.unstaged` so staging
  /// or discarding everything leaves them alone.
  pub files: Vec<FileChange>,
  /// The conflict open in the merge view, with the hunks picked so far.
  pub merge: Option<Merge>,
  /// The conflict whose context menu is open, and where it was opened.
  pub menu: Option<(String, PointerPress)>,
  /// The merge message put in the commit box, to take back out if the merge is
  /// aborted.
  prefilled: Option<String>
}

impl State {
  /// Takes the operation from a fresh snapshot: moves conflicted files into
  /// their own list, fills an empty commit box with the merge message when a
  /// merge starts, and keeps the merge view open while its file is still
  /// conflicted. Call after `status` and `repo` are set.
  pub(crate) fn apply_operation(&mut self, op: Option<Operation>, merge_message: Option<String>) {
    let (files, rest) = std::mem::take(&mut self.status.unstaged)
      .into_iter()
      .partition(|f| f.kind == ChangeKind::Conflicted);
    self.status.unstaged = rest;
    self.in_progress.files = files;

    let merging = op.as_ref().is_some_and(|o| o.kind == OperationKind::Merge);
    if merging && self.in_progress.prefilled.is_none() {
      if let Some(msg) = merge_message &&
        self.message_text().is_empty() &&
        !self.amend
      {
        self.set_message(&msg);
        self.in_progress.prefilled = Some(self.message_text());
      }
    } else if !merging &&
      let Some(msg) = self.in_progress.prefilled.take() &&
      self.message_text() == msg
    {
      self.clear_message();
    }
    self.in_progress.op = op;

    let open = self.in_progress.merge.as_ref().map(|m| m.path.clone());
    if let Some(path) = open &&
      !self.in_progress.files.iter().any(|f| f.path == path)
    {
      self.in_progress.merge = None;
    }
  }

  /// Whether a merge is waiting to be committed.
  pub(crate) fn merging(&self) -> bool {
    self
      .in_progress
      .op
      .as_ref()
      .is_some_and(|o| o.kind == OperationKind::Merge)
  }

  /// Goes on with the operation. A merge commits with the commit box's message
  /// (git's own when the box is empty).
  pub(crate) fn continue_operation(&mut self) {
    let message = self.message_text();
    let sent = message.clone();
    self.run_then(
      move |r| r.continue_operation(Some(&message)),
      move |s, ok| {
        if ok {
          if s.message_text() == sent {
            s.clear_message();
          }
          s.in_progress.prefilled = None;
        }
      }
    );
  }

  pub(crate) fn skip_operation(&mut self) {
    self.run(move |r| r.skip_operation());
  }

  pub(crate) fn ask_abort(&mut self) {
    if let Some(op) = &self.in_progress.op {
      self.confirm = Some(Confirm::AbortOperation(op.kind));
    }
  }

  pub(crate) fn abort_operation(&mut self) {
    self.run_then(
      |r| r.abort_operation(),
      |s, ok| {
        if ok {
          s.in_progress.merge = None;
        }
      }
    );
  }

  /// Resolves conflicted `path` with one side's whole file.
  pub(crate) fn take_side(&mut self, side: Take, path: &str) {
    self.in_progress.menu = None;
    let path = path.to_owned();
    self.run(move |r| r.take(side, &[&path]));
  }

  /// Stages conflicted `path` as it is on disk.
  pub(crate) fn mark_resolved(&mut self, path: &str) {
    self.in_progress.menu = None;
    let path = path.to_owned();
    self.run(move |r| r.mark_resolved(&[&path]));
  }

  /// Opens conflicted `path` in the merge view.
  pub(crate) fn select_conflict(&mut self, path: &str) {
    let path = path.to_owned();
    let requested = path.clone();
    self.selected_change = None;
    self.in_progress.merge = None;
    self.clear_diff();
    self.request_git(
      Some(crate::git_requests::ReadKind::Conflict),
      move |repo| Ok(Merge::load(repo, &requested)),
      move |s, result| {
        if s.selected_change.is_none() && s.in_progress.files.iter().any(|f| f.path == path) {
          s.in_progress.merge = result.ok();
        }
      }
    );
  }

  /// What "ours" and "theirs" are called in this operation: during a rebase,
  /// ours is the branch being rebased onto and theirs the commit being
  /// replayed.
  pub(crate) fn side_names(&self) -> (String, String) {
    let Some(op) = &self.in_progress.op else {
      return ("Ours".into(), "Theirs".into());
    };
    let head = op.head.clone().unwrap_or_else(|| "HEAD".into());
    let other = op.other.clone().unwrap_or_else(|| "incoming".into());
    match op.kind {
      OperationKind::Rebase => (other, head),
      _ => (head, other)
    }
  }
}

/// The banner across the top of the main column while an operation is in
/// progress. Palette commands for an operation in progress; they do nothing
/// when none is.
pub const COMMANDS: &[crate::palette::Command] = &[
  crate::palette::Command {
    id: "operation.continue",
    title: "Continue merge, rebase or pick",
    keys: None,
    run: |s, _| {
      if s.in_progress.op.is_some() {
        s.continue_operation()
      }
    }
  },
  crate::palette::Command {
    id: "operation.skip",
    title: "Skip this rebase step",
    keys: None,
    run: |s, _| {
      if s.in_progress.op.is_some() {
        s.skip_operation()
      }
    }
  },
  crate::palette::Command {
    id: "operation.abort",
    title: "Abort merge, rebase or pick…",
    keys: None,
    run: |s, _| s.ask_abort()
  }
];

pub fn banner(s: &State, k: &Kit, t: &tok::Theme) -> Option<El> {
  let op = s.in_progress.op.as_ref()?;
  if let Some(b) = &s.tools.bisect {
    return Some(crate::bisect::banner(s, b, k, t));
  }
  let conflicts = s.in_progress.files.len();
  let tint = if conflicts > 0 {
    style::danger()
  } else {
    style::accent()
  };
  let mut bar = row()
    .key("operation-banner")
    .w_full()
    .h(style::STRIP_H + 4.0)
    .pl(GUTTER)
    .pr(EDGE)
    .gap(ICON_GAP)
    .items_center()
    .fill(tint.alpha(0.08))
    .border_sides([0.0, 0.0, 0.0, 2.0], tint)
    .child(style::glyph(
      if conflicts > 0 {
        &icons::WARNING
      } else {
        &icons::BRANCH
      },
      tint
    ))
    .child(
      text(op.describe())
        .font(style::STRONG)
        .color(t.text)
        .truncate()
        .min_w(0.0)
        .shrink()
    );
  let state = match conflicts {
    0 => "Ready to continue".to_string(),
    1 => "1 conflict".to_string(),
    n => format!("{n} conflicts")
  };
  bar = bar
    .child(
      text(state)
        .font(style::SMALL)
        .color(if conflicts > 0 { tint } else { style::dim() })
    )
    .child(el().grow(1.0));
  if op.kind.can_continue() {
    let label = if op.kind == OperationKind::Merge {
      "Commit Merge"
    } else {
      "Continue"
    };
    bar = bar.child(
      Button::new(label)
        .variant(if conflicts == 0 {
          ButtonVariant::Submit
        } else {
          ButtonVariant::Neutral
        })
        .on_press(|s: &mut State| s.continue_operation())
        .build(k)
        .key("operation-continue")
    );
  }
  if op.kind.can_skip() {
    bar = bar.child(
      style::icon_button(&icons::SKIP, "Skip this commit")
        .on_press(|s: &mut State| s.skip_operation())
        .build(k)
        .key("operation-skip")
    );
  }
  let abort = format!("Abort the {}…", op.kind.noun().to_lowercase());
  bar = bar.child(
    style::icon_button(&icons::ABORT, &abort)
      .on_press(|s: &mut State| s.ask_abort())
      .build(k)
      .key("operation-abort")
  );
  Some(bar)
}

fn conflict_row(s: &State, f: &FileChange, k: &Kit, t: &tok::Theme, layer: &mut Vec<El>) -> El {
  let (letter, color) = detail::badge(f.kind);
  let selected = s
    .in_progress
    .merge
    .as_ref()
    .is_some_and(|m| m.path == f.path);
  let button = |icon: &'static rune::Icon, help: &str, key: &str, act: fn(&mut State, &str)| {
    let p = f.path.clone();
    style::icon_button(icon, help)
      .on_press(move |s: &mut State| act(s, &p))
      .build(k)
      .key(format!("{key}:{}", f.path))
  };
  let p = f.path.clone();
  let mut item = row()
    .key(format!("conflict:{}", f.path))
    .w_full()
    .h(ROW_H)
    .gap(ICON_GAP)
    .pl(GUTTER)
    .pr(EDGE)
    .items_center()
    .on_press(move |s: &mut State| s.select_conflict(&p))
    .child(detail::badge_el(letter, color))
    .child(
      col().grow(1.0).min_w(0.0).child(
        text(f.path.clone())
          .font(style::BODY)
          .color(t.text)
          .truncate_middle()
      )
    )
    .child(button(
      &icons::TAKE_OURS,
      "Take ours",
      "conflict-ours",
      |s, p| s.take_side(Take::Ours, p)
    ))
    .child(button(
      &icons::TAKE_THEIRS,
      "Take theirs",
      "conflict-theirs",
      |s, p| s.take_side(Take::Theirs, p)
    ))
    .child(button(
      &icons::RESOLVED,
      "Mark resolved",
      "conflict-resolve",
      |s, p| s.mark_resolved(p)
    ));
  if selected {
    item = style::selected(item);
  }
  let p = f.path.clone();
  item = item.on_secondary_press(move |s: &mut State, at: PointerPress, _: &mut Tx| {
    s.in_progress.menu = Some((p.clone(), at))
  });
  let point = s
    .in_progress
    .menu
    .as_ref()
    .filter(|(p, _)| *p == f.path)
    .map(|(_, at)| *at);
  if point.is_none() {
    return item;
  }
  let (p1, p2, p3) = (f.path.clone(), f.path.clone(), f.path.clone());
  context_menu(format!("conflict-menu:{}", f.path), item, point)
    .item(
      MenuItem::new("Take Ours")
        .key("menu:take-ours")
        .glyph(&crate::icons::TAKE_OURS)
        .on_select(move |s: &mut State| s.take_side(Take::Ours, &p1))
    )
    .item(
      MenuItem::new("Take Theirs")
        .key("menu:take-theirs")
        .glyph(&crate::icons::TAKE_THEIRS)
        .on_select(move |s: &mut State| s.take_side(Take::Theirs, &p2))
    )
    .item(
      MenuItem::new("Mark Resolved")
        .key("menu:mark-resolved")
        .glyph(&crate::icons::RESOLVED)
        .on_select(move |s: &mut State| s.mark_resolved(&p3))
    )
    .on_close(|s: &mut State| s.in_progress.menu = None)
    .build(k, layer)
}

/// The Conflicts list, above Unstaged; `None` when nothing is conflicted.
pub fn conflicts_section(s: &State, k: &Kit, t: &tok::Theme, layer: &mut Vec<El>) -> Option<El> {
  let files = &s.in_progress.files;
  if files.is_empty() {
    return None;
  }
  let header = row()
    .w_full()
    .h(style::STRIP_H)
    .pl(GUTTER)
    .pr(EDGE)
    .gap(ICON_GAP)
    .items_center()
    .fill(style::danger().alpha(0.08))
    .child(style::glyph(&icons::WARNING, style::danger()))
    .child(text("Conflicts").font(style::SMALL).color(style::danger()))
    .child(style::count(files.len()));
  let mut list = col().key("conflicts-list").w_full().py(2.0);
  for f in files {
    list = list.child(conflict_row(s, f, k, t, layer));
  }
  Some(
    col()
      .key("conflicts")
      .w_full()
      .grow(1.0)
      .min_h(0.0)
      .child(header)
      .child(style::hline())
      .child(style::scrolls(
        col()
          .w_full()
          .grow(1.0)
          .min_h(0.0)
          .scroll(ScrollSpec { stick_bottom: false })
          .child(list)
      ))
  )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
  use std::path::PathBuf;

  use rune::{Env, Runtime};

  use super::*;
  use crate::{Page, view};

  /// A repository stopped in a merge of `feature` into `main` that conflicts on
  /// line 2 of `a.txt` and on `b.txt`; removed on drop.
  struct Conflicted(PathBuf);

  impl Conflicted {
    fn new(name: &str) -> Self {
      let dir = std::env::temp_dir().join(format!("gitux-ui-op-{name}-{}", std::process::id()));
      std::fs::remove_dir_all(&dir).ok();
      std::fs::create_dir_all(&dir).unwrap();
      let s = Conflicted(dir);
      s.git(&["init", "-q", "-b", "main"]);
      for (k, v) in [
        ("user.name", "Tester"),
        ("user.email", "t@example.com"),
        ("commit.gpgsign", "false")
      ] {
        s.git(&["config", k, v]);
      }
      s.write("a.txt", "one\ntwo\nthree\n");
      s.write("b.txt", "b\n");
      s.git(&["add", "-A"]);
      s.git(&["commit", "-q", "-m", "base"]);
      s.git(&["checkout", "-q", "-b", "feature"]);
      s.write("a.txt", "one\nfeature\nthree\n");
      s.write("b.txt", "feature b\n");
      s.git(&["commit", "-q", "-am", "feature edit"]);
      s.git(&["checkout", "-q", "main"]);
      s.write("a.txt", "one\nmain\nthree\n");
      s.write("b.txt", "main b\n");
      s.git(&["commit", "-q", "-am", "main edit"]);
      s.git_fails(&["merge", "feature"]);
      s
    }

    fn command(&self, args: &[&str]) -> std::process::Output {
      std::process::Command::new("git")
        .args(args)
        .current_dir(&self.0)
        .env("GIT_EDITOR", "true")
        .output()
        .unwrap()
    }

    fn git(&self, args: &[&str]) {
      assert!(self.command(args).status.success(), "git {args:?}");
    }

    fn git_fails(&self, args: &[&str]) {
      assert!(
        !self.command(args).status.success(),
        "git {args:?} should stop"
      );
    }

    fn write(&self, path: &str, contents: &str) {
      std::fs::write(self.0.join(path), contents).unwrap();
    }

    fn read(&self, path: &str) -> String {
      std::fs::read_to_string(self.0.join(path)).unwrap()
    }

    fn runtime(&self) -> Runtime<State> {
      let env = Env { system_dark: true, scale: 2.0 };
      let mut rt = Runtime::new(State::load(self.0.clone()), view, (1100.0, 700.0), env);
      rt.frame(0.0);
      rt
    }
  }

  impl Drop for Conflicted {
    fn drop(&mut self) {
      std::fs::remove_dir_all(&self.0).ok();
    }
  }

  fn press(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..10 {
      rt.frame(1.0 / 60.0);
    }
  }

  fn right_click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap();
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    for _ in 0..10 {
      rt.frame(1.0 / 60.0);
    }
  }

  fn conflicts(rt: &Runtime<State>) -> Vec<&str> {
    rt.state
      .in_progress
      .files
      .iter()
      .map(|f| f.path.as_str())
      .collect()
  }

  #[test]
  fn a_merge_shows_a_banner_lists_conflicts_and_resolves_them_in_the_merge_view() {
    let repo = Conflicted::new("merge-view");
    let mut rt = repo.runtime();
    assert!(
      rt.find("operation-banner").is_some(),
      "the banner shows on the history page too"
    );
    assert_eq!(
      rt.state
        .in_progress
        .op
        .as_ref()
        .map(|o| o.describe())
        .as_deref(),
      Some("Merging feature into main")
    );
    assert!(rt.find("operation-skip").is_none(), "only a rebase skips");
    assert!(
      rt.state
        .commit_message
        .text
        .starts_with("Merge branch 'feature'"),
      "the merge message is prefilled"
    );

    press(&mut rt, "nav:changes");
    assert_eq!(rt.state.page, Page::Changes);
    assert_eq!(conflicts(&rt), ["a.txt", "b.txt"]);
    assert!(
      rt.state.status.unstaged.is_empty(),
      "conflicts aren't listed as unstaged too"
    );
    assert!(rt.find("conflict:a.txt").is_some());

    press(&mut rt, "conflict:a.txt");
    assert!(rt.find("merge-view").is_some());
    let m = rt.state.in_progress.merge.as_ref().unwrap();
    assert_eq!(m.progress(), (0, 1));
    let hunk = m
      .chunks
      .iter()
      .position(|c| matches!(c, crate::merge_view::Chunk::Conflict { .. }))
      .unwrap();

    press(&mut rt, "merge-save");
    assert!(
      rt.state.notice.is_some(),
      "saving with a hunk unpicked is refused"
    );
    rt.update(|s, _| s.notice = None);

    press(&mut rt, &format!("pick-both:{hunk}"));
    assert_eq!(
      rt.state.in_progress.merge.as_ref().unwrap().progress(),
      (1, 1)
    );
    press(&mut rt, "merge-save");
    assert_eq!(rt.state.notice, None);
    assert_eq!(repo.read("a.txt"), "one\nmain\nfeature\nthree\n");
    assert_eq!(conflicts(&rt), ["b.txt"]);
    assert!(
      rt.state.in_progress.merge.is_none(),
      "the view closes once its file is resolved"
    );
    assert!(rt.state.status.staged.iter().any(|f| f.path == "a.txt"));

    press(&mut rt, "conflict-theirs:b.txt");
    assert_eq!(repo.read("b.txt"), "feature b\n");
    assert!(conflicts(&rt).is_empty());

    press(&mut rt, "operation-continue");
    assert_eq!(rt.state.notice, None);
    assert!(rt.state.in_progress.op.is_none());
    assert!(rt.find("operation-banner").is_none());
    assert_eq!(rt.state.commits[0].parents.len(), 2, "a merge commit");
    assert!(
      rt.state.commits[0]
        .summary
        .starts_with("Merge branch 'feature'")
    );
    assert!(rt.state.commit_message.text.is_empty());
  }

  #[test]
  fn the_context_menu_takes_ours_and_the_commit_box_commits_the_merge() {
    let repo = Conflicted::new("menu");
    let mut rt = repo.runtime();
    press(&mut rt, "nav:changes");
    right_click(&mut rt, "conflict:a.txt");
    assert!(rt.state.in_progress.menu.is_some());
    press(&mut rt, "menu:take-ours");
    assert!(rt.state.in_progress.menu.is_none());
    assert_eq!(repo.read("a.txt"), "one\nmain\nthree\n");

    right_click(&mut rt, "conflict:b.txt");
    repo.write("b.txt", "by hand\n");
    press(&mut rt, "menu:mark-resolved");
    assert!(conflicts(&rt).is_empty());

    rt.update(|s, _| s.commit_message = rune::TextEdit::new("Merge feature, keeping main"));
    rt.frame(1.0 / 60.0);
    press(&mut rt, "commit");
    assert_eq!(rt.state.notice, None, "nothing staged is fine for a merge");
    assert!(rt.state.in_progress.op.is_none());
    assert_eq!(rt.state.commits[0].summary, "Merge feature, keeping main");
    assert_eq!(repo.read("b.txt"), "by hand\n");
  }

  #[test]
  fn abort_asks_first_and_puts_the_branch_back() {
    let repo = Conflicted::new("abort");
    let mut rt = repo.runtime();
    press(&mut rt, "operation-abort");
    assert!(matches!(
      rt.state.confirm,
      Some(Confirm::AbortOperation(OperationKind::Merge))
    ));
    press(&mut rt, "confirm-cancel");
    assert!(
      rt.state.in_progress.op.is_some(),
      "cancel leaves the merge going"
    );

    press(&mut rt, "operation-abort");
    press(&mut rt, "confirm-ok");
    assert_eq!(rt.state.notice, None);
    assert!(rt.state.in_progress.op.is_none());
    assert!(rt.state.in_progress.files.is_empty());
    assert_eq!(repo.read("a.txt"), "one\nmain\nthree\n");
    assert!(
      rt.state.commit_message.text.is_empty(),
      "the untouched merge message goes with it"
    );
  }

  #[test]
  fn a_rebase_banner_counts_steps_and_skips() {
    let repo = Conflicted::new("rebase");
    repo.git(&["merge", "--abort"]);
    repo.git(&["checkout", "-q", "feature"]);
    repo.write("c.txt", "c\n");
    repo.git(&["add", "c.txt"]);
    repo.git(&["commit", "-q", "-m", "add c"]);
    repo.git_fails(&["rebase", "main"]);
    let mut rt = repo.runtime();
    let op = rt.state.in_progress.op.clone().unwrap();
    assert_eq!(op.describe(), "Rebasing feature onto main (1/2)");
    assert_eq!(
      rt.state.side_names(),
      ("main".to_string(), "feature".to_string()),
      "ours is the upstream"
    );
    press(&mut rt, "operation-continue");
    assert!(
      rt.state.notice.is_some(),
      "continuing with conflicts left says why"
    );
    rt.update(|s, _| s.notice = None);

    press(&mut rt, "operation-skip");
    assert_eq!(rt.state.notice, None);
    assert!(
      rt.state.in_progress.op.is_none(),
      "the second commit applies cleanly"
    );
    assert_eq!(rt.state.commits[0].summary, "add c");
    assert_eq!(rt.state.head.as_deref(), Some("feature"));
  }
}
