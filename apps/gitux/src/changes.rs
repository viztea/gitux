//! The Local Changes page: unstaged and staged files on the left with the
//! commit box under them, the selected file's diff on the right. Click a file
//! to see its diff; double-click it, or use its Stage/Unstage button, to move
//! it across. Ctrl-click adds files to the selection and Shift-click takes a
//! run of them; staging, unstaging and discarding any selected file then act on
//! them all. Right-click an unstaged file to discard it; Discard All throws
//! away every unstaged change. Both ask first.

use gitux_git::{FileChange, Side};
use rune::{Cx, El, Key, ScrollSpec, TextEdit, Tx, col, el, oklch, row, text, text_input, tok};
use rune_kit::{Button, ButtonVariant, Checkbox, Kit};

use crate::confirm::Confirm;
use crate::style::{self, EDGE, GUTTER, ICON_GAP, ROW_H};
use crate::{State, detail, icons};

/// A commit message as summary line and description, the blank line between
/// them dropped.
pub(crate) fn split_message(msg: &str) -> (String, String) {
  let msg = msg.trim();
  match msg.split_once('\n') {
    Some((summary, body)) => (summary.trim_end().to_string(), body.trim().to_string()),
    None => (msg.to_string(), String::new())
  }
}

/// The message git gets: the summary, then a blank line and the description
/// when there is one.
pub(crate) fn join_message(summary: &str, body: &str) -> String {
  let (summary, body) = (summary.trim(), body.trim());
  if body.is_empty() {
    summary.to_string()
  } else {
    format!("{summary}\n\n{body}")
  }
}

impl State {
  /// The commit box's whole message.
  pub(crate) fn message_text(&self) -> String {
    join_message(&self.commit_message.text, &self.commit_body.text)
  }

  /// The message to commit: the commit box's, its description wrapped at the
  /// column the settings give (Commit › Wrap at column).
  pub(crate) fn message_to_commit(&self) -> String {
    let body = crate::settings::wrap_body(&self.commit_body.text, self.settings.commit.body_wrap);
    join_message(&self.commit_message.text, &body)
  }

  /// Fills the commit box with `msg`.
  pub(crate) fn set_message(&mut self, msg: &str) {
    let (summary, body) = split_message(msg);
    self.commit_message = TextEdit::new(summary);
    self.commit_body = TextEdit::new(body);
  }

  pub(crate) fn clear_message(&mut self) {
    self.commit_message = TextEdit::default();
    self.commit_body = TextEdit::default();
  }

  /// Shows the diff of the change at `path` on `side`.
  pub(crate) fn select_change(&mut self, side: Side, path: &str) {
    let Some(change) = self
      .status
      .side(side)
      .iter()
      .find(|f| f.path == path)
      .cloned()
    else {
      return;
    };
    let selection = (side, path.to_string());
    self.selected_change = Some(selection.clone());
    self.picked = vec![path.to_string()];
    self.in_progress.merge = None;
    self.clear_diff();
    let requested = change.clone();
    self.request_git(
      Some(crate::git_requests::ReadKind::Diff),
      move |repo| repo.working_versions(side, &requested),
      move |s, result| {
        if s.page == crate::Page::Changes && s.selected_change.as_ref() == Some(&selection) {
          s.show_diff(result, &change);
        }
      }
    );
  }

  /// Whether the file at `path` on `side` is in the selection.
  pub(crate) fn is_picked(&self, side: Side, path: &str) -> bool {
    self
      .selected_change
      .as_ref()
      .is_some_and(|(sd, a)| *sd == side && (a == path || self.picked.iter().any(|p| p == path)))
  }

  /// What an action on the file at `path` covers: the whole selection when that
  /// file is in it, in the list's order, otherwise just that file.
  pub(crate) fn targets(&self, side: Side, path: &str) -> Vec<String> {
    if !self.is_picked(side, path) || self.picked.len() < 2 {
      return vec![path.to_string()];
    }
    self
      .order(side)
      .into_iter()
      .filter(|p| self.picked.contains(p))
      .collect()
  }

