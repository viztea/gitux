//! Getting a repository to open without a terminal: Clone Repository… asks for a URL and where
//! to put it and clones in the background, then opens the clone in a tab; New Repository… picks
//! a folder, starts a repository there (or just opens the one already there) and opens it.
//! Both sit under Open Repository… in the tab bar's + and the repository switcher.

use std::path::{Path, PathBuf};
use std::sync::mpsc;

use gitux_git::setup::{clone_dir_name, clone_repo, init_repo};
use rune::{El, FileDialogOptions, TextEdit, Tx, col, el, row, text, text_input};
use rune_kit::Kit;

use crate::State;
use crate::modal::{Modal, Tone, button, disabled, field};
use crate::style::{self, ICON_GAP};

/// The Clone Repository dialog while it is open.
pub struct CloneDialog {
    pub url: TextEdit,
    /// The folder the clone goes in.
    pub parent: PathBuf,
    /// The clone's folder name; empty means the one the URL suggests.
    pub name: TextEdit,
    /// The clone running in the background, until it reports.
    running: Option<mpsc::Receiver<Result<PathBuf, String>>>,
    /// Why the last attempt failed.
    pub error: Option<String>,
}

impl CloneDialog {
    /// Where the clone will go.
    pub fn dest(&self) -> PathBuf {
        let name = self.name.text.trim();
        let name = if name.is_empty() { clone_dir_name(&self.url.text) } else { name.to_string() };
        self.parent.join(name)
    }

    pub fn running(&self) -> bool {
        self.running.is_some()
    }
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

impl State {
    /// Opens the Clone Repository dialog, putting clones beside the open repository.
    pub(crate) fn open_clone(&mut self) {
        self.tab_menu = false;
        let parent = self.repo.as_ref().and_then(|r| r.root().parent().map(Path::to_path_buf)).unwrap_or_else(home);
        let mut url = TextEdit::default();
        url.focused = true;
        self.tools.clone = Some(CloneDialog { url, parent, name: TextEdit::default(), running: None, error: None });
    }

    fn start_clone(&mut self) {
        let Some(d) = &mut self.tools.clone else { return };
        if d.running.is_some() {
            return;
        }
        let url = d.url.text.trim().to_string();
        if url.is_empty() {
            d.error = Some("Enter the URL to clone.".into());
            return;
        }
        let dest = d.dest();
        let (send, recv) = mpsc::channel();
        let waker = self.waker.clone();
        std::thread::spawn(move || {
            let result = clone_repo(&url, &dest).map_err(|e| e.to_string());
            if send.send(result).is_ok()
                && let Some(w) = waker
            {
                w();
            }
        });
        d.error = None;
        d.running = Some(recv);
    }

    fn pick_clone_parent(&mut self, tx: &mut Tx) {
        let directory = self.tools.clone.as_ref().map(|d| d.parent.clone());
        tx.open_folder(FileDialogOptions { title: "Clone Into".into(), directory, ..FileDialogOptions::new() }, |s: &mut State, picked, _| {
            if let (Ok(Some(dir)), Some(d)) = (picked, &mut s.tools.clone) {
                d.parent = dir;
            }
        });
    }

    /// Takes a finished clone: opens it, or shows why it failed. Returns whether anything
    /// changed.
    pub(crate) fn poll_clone(&mut self) -> bool {
        let Some(d) = &mut self.tools.clone else { return false };
        let Some(result) = d.running.as_ref().and_then(|r| r.try_recv().ok()) else { return false };
        d.running = None;
        match result {
            Ok(path) => {
                self.tools.clone = None;
                self.open_repo(&path);
            }
            Err(e) => d.error = Some(e),
        }
        true
    }

    /// Asks for a folder, starts a repository there unless it already has one, and opens it.
    pub(crate) fn pick_new_repo(&mut self, tx: &mut Tx) {
        self.tab_menu = false;
        tx.open_folder(FileDialogOptions { title: "New Repository In".into(), ..FileDialogOptions::new() }, |s: &mut State, picked, _| match picked {
            Ok(Some(dir)) => s.new_repo(&dir),
            Ok(None) => {}
            Err(e) => s.notice = Some(format!("Couldn't open the folder picker: {}", e.0)),
        });
    }

    pub(crate) fn new_repo(&mut self, dir: &Path) {
        if !dir.join(".git").exists()
            && let Err(e) = init_repo(dir, None)
        {
            self.notice = Some(e.to_string());
            return;
        }
        self.open_repo(dir);
    }
}

/// The Clone Repository and New Repository rows for a repository menu.
pub fn menu_rows() -> Vec<El> {
    let r = |key: &str, icon: &'static rune::Icon, label: &str| {
        row()
            .key(key.to_string())
            .w_full()
            .h(style::ROW_H + 6.0)
            .px(style::GUTTER)
            .gap(ICON_GAP)
            .items_center()
            .hover(style::raised())
            .child(style::glyph(icon, style::dim()))
            .child(text(label.to_string()).font(style::BODY).color(style::text()))
    };
    vec![
        r("clone-repo", &crate::icons::PULL, "Clone Repository…").on_press(|s: &mut State| s.open_clone()),
        r("new-repo", &crate::icons::FOLDER, "New Repository…").on_press_tx(|s: &mut State, tx: &mut Tx| s.pick_new_repo(tx)),
    ]
}

