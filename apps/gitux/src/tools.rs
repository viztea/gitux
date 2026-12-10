//! Git tools beyond the everyday views, gathered in one place: their state in [`Tools`], their
//! dialogs drawn by [`view`], and their palette commands in [`COMMANDS`].
//!
//! - Bisect (`bisect`): marks from the commit menu, chips in the history, a banner to step it.
//! - Several commits picked in the history to cherry-pick or revert together (`picks`).
//! - Patches (`patches`): save commits as patch files, apply a patch.
//! - Clone Repository and New Repository (`clone`).
//! - Submodule update and clone (`submodules`).
//! - A signed commit's verification badge in its details (`signature`).
//! - The reflog (`reflog`), to find and restore commits lost to resets and rebases.
//! - A commit refused by a hook (`pre-commit`, `commit-msg`) opens a dialog naming the hook
//!   with everything it printed, rather than a one-line notice.

use gitux_git::Repo;
use rune::{El, ScrollSpec, Tx, col, text};
use rune_kit::Kit;

use crate::State;
use crate::modal::{Modal, Tone, button};
use crate::style;

/// The tools' state, one field of [`State`].
#[derive(Default)]
pub struct Tools {
    /// The hook that refused the last commit, and what it printed.
    pub hook_failure: Option<HookFailure>,
    /// The bisect in progress, read with each snapshot.
    pub bisect: Option<gitux_git::bisect::Bisect>,
    /// Commits picked together in the history (`picks`), by id; one alone means none.
    pub picked_commits: Vec<String>,
    /// The submodule whose context menu is open, and where it was opened.
    pub submodule_menu: Option<(String, rune::PointerPress)>,
    /// The Clone Repository dialog, while it is open.
    pub clone: Option<crate::clone::CloneDialog>,
    /// The commit whose signature was last checked, and what checking found (`None`: unsigned).
    pub signature: Option<(String, Option<gitux_git::signature::SignatureCheck>)>,
    /// The signature being verified off the UI thread.
    pub verifying: crate::signature::Verifying,
    /// The reflog dialog, while it is open.
    pub reflog: Option<crate::reflog::ReflogDialog>,
    /// Which of the tools' context-menu submenus is open, by key.
    pub submenu: Option<String>,
}

/// A hook's refusal, as its dialog shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookFailure {
    pub hook: String,
    pub output: String,
}

/// The tools' palette commands.
pub const COMMANDS: &[crate::palette::Command] = &[
    crate::palette::Command { id: "repo.clone", title: "Clone repository…", keys: None, run: |s, _| s.open_clone() },
    crate::palette::Command { id: "repo.new", title: "New repository…", keys: None, run: |s, tx| s.pick_new_repo(tx) },
    crate::palette::Command { id: "tools.reflog", title: "Show reflog…", keys: None, run: |s, _| s.open_reflog("HEAD") },
    crate::palette::Command { id: "submodules.update", title: "Update all submodules", keys: None, run: |s, _| s.update_submodules(None, true) },
    crate::palette::Command { id: "tools.apply-patch", title: "Apply patch…", keys: None, run: |s, tx| s.pick_patch(tx) },
];

impl State {
    /// Like `run`, but a hook's refusal opens the hook dialog instead of the notice bar.
    pub(crate) fn run_catching_hooks(&mut self, f: impl FnOnce(&Repo) -> Result<(), gitux_git::Error>) -> bool {
        let mut hook = None;
        let ok = self.run(|r| match f(r) {
            Err(gitux_git::Error::Hook { hook: h, output }) => {
                hook = Some(HookFailure { hook: h.clone(), output: output.clone() });
                Err(gitux_git::Error::Hook { hook: h, output })
            }
            other => other,
        });
        if let Some(h) = hook {
            self.notice = None;
            self.tools.hook_failure = Some(h);
        }
        ok
    }
}

/// A block of monospaced output in a scrolling box.
pub(crate) fn output_box(key: &str, output: &str, height: f32) -> El {
    let shown = if output.trim().is_empty() { "(it printed nothing)" } else { output };
    let lines = col()
        .w_full()
        .px(10.0)
        .py(8.0)
        .child(text(shown.to_string()).font(style::MONO).color(style::text()).w_full().wrap_anywhere());
    style::scrolls(
        col()
            .key(key.to_string())
            .w_full()
            .h(height)
            .radius(5.0)
            .fill(style::bg())
            .border(1.0, style::line())
            .scroll(ScrollSpec { stick_bottom: false })
            .child(lines),
    )
}