  /// The files on `side` top to bottom as the list shows them: the tree's order
  /// in tree mode (its folded folders' files included), the status's otherwise.
  fn order(&self, side: Side) -> Vec<String> {
    let files = self.status.side(side);
    if self.widths.tree {
      let all = crate::filetree::rows(files.iter().map(|f| f.path.as_str()), |_| false);
      return all
        .iter()
        .filter_map(|r| match r {
          crate::filetree::Row::File { index, .. } => files.get(*index).map(|f| f.path.clone()),
          crate::filetree::Row::Folder { .. } => None
        })
        .collect();
    }
    files.iter().map(|f| f.path.clone()).collect()
  }

  /// A click on the file at `path`: alone it selects just that file (or clears
  /// the selection when it is the only one picked); with Ctrl it joins or
  /// leaves the selection; with Shift the selection becomes the run from the
  /// anchor to it.
  pub(crate) fn click_change(&mut self, side: Side, path: &str, mods: rune::Mods) {
    let same_side = self
      .selected_change
      .as_ref()
      .is_some_and(|(sd, _)| *sd == side);
    if mods.shift && same_side {
      let Some((_, anchor)) = self.selected_change.clone() else {
        return;
      };
      let order = self.order(side);
      let (Some(a), Some(b)) = (
        order.iter().position(|p| *p == anchor),
        order.iter().position(|p| p == path)
      ) else {
        return;
      };
      self.picked = order[a.min(b)..=a.max(b)].to_vec();
    } else if (mods.cmd || mods.ctrl) && same_side {
      if self.is_picked(side, path) {
        let rest: Vec<String> = self.picked.iter().filter(|p| *p != path).cloned().collect();
        match rest.last().cloned() {
          Some(anchor) => {
            self.select_change(side, &anchor);
            self.picked = rest;
          }
          None => self.clear_selection()
        }
      } else {
        let mut picked = std::mem::take(&mut self.picked);
        picked.push(path.to_string());
        self.select_change(side, path);
        self.picked = picked;
      }
    } else if self.is_picked(side, path) && self.picked.len() < 2 {
      self.clear_selection();
    } else {
      self.select_change(side, path);
    }
  }

  pub(crate) fn clear_selection(&mut self) {
    self.selected_change = None;
    self.picked.clear();
    self.clear_diff();
  }

  /// The paths a change covers in the index: a rename's old path too, so
  /// unstaging it puts both back.
  fn paths_of(change: &FileChange) -> Vec<String> {
    let mut paths = vec![change.path.clone()];
    paths.extend(change.from.clone());
    paths
  }

  /// Stages (from the unstaged list) or unstages (from the staged list) the
  /// change at `path`, or the whole selection when `path` is in it.
  pub(crate) fn toggle_stage(&mut self, side: Side, path: &str) {
    let targets = self.targets(side, path);
    let changes: Vec<FileChange> = self
      .status
      .side(side)
      .iter()
      .filter(|f| targets.contains(&f.path))
      .cloned()
      .collect();
    if changes.is_empty() {
      return;
    }
    let paths: Vec<String> = changes.iter().flat_map(Self::paths_of).collect();
    let followed = self.is_picked(side, path);
    let original_pick = self.selected_change.clone();
    let path = path.to_owned();
    self.run_then(
      move |r| {
        let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        match side {
          Side::Unstaged => r.stage(&refs),
          Side::Staged => r.unstage(&refs)
        }
      },
      move |s, moved| {
        // Preserve a selection the user made while the command ran.
        if !moved || (s.selected_change.is_some() && s.selected_change != original_pick) {
          return;
        }
        let other = match side {
          Side::Unstaged => Side::Staged,
          Side::Staged => Side::Unstaged
        };
        let there: Vec<String> = targets
          .into_iter()
          .filter(|p| s.status.side(other).iter().any(|f| &f.path == p))
          .collect();
        if (followed || there.len() == 1) &&
          let Some(anchor) = there.iter().find(|p| **p == path).or_else(|| there.first())
        {
          s.select_change(other, anchor);
          s.picked = there;
        }
      }
    );
  }

