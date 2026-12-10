//! Switching repositories: the repository name in the sidebar opens a popover
//! with Open Repository… (the system folder picker) and the repositories opened
//! recently, newest first. The list is saved to `$XDG_CONFIG_HOME/gitux/recent`
//! (or `~/.config/gitux/recent`).

use std::path::{Path, PathBuf};

use rune::{El, col, el, row, text};

use crate::State;
use crate::style::{self, GUTTER, ICON_GAP};

/// How many repositories the recent list keeps.
const KEEP: usize = 12;

/// `$XDG_CONFIG_HOME/gitux/recent`, or `~/.config/gitux/recent`.
/// `GITUX_CONFIG_DIR` names another folder for every file gitux keeps (a
/// portable setup, or a run that mustn't touch the real ones).
pub fn path() -> Option<PathBuf> {
  if let Some(dir) = std::env::var_os("GITUX_CONFIG_DIR").filter(|d| !d.is_empty()) {
    return Some(PathBuf::from(dir).join("recent"));
  }
  let base = std::env::var_os("XDG_CONFIG_HOME")
    .map(PathBuf::from)
    .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
  Some(base.join("gitux").join("recent"))
}

pub fn load(path: &Path) -> Vec<PathBuf> {
  std::fs::read_to_string(path)
    .map(|s| {
      s.lines()
        .filter(|l| !l.trim().is_empty())
        .map(PathBuf::from)
        .filter(|p| !is_linked_worktree(p))
        .collect()
    })
    .unwrap_or_default()
}

/// Whether `root` is a linked worktree: its `.git` is a file pointing into
/// another repository's `.git/worktrees/`. Those open from their repository's
/// sidebar, so they stay out of the recent list.
pub fn is_linked_worktree(root: &Path) -> bool {
  std::fs::read_to_string(root.join(".git")).is_ok_and(|s| {
    s.lines().any(|l| {
      l.strip_prefix("gitdir:").is_some_and(|d| {
        Path::new(d.trim())
          .parent()
          .is_some_and(|p| p.ends_with("worktrees"))
      })
    })
  })
}

/// `list` with `root` moved to the front, at most `KEEP` long. A linked
/// worktree isn't added.
pub fn remember(list: &[PathBuf], root: &Path) -> Vec<PathBuf> {
  let mut out = if is_linked_worktree(root) {
    Vec::new()
  } else {
    vec![root.to_path_buf()]
  };
  out.extend(
    list
      .iter()
      .filter(|p| p.as_path() != root && !is_linked_worktree(p))
      .cloned()
  );
  out.truncate(KEEP);
  out
}

impl State {
  /// Puts the open repository at the top of the recent list, and saves the
  /// list.
  pub(crate) fn remember_repo(&mut self) {
    let Some(root) = self.repo.as_ref().map(|r| r.root().to_path_buf()) else {
      return;
    };
    self.recent = remember(&self.recent, &root);
    if let Some(file) = &self.recent_path {
      let body: String = self
        .recent
        .iter()
        .map(|p| format!("{}\n", p.display()))
        .collect();
      let saved = file
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(file, body));
      if let Err(e) = saved {
        self.notice = Some(format!(
          "Couldn't save the recent repositories to {}: {e}",
          file.display()
        ));
      }
    }
  }
}

/// `path` with the home directory written `~`.
fn display(path: &Path) -> String {
  match std::env::var_os("HOME").map(PathBuf::from) {
    Some(home) if path.starts_with(&home) => format!(
      "~/{}",
      path
        .strip_prefix(&home)
        .map(|p| p.display().to_string())
        .unwrap_or_default()
    ),
    _ => path.display().to_string()
  }
}

fn recent_row(s: &State, path: &Path) -> El {
  let current = s.repo.as_ref().is_some_and(|r| r.root() == path);
  let name = path
    .file_name()
    .map(|n| n.to_string_lossy().into_owned())
    .unwrap_or_else(|| path.display().to_string());
  let target = path.to_path_buf();
  let mark = el().w(style::ICON).center();
  let mark = if current {
    mark.child(rune::icon(&rune_kit::glyphs::CHECK_SMALL, style::ICON).color(style::accent()))
  } else {
    mark
  };
  row()
    .key(format!("recent:{}", path.display()))
    .w_full()
    .h(style::ROW_H + 14.0)
    .px(GUTTER)
    .gap(ICON_GAP)
    .items_center()
    .on_press(move |s: &mut State| s.open_repo(&target))
    .child(mark)
    .child(
      col()
        .grow(1.0)
        .min_w(0.0)
        .child(text(name).font(style::BODY).color(style::text()).truncate())
        .child(
          text(display(path))
            .font(style::MONO_SMALL)
            .color(style::faint())
            .truncate_middle()
        )
    )
}

pub(crate) fn body(s: &State) -> El {
  let open = row()
    .key("open-repo")
    .w_full()
    .h(style::ROW_H + 6.0)
    .px(GUTTER)
    .gap(ICON_GAP)
    .items_center()
    .on_press_tx(crate::palette::pick_repo)
    .child(style::glyph(
      &rune_kit::glyphs::FOLDER_OPEN,
      style::accent()
    ))
    .child(
      text("Open Repository…")
        .font(style::BODY)
        .color(style::text())
    );
  let mut list = col().key("recent-list").w_full();
  if s.recent.is_empty() {
    list = list.child(
      row()
        .h(style::ROW_H)
        .pl(style::INDENT)
        .items_center()
        .child(text("Nothing yet").font(style::BODY).color(style::faint()))
    );
  }
  for p in &s.recent {
    list = list.child(recent_row(s, p));
  }
  let mut menu = col().key("repo-menu").w_full().py(4.0).child(open);
  for r in crate::clone::menu_rows() {
    menu = menu.child(r);
  }
  menu
    .child(style::hline())
    .child(
      row()
        .w_full()
        .h(style::ROW_H + 4.0)
        .px(GUTTER)
        .items_center()
        .child(style::label("Recent"))
    )
    .child(list)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn remember_moves_to_the_front_and_caps_the_list() {
    let list: Vec<PathBuf> = (0..KEEP).map(|i| PathBuf::from(format!("/r{i}"))).collect();
    let out = remember(&list, Path::new("/r3"));
    assert_eq!(out[0], PathBuf::from("/r3"));
    assert_eq!(out.len(), KEEP, "no duplicate");
    let out = remember(&list, Path::new("/new"));
    assert_eq!(out[0], PathBuf::from("/new"));
    assert_eq!(out.len(), KEEP);
    assert!(
      !out.contains(&PathBuf::from(format!("/r{}", KEEP - 1))),
      "the oldest falls off"
    );
  }
}