fn hook_dialog(h: &HookFailure, k: &Kit, layer: &mut Vec<El>) {
    Modal::new("hook-failure", format!("The {} hook stopped the commit", h.hook), &crate::icons::WARNING, |s| s.tools.hook_failure = None)
        .tint(style::danger())
        .width(620.0)
        .description("Nothing was committed and your message is kept. Fix what the hook reports, then commit again.")
        .child(output_box("hook-output", &h.output, 260.0))
        .action(button("hook-copy", "Copy Output", Tone::Plain).on_press_tx(|s: &mut State, tx: &mut Tx| {
            if let Some(h) = &s.tools.hook_failure {
                tx.copy(h.output.clone());
            }
        }))
        .action(button("hook-close", "Close", Tone::Primary).on_press(|s: &mut State| s.tools.hook_failure = None))
        .build(k, layer);
}

/// The tools' dialogs, over everything else.
pub fn view(s: &State, k: &Kit, layer: &mut Vec<El>) {
    crate::reflog::view(s, k, layer);
    crate::clone::view(s, k, layer);
    if let Some(h) = &s.tools.hook_failure {
        hook_dialog(h, k, layer);
    }
}

/// Scratch repositories and runtime helpers for the tools' UI tests.
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
pub(crate) mod testing {
    use crate::{State, view};
    use rune::{Env, Runtime};
    use std::path::PathBuf;

    /// A throwaway repository with an identity and no signing, removed on drop.
    pub struct Scratch(pub PathBuf);

    impl Scratch {
        pub fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gitux-tools-{name}-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            std::fs::create_dir_all(&dir).unwrap();
            let s = Scratch(dir);
            s.git(&["init", "-q", "-b", "main"]);
            for (k, v) in [
                ("user.name", "Tester"),
                ("user.email", "t@example.com"),
                ("commit.gpgsign", "false"),
                ("tag.gpgsign", "false"),
                ("core.hooksPath", ".git/hooks"),
            ] {
                s.git(&["config", k, v]);
            }
            s
        }

        pub fn git(&self, args: &[&str]) -> String {
            let out = std::process::Command::new("git").args(args).current_dir(&self.0).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        }

        /// Writes `path`, commits it as `msg`, and returns the commit's id.
        pub fn commit(&self, path: &str, contents: &str, msg: &str) -> String {
            std::fs::write(self.0.join(path), contents).unwrap();
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "-m", msg]);
            self.git(&["rev-parse", "HEAD"])
        }

        /// An executable hook script.
        pub fn hook(&self, name: &str, body: &str) {
            use std::os::unix::fs::PermissionsExt;
            let p = self.0.join(".git/hooks").join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        pub fn open(&self) -> Runtime<State> {
            let env = Env { system_dark: true, scale: 2.0 };
            let mut rt = Runtime::new(State::load(self.0.clone()), view, (1100.0, 700.0), env);
            rt.frame(0.0);
            rt
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    pub fn settle(rt: &mut Runtime<State>) {
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
    }

    pub fn press(rt: &mut Runtime<State>, key: &str) {
        settle(rt);
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle(rt);
    }

    pub fn right_click(rt: &mut Runtime<State>, key: &str) {
        settle(rt);
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no {key}"));
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        settle(rt);
    }

    /// Whether some element on screen reads exactly `words`.
    pub fn says(rt: &Runtime<State>, words: &str) -> bool {
        rt.elements().iter().any(|e| !e.exiting && e.text.as_deref() == Some(words))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::testing::*;
    use rune::TextEdit;

    #[test]
    fn a_hook_that_refuses_the_commit_opens_its_output() {
        let repo = Scratch::new("hook");
        repo.commit("a.txt", "a\n", "first");
        repo.hook("pre-commit", "echo 'eslint: 2 problems'\necho 'src/a.js:3 no-unused-vars' >&2\nexit 1");
        std::fs::write(repo.0.join("a.txt"), "b\n").unwrap();
        repo.git(&["add", "a.txt"]);
        let mut rt = repo.open();
        press(&mut rt, "nav:changes");
        rt.update(|s, _| s.commit_message = TextEdit::new("second"));
        press(&mut rt, "commit");

        let h = rt.state.tools.hook_failure.clone().expect("the hook dialog opens");
        assert_eq!(h.hook, "pre-commit");
        assert!(h.output.contains("eslint: 2 problems") && h.output.contains("no-unused-vars"));
        assert_eq!(rt.state.notice, None, "no notice bar as well");
        assert!(says(&rt, "The pre-commit hook stopped the commit"));
        assert!(rt.find("hook-output").is_some());
        assert_eq!(rt.state.commit_message.text, "second", "the message stays to try again");
        assert_eq!(rt.state.commits.len(), 1);

        press(&mut rt, "hook-close");
        assert!(rt.state.tools.hook_failure.is_none());
    }
}