  pub(crate) fn stage_all(&mut self, side: Side) {
    self.stage_under(side, "");
  }

  /// Stages or unstages every change on `side` inside folder `dir` (all of them
  /// for "").
  pub(crate) fn stage_under(&mut self, side: Side, dir: &str) {
    let inside = |p: &str| {
      dir.is_empty() ||
        p.strip_prefix(dir)
          .is_some_and(|rest| rest.starts_with('/'))
    };
    let paths: Vec<String> = self
      .status
      .side(side)
      .iter()
      .filter(|f| inside(&f.path))
      .flat_map(Self::paths_of)
      .collect();
    self.run(move |r| {
      let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
      match side {
        Side::Unstaged => r.stage(&refs),
        Side::Staged => r.unstage(&refs)
      }
    });
  }

  /// Commits what's staged with the message in the commit box, then clears it.
  /// When amending, replaces HEAD instead, so nothing staged is fine: that just
  /// rewords it.
  pub(crate) fn commit(&mut self) {
    let message = self.message_to_commit();
    if self.commit_message.text.trim().is_empty() {
      self.notice = Some("Write a commit message first.".into());
      return;
    }
    let amend = self.amend;
    if self.status.staged.is_empty() && !amend && !self.merging() {
      self.notice = Some("Nothing is staged. Stage the changes to commit first.".into());
      return;
    }
    if self.committing || self.repo.is_none() {
      return;
    }
    let expected_branch = self.head.clone();
    let expected_tip = self.head_id.clone();
    self.committing = true;
    let draft = self.message_text();
    self.request_git(
      None,
      move |repo| {
        if repo.head_branch()? != expected_branch || repo.resolve("HEAD").ok() != expected_tip {
          return Err(gitux_git::Error::Git(
            "HEAD changed before committing. Review the branch and try again.".into()
          ));
        }
        repo.create_commit(&message, amend)
      },
      move |s, result| {
        s.committing = false;
        match result {
          Ok(()) => {
            s.clear_notice();
            if s.message_text() == draft && s.amend == amend {
              s.clear_message();
              s.amend = false;
            }
          }
          Err(gitux_git::Error::Hook { hook, output }) => {
            s.clear_notice();
            s.tools.hook_failure = Some(crate::tools::HookFailure { hook, output });
          }
          Err(error) => s.failure(error.to_string(), None)
        }
        s.refresh();
      }
    );
  }

  /// Turns amending on, filling an empty commit box with HEAD's message, or
  /// off, emptying the box if it still holds that message untouched.
  pub(crate) fn toggle_amend(&mut self) {
    self.request_git(
      Some(crate::git_requests::ReadKind::HeadMessage),
      |repo| Ok(repo.head_message()),
      |s, result| {
        let head = match result {
          Ok(head) => head,
          Err(error) => {
            s.notice = Some(error.to_string());
            return;
          }
        };
        if !s.amend {
          let Some(head) = head else {
            s.notice = Some("There is no commit to amend yet.".into());
            return;
          };
          s.amend = true;
          if s.message_text().is_empty() {
            s.set_message(&head);
          }
        } else {
          s.amend = false;
          if head.is_some_and(|h| {
            let (a, b) = split_message(&h);
            join_message(&a, &b) == s.message_text()
          }) {
            s.clear_message();
          }
        }
      }
    );
  }

