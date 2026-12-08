//! Switching repositories: the repository name in the sidebar opens a popover with Open
//! Repository… (the system folder picker) and the repositories opened recently, newest first.
//! The list is saved to `$XDG_CONFIG_HOME/gitux/recent` (or `~/.config/gitux/recent`).

use std::path::{Path, PathBuf};

use rune::{El, FileDialogOptions, Tx, col, el, row, text};
use rune_kit::{Kit, Popover};

use crate::style::{self, GUTTER, ICON_GAP};
use crate::State;

/// How many repositories the recent list keeps.
const KEEP: usize = 12;

/// `$XDG_CONFIG_HOME/gitux/recent`, or `~/.config/gitux/recent`.
pub fn path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("gitux").join("recent"))
}

pub fn load(path: &Path) -> Vec<PathBuf> {
    std::fs::read_to_string(path)
        .map(|s| s.lines().filter(|l| !l.trim().is_empty()).map(PathBuf::from).collect())
        .unwrap_or_default()
}

/// `list` with `root` moved to the front, at most `KEEP` long.
pub fn remember(list: &[PathBuf], root: &Path) -> Vec<PathBuf> {
    let mut out = vec![root.to_path_buf()];
    out.extend(list.iter().filter(|p| p.as_path() != root).cloned());
    out.truncate(KEEP);
    out
}

impl State {
    /// Puts the open repository at the top of the recent list, and saves the list.
    pub(crate) fn remember_repo(&mut self) {
        let Some(root) = self.repo.as_ref().map(|r| r.root().to_path_buf()) else { return };
        self.recent = remember(&self.recent, &root);
        if let Some(file) = &self.recent_path {
            let body: String = self.recent.iter().map(|p| format!("{}\n", p.display())).collect();
            let saved = file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(file, body));
            if let Err(e) = saved {
                self.notice = Some(format!("Couldn't save the recent repositories to {}: {e}", file.display()));
            }
        }
    }

    /// Opens the repository at `path` in this window, keeping the window's settings. A path
    /// that isn't in a repository leaves the current one open and says why.
    pub(crate) fn open_repo(&mut self, path: &Path) {
        self.repo_menu = false;
        let mut next = match Self::try_load(path) {
            Ok(s) => s,
            Err(e) => {
                self.notice = Some(e.to_string());
                return;
            }
        };
        next.recent = std::mem::take(&mut self.recent);
        next.recent_path = self.recent_path.take();
        let waker = self.waker.take();
        *self = next;
        if let Some(w) = waker {
            self.watch(w);
        }
        self.remember_repo();
    }
}

/// `path` with the home directory written `~`.
fn display(path: &Path) -> String {
    match std::env::var_os("HOME").map(PathBuf::from) {
        Some(home) if path.starts_with(&home) => format!("~/{}", path.strip_prefix(&home).map(|p| p.display().to_string()).unwrap_or_default()),
        _ => path.display().to_string(),
    }
}

fn recent_row(s: &State, path: &Path) -> El {
    let current = s.repo.as_ref().is_some_and(|r| r.root() == path);
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string());
    let target = path.to_path_buf();
    let mark = el().w(style::ICON).center();
    let mark = if current { mark.child(rune::icon(&rune_kit::glyphs::CHECK_SMALL, style::ICON).color(style::accent())) } else { mark };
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
                .child(text(name).font(if current { style::STRONG } else { style::BODY }).color(style::text()).truncate())
                .child(text(display(path)).font(style::MONO_SMALL).color(style::faint()).truncate_middle()),
        )
}

fn body(s: &State) -> El {
    let open = row()
        .key("open-repo")
        .w_full()
        .h(style::ROW_H + 6.0)
        .px(GUTTER)
        .gap(ICON_GAP)
        .items_center()
        .on_press_tx(|_: &mut State, tx: &mut Tx| {
            tx.open_folder(FileDialogOptions::new(), |s: &mut State, picked, _| match picked {
                Ok(Some(dir)) => s.open_repo(&dir),
                Ok(None) => {}
                Err(e) => s.notice = Some(format!("Couldn't open the folder picker: {}", e.0)),
            });
        })
        .child(style::glyph(&rune_kit::glyphs::FOLDER_OPEN, style::accent()))
        .child(text("Open Repository…").font(style::BODY).color(style::text()));
    let mut list = col().key("recent-list").w_full();
    if s.recent.is_empty() {
        list = list.child(row().h(style::ROW_H).pl(style::INDENT).items_center().child(text("Nothing yet").font(style::BODY).color(style::faint())));
    }
    for p in &s.recent {
        list = list.child(recent_row(s, p));
    }
    col()
        .key("repo-menu")
        .w_full()
        .py(4.0)
        .child(open)
        .child(style::hline())
        .child(row().w_full().h(style::ROW_H + 4.0).px(GUTTER).items_center().child(style::label("Recent")))
        .child(list)
}

/// The sidebar's title, which opens the repository popover.
pub fn switcher(s: &State, title: El, k: &Kit, layer: &mut Vec<El>) -> El {
    let trigger = title
        .key("repo-switcher")
        .on_press(|s: &mut State| s.repo_menu = !s.repo_menu)
        .child(rune::icon(&rune_kit::glyphs::CHEVRON_DOWN, 12.0).color(style::faint()));
    let mut pop = Popover::new("repo-popover")
        .trigger(trigger)
        .open(s.repo_menu)
        .width(320.0)
        .padding(0.0)
        .arrow(false)
        .surface_fill(style::panel())
        .on_close(|s: &mut State| s.repo_menu = false);
    if s.repo_menu {
        pop = pop.child(body(s));
    }
    pop.build(k, layer)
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
        assert!(!out.contains(&PathBuf::from(format!("/r{}", KEEP - 1))), "the oldest falls off");
    }
}