/// The Clone Repository dialog, when open.
pub fn view(s: &State, k: &Kit, layer: &mut Vec<El>) {
    let Some(d) = &s.tools.clone else { return };
    let busy = d.running();
    let url = text_input(&d.url, style::BODY)
        .key("clone-url")
        .label("Repository URL")
        .placeholder("https://… or git@host:team/app.git", style::faint())
        .color(style::text())
        .on_edit_opt(|s: &mut State| s.tools.clone.as_mut().map(|d| &mut d.url))
        .on_submit(|s: &mut State, _| s.start_clone());
    let suggested = clone_dir_name(&d.url.text);
    let name = text_input(&d.name, style::BODY)
        .key("clone-name")
        .label("Folder name")
        .placeholder(if suggested.is_empty() { "From the URL".to_string() } else { suggested }, style::faint())
        .color(style::text())
        .on_edit_opt(|s: &mut State| s.tools.clone.as_mut().map(|d| &mut d.name))
        .on_submit(|s: &mut State, _| s.start_clone());
    let parent = row()
        .w_full()
        .gap(8.0)
        .items_center()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(6.0)
                .child(style::label("Clone into"))
                .child(text(d.parent.display().to_string()).key("clone-parent").font(style::MONO_SMALL).color(style::text()).truncate_middle()),
        )
        .child(button("clone-choose", "Choose…", Tone::Plain).on_press_tx(|s: &mut State, tx: &mut Tx| s.pick_clone_parent(tx)));
    let dest = text(format!("→ {}", d.dest().display())).font(style::MONO_SMALL).color(style::faint()).truncate_middle();
    let mut m = Modal::new("clone", "Clone Repository", &crate::icons::PULL, |s| {
        // Closing while a clone runs leaves it to finish on its own; nothing opens.
        s.tools.clone = None;
    })
    .width(520.0)
    .child(field("Repository URL", url))
    .child(parent)
    .child(field("Folder name", name))
    .child(dest);
    if let Some(e) = &d.error {
        m = m.child(text(e.clone()).key("clone-error").font(style::MONO_SMALL).color(style::danger()).w_full().wrap_anywhere());
    }
    let ready = !busy && !d.url.text.trim().is_empty();
    let left = if busy { text("Cloning…").key("clone-progress").font(style::SMALL).color(style::dim()) } else { el() };
    m.footer_left(left)
        .action(button("clone-cancel", "Cancel", Tone::Plain).on_press(|s: &mut State| s.tools.clone = None))
        .action(if ready { button("clone-go", "Clone", Tone::Primary).on_press(|s: &mut State| s.start_clone()) } else { disabled("clone-go", "Clone", Tone::Primary) })
        .build(k, layer);
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use crate::tools::testing::*;
    use rune::TextEdit;

    #[test]
    fn clone_a_repository_into_a_folder_and_open_it() {
        let origin = Scratch::new("clone-origin");
        origin.commit("a.txt", "a\n", "from the origin");
        let here = Scratch::new("clone-here");
        here.commit("h.txt", "h\n", "here");
        let into = here.0.with_extension("clones");
        std::fs::remove_dir_all(&into).ok();
        let mut rt = here.open();

        rt.update(|s, _| s.tab_menu = true);
        press(&mut rt, "clone-repo");
        assert!(rt.state.tools.clone.is_some());
        assert!(says(&rt, "Clone Repository"));
        rt.update(|s, _| {
            let d = s.tools.clone.as_mut().unwrap();
            d.url = TextEdit::new(origin.0.to_str().unwrap());
            d.parent = into.clone();
        });
        settle(&mut rt);
        let name = origin.0.file_name().unwrap().to_string_lossy().into_owned();
        assert!(rt.state.tools.clone.as_ref().unwrap().dest().ends_with(&name), "the folder name comes from the URL");
        press(&mut rt, "clone-go");
        for _ in 0..300 {
            if rt.state.tools.clone.as_ref().is_none_or(|d| !d.running()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            rt.update(|s, _| {
                s.poll_clone();
            });
        }
        assert!(rt.state.tools.clone.is_none(), "{:?}", rt.state.tools.clone.as_ref().and_then(|d| d.error.clone()));
        assert_eq!(rt.state.commits[0].summary, "from the origin", "the clone opened");
        assert_eq!(rt.state.repo.as_ref().unwrap().root().canonicalize().unwrap(), into.join(&name).canonicalize().unwrap());
        std::fs::remove_dir_all(&into).ok();
    }

    #[test]
    fn a_failed_clone_says_why_and_stays_open() {
        let here = Scratch::new("clone-fail");
        here.commit("h.txt", "h\n", "here");
        let mut rt = here.open();
        rt.update(|s, _| {
            s.open_clone();
            let d = s.tools.clone.as_mut().unwrap();
            d.url = TextEdit::new("/nonexistent/gitux/nothing-here");
            d.parent = std::env::temp_dir();
        });
        press(&mut rt, "clone-go");
        for _ in 0..300 {
            if !rt.state.tools.clone.as_ref().unwrap().running() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            rt.update(|s, _| {
                s.poll_clone();
            });
        }
        settle(&mut rt);
        assert!(rt.state.tools.clone.as_ref().unwrap().error.is_some());
        assert!(rt.find("clone-error").is_some());
    }

    #[test]
    fn new_repository_starts_one_in_the_folder_and_opens_it() {
        let here = Scratch::new("new-repo");
        here.commit("h.txt", "h\n", "here");
        let fresh = here.0.with_extension("fresh");
        std::fs::remove_dir_all(&fresh).ok();
        let mut rt = here.open();
        rt.update(|s, _| s.tab_menu = true);
        press(&mut rt, "new-repo");
        assert!(rt.file_dialog().is_some());
        rt.resolve_file_dialog(Some(fresh.clone())).unwrap();
        settle(&mut rt);
        assert_eq!(rt.state.notice, None);
        assert!(fresh.join(".git").is_dir());
        assert_eq!(rt.state.repo.as_ref().unwrap().root().canonicalize().unwrap(), fresh.canonicalize().unwrap());
        assert!(rt.state.commits.is_empty());
        std::fs::remove_dir_all(&fresh).ok();
    }
}