  /// Asks to discard the unstaged change at `path` (the whole selection when
  /// `path` is in it), or all of them when `None`.
  pub(crate) fn ask_discard(&mut self, path: Option<&str>) {
    let targets = path.map(|p| self.targets(Side::Unstaged, p));
    let files: Vec<FileChange> = self
      .status
      .unstaged
      .iter()
      .filter(|f| targets.as_ref().is_none_or(|t| t.contains(&f.path)))
      .cloned()
      .collect();
    if !files.is_empty() {
      self.confirm = Some(Confirm::Discard(files));
      if !self.settings.general.confirm_discard {
        self.confirmed();
      }
    }
  }
}

/// A change's row; in a tree, `depth` places it and its folder isn't repeated.
fn file_row(
  s: &State, side: Side, f: &FileChange, depth: Option<usize>, k: &Kit, t: &tok::Theme
) -> El {
  let (letter, color) = detail::badge(f.kind);
  // The name reads first; its folder follows, dimmed, giving way from the left
  // when space runs out. A rename shows where it came from instead.
  let (dir, name) = match f.path.rsplit_once('/') {
    Some((dir, name)) => (dir.to_owned(), name.to_owned()),
    None => (String::new(), f.path.clone())
  };
  let dir = match (&f.from, depth) {
    (Some(from), _) => format!("from {from}"),
    (None, Some(_)) => String::new(),
    (None, None) => dir
  };
  let indent = depth.map_or(0.0, |d| d as f32 * crate::filetree::STEP + 16.0);
  let selected = s.is_picked(side, &f.path);
  let (p1, p2, p3) = (f.path.clone(), f.path.clone(), f.path.clone());
  let (action, icon) = match side {
    Side::Unstaged => ("Stage", &icons::STAGE),
    Side::Staged => ("Unstage", &icons::UNSTAGE)
  };
  let side_key = match side {
    Side::Unstaged => "unstaged",
    Side::Staged => "staged"
  };
  // The stage button shows on the row under the pointer and the selected one.
  let button = style::icon_button(icon, action)
    .on_press(move |s: &mut State| s.toggle_stage(side, &p3))
    .build(k)
    .key(format!("{side_key}-action:{}", f.path));
  let button = if selected {
    button
  } else {
    button.group_opacity(0.0, 1.0)
  };
  let mut item = row()
    .key(format!("{side_key}:{}", f.path))
    .w_full()
    .h(ROW_H)
    .gap(ICON_GAP)
    .pl(GUTTER - style::LIST_INSET + indent)
    .pr(EDGE - style::LIST_INSET)
    .items_center()
    .radius(style::ROW_R)
    .hover_group()
    .on_press_tx(move |s: &mut State, tx: &mut Tx| s.click_change(side, &p1, tx.mods()))
    .on_double_press(move |s: &mut State| s.toggle_stage(side, &p2))
    .child(detail::badge_el(letter, color))
    .child(text(name).font(style::BODY).color(t.text).truncate())
    .child(
      text(dir)
        .font(style::BODY)
        .color(style::faint())
        .truncate_head()
        .min_w(0.0)
        .shrink()
        .grow(1.0)
    )
    .child(button);
  if !selected {
    item = item.hover(style::raised());
  }
  if selected {
    item = style::selected(item);
  }
  crate::file_view::menu_trigger(item, &format!("{side_key}:{}", f.path), &f.path)
}

/// One list (unstaged or staged) under a header with its count and an all-files
/// button.
fn section(s: &State, side: Side, k: &Kit, t: &tok::Theme, layer: &mut Vec<El>) -> El {
  let files = s.status.side(side);
  let (title, all, all_icon, key) = match side {
    Side::Unstaged => (
      "Unstaged changes",
      "Stage all",
      &icons::STAGE_ALL,
      "unstaged"
    ),
    Side::Staged => (
      "Staged changes",
      "Unstage all",
      &icons::UNSTAGE_ALL,
      "staged"
    )
  };
  let mut header = row()
    .w_full()
    .h(style::STRIP_H)
    .pl(GUTTER)
    .pr(EDGE)
    .gap(ICON_GAP)
    .items_center()
    .fill(style::panel())
    .child(style::label(title))
    .child(style::count(files.len()))
    .child(el().grow(1.0));
  if side == Side::Unstaged {
    header = header.child(crate::layout::mode_button(s, k, "file-mode"));
  }
  if !files.is_empty() && side == Side::Unstaged {
    header = header.child(
      style::icon_button(&icons::DISCARD, "Discard all unstaged changes…")
        .on_press(|s: &mut State| s.ask_discard(None))
        .build(k)
        .key("discard-all")
    );
  }
  if !files.is_empty() {
    header = header.child(
      style::icon_button(all_icon, all)
        .on_press(move |s: &mut State| s.stage_all(side))
        .build(k)
        .key(format!("{key}-all"))
    );
  }
  let mut list = col()
    .key(format!("{key}-list"))
    .w_full()
    .px(style::LIST_INSET)
    .py(2.0);
  if files.is_empty() {
    let empty = match side {
      Side::Unstaged => "No unstaged changes",
      Side::Staged => "Nothing staged"
    };
    list = list.child(
      row()
        .h(ROW_H)
        .pl(style::INDENT)
        .items_center()
        .child(text(empty).font(style::BODY).color(style::faint()))
    );
  }
  // Only the rows on screen are built: an untracked build folder can hold tens
  // of thousands.
  use crate::filetree::Row;
  let rows = if s.widths.tree {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    files.iter().for_each(|f| f.path.hash(&mut h));
    let prefix = crate::filetree::fold_key(key, "");
    let mut folds: Vec<&String> = s.folded.iter().filter(|f| f.starts_with(&prefix)).collect();
    folds.sort();
    folds.hash(&mut h);
    let print = h.finish();
    let mut cache = s.change_trees.borrow_mut();
    match cache.iter().find(|(k, p, _)| *k == key && *p == print) {
      Some((_, _, rows)) => rows.clone(),
      None => {
        let rows = std::rc::Rc::new(crate::filetree::rows(
          files.iter().map(|f| f.path.as_str()),
          |p| s.folded.contains(&crate::filetree::fold_key(key, p))
        ));
        cache.retain(|(k, ..)| *k != key);
        cache.push((key, print, rows.clone()));
        rows
      }
    }
  } else {
    std::rc::Rc::new(
      (0..files.len())
        .map(|index| Row::File { index, depth: 0 })
        .collect()
    )
  };
  let (tree, kit, theme) = (s.widths.tree, std::rc::Rc::new(k.clone()), *t);
  let keyed = rows.clone();
  let virt = col()
    .key(format!("{key}-rows"))
    .w_full()
    .growth(rune::GrowthSpec::default())
    .virtual_rows(
      rows.len(),
      ROW_H,
      move |s: &State, i| {
        std::borrow::Cow::Owned(match &keyed[i] {
          Row::Folder { path, .. } => format!("folder-row:{key}:{path}"),
          Row::File { index, .. } => match s.status.side(side).get(*index) {
            Some(f) => format!("{key}:{}", f.path),
            None => format!("{key}:#{i}")
          }
        })
      },
      move |s: &State, i| match &rows[i] {
        Row::Folder { path, name, depth, files } => {
          let dir = path.clone();
          let (help, icon) = match side {
            Side::Unstaged => ("Stage folder", &icons::STAGE),
            Side::Staged => ("Unstage folder", &icons::UNSTAGE)
          };
          let button = style::icon_button(icon, help)
            .on_press(move |s: &mut State| s.stage_under(side, &dir))
            .build(&kit)
            .key(format!("{key}-folder-action:{path}"));
          let row = crate::filetree::folder_row(s, key, path, name, *depth, *files, Some(button));
          crate::file_view::menu_trigger(row, &format!("folder-row:{key}:{path}"), path)
        }
        Row::File { index, depth } => match s.status.side(side).get(*index) {
          Some(f) => file_row(s, side, f, tree.then_some(*depth), &kit, &theme),
          None => el()
        }
      }
    );
  list = list.child(virt);
  // The open menu of one of these rows, built here since the rows can't reach
  // the layer.
  if let Some((row, path, _)) = &s.file_view.menu {
    if row.starts_with(&format!("folder-row:{key}:")) {
      list = list.child(crate::ignore::folder_menu(
        s,
        el(),
        row,
        path,
        side,
        k,
        layer
      ));
    } else if row.starts_with(&format!("{key}:")) {
      list = list.child(crate::file_view::file_menu(
        s,
        el(),
        row,
        path,
        Some(side),
        k,
        layer
      ));
    }
  }
  col()
    .w_full()
    .grow(1.0)
    .min_h(0.0)
    .child(header)
    .child(style::scrolls(
      col()
        .key(format!("{key}-scroll"))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .child(list)
    ))
}

/// Ctrl+Enter in either commit field commits.
fn commit_keys(s: &mut State, k: &rune::KeyEvent, _: &mut Tx) -> bool {
  if k.key == Key::Enter && k.mods.cmd {
    s.commit();
    return true;
  }
  false
}

/// A field in the commit box: a soft well that shows an edge while typed in.
fn well(field: El, focused: bool) -> El {
  style::field_box(col().w_full().px(8.0).py(5.0), focused).child(field)
}

/// The commit box: a summary line with its length, the description under it,
/// then Amend and the commit button.
fn commit_box(s: &State, k: &Kit, t: &tok::Theme) -> El {
  let summary = text_input(&s.commit_message, style::BODY)
    .key("commit-message")
    .label("Commit summary")
    .placeholder("Summary", style::faint())
    .color(t.text)
    .w_full()
    .on_edit(|s: &mut State| &mut s.commit_message)
    .on_key_preview(|s: &mut State, k, tx| {
      // The summary is one line: Enter goes on to the description.
      if k.key == Key::Enter && !k.mods.cmd && !k.mods.shift {
        s.commit_message.focused = false;
        s.commit_body.focused = true;
        return true;
      }
      commit_keys(s, k, tx)
    });
  let body = text_input(&s.commit_body, style::BODY)
    .key("commit-body")
    .label("Commit description")
    .placeholder("Description", style::faint())
    .color(t.text)
    .w_full()
    .on_edit(|s: &mut State| &mut s.commit_body)
    .on_key_preview(commit_keys);
  let used = s.commit_message.text.chars().count();
  // The summary's length guide is a setting (Commit › Summary length).
  let guide = s.settings.commit.summary_guide as usize;
  let length = text(if used == 0 {
    String::new()
  } else {
    used.to_string()
  })
  .key("commit-length")
  .font(style::MONO_SMALL)
  .color(if used > guide {
    oklch(0.78, 0.15, 75.0)
  } else {
    style::faint()
  })
  .help(format!("Summaries read best under {guide} characters"));
  let staged = s.status.staged.len();
  let label = match (s.amend, staged) {
    (true, _) => "Amend Last Commit".to_string(),
    (false, _) if s.merging() => "Commit Merge".to_string(),
    (false, 0) => "Commit".to_string(),
    (false, 1) => "Commit 1 file".to_string(),
    (false, n) => format!("Commit {n} files")
  };
  let ready = staged > 0 || s.amend || (s.merging() && s.in_progress.files.is_empty());
  col()
    .key("commit-box")
    .w_full()
    .gap(6.0)
    .px(GUTTER)
    .pt(8.0)
    .pb(GUTTER)
    .child(
      row()
        .w_full()
        .h(ROW_H)
        .items_center()
        .child(style::label("Commit"))
        .child(el().grow(1.0))
        .child(length)
    )
    .child(well(summary, s.commit_message.focused))
    // The description takes whatever height the box is dragged to, three lines at least,
    // and scrolls past that.
    .child(
      well(
        style::scrolls(
          col()
            .key("scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec { stick_bottom: false })
            .child(body.animate_edit_layout())
        ),
        s.commit_body.focused
      )
      .key("commit-body-well")
      .grow(1.0)
      .min_h(0.0)
      .on_press(|s: &mut State| {
        // A press below the text still lands in the description.
        s.commit_message.focused = false;
        s.commit_body.focused = true;
      })
    )
    .child(
      row()
        .w_full()
        .h(24.0)
        .mt(2.0)
        .items_center()
        .child(
          Checkbox::new(s.amend)
            .label("Amend")
            .on_toggle(|s: &mut State| s.toggle_amend())
            .build(k)
            .key("amend")
        )
        .child(el().grow(1.0))
        .child(
          Button::new(if s.committing {
            "Committing…"
          } else {
            &label
          })
          .disabled(s.committing)
          .icon(&rune_kit::glyphs::CHECK)
          .variant(if ready {
            ButtonVariant::Submit
          } else {
            ButtonVariant::Neutral
          })
          .on_press(|s: &mut State| s.commit())
          .build(k)
          .key("commit")
        )
    )
}

pub fn view(s: &State, cx: &mut Cx<State>, t: &tok::Theme, layer: &mut Vec<El>) -> El {
  let k = style::kit(cx.system_dark());
  let mut left = col()
    .key("changes-lists")
    .w(s.widths.get(crate::layout::Pane::Changes))
    .self_stretch()
    .min_h(0.0);
  if let Some(conflicts) = crate::operation::conflicts_section(s, &k, t, layer) {
    left = left.child(conflicts).child(style::hline());
  }
  let left = left
    .child(section(s, Side::Unstaged, &k, t, layer))
    .child(crate::layout::grip(crate::layout::Pane::Staged))
    .child(
      col()
        .key("staged-pane")
        .w_full()
        .h(s.widths.get(crate::layout::Pane::Staged))
        .shrink()
        .min_h(0.0)
        .child(section(s, Side::Staged, &k, t, layer))
    )
    .child(crate::layout::grip(crate::layout::Pane::Commit))
    .child(
      commit_box(s, &k, t)
        .h(s.widths.get(crate::layout::Pane::Commit))
        .shrink()
        .fill(style::panel())
    );
  let right = if let Some(m) = &s.in_progress.merge {
    crate::merge_view::view(s, m, &k, t)
  } else if s.selected_change.is_some() {
    detail::diff(s, &k, t, layer)
  } else {
    let msg = if s.status.is_clean() && s.in_progress.files.is_empty() {
      "Nothing to commit, working tree clean"
    } else {
      "Select a file to see its changes"
    };
    col()
      .key("changes-empty")
      .grow(1.0)
      .self_stretch()
      .center()
      .child(text(msg).font(style::BODY).color(style::faint()))
  };
  row()
    .key("changes")
    .w_full()
    .grow(1.0)
    .min_h(0.0)
    .child(style::island(left))
    .child(crate::layout::grip(crate::layout::Pane::Changes))
    .child(style::island(right.self_stretch()))
}

#[cfg(test)]
mod tests {
  use super::{join_message, split_message};

  #[test]
  fn a_message_splits_into_summary_and_description_and_back() {
    assert_eq!(
      split_message("Fix it\n\nBecause.\nMore."),
      ("Fix it".into(), "Because.\nMore.".into())
    );
    assert_eq!(
      split_message("  Only a summary \n"),
      ("Only a summary".into(), String::new())
    );
    assert_eq!(join_message("Fix it", "Because."), "Fix it\n\nBecause.");
    assert_eq!(join_message(" Fix it ", "  "), "Fix it");
    let (a, b) = split_message("Merge branch 'x'\n\n# Conflicts:\n#\ta.txt\n");
    assert_eq!(
      join_message(&a, &b),
      "Merge branch 'x'\n\n# Conflicts:\n#\ta.txt"
    );
  }
}
