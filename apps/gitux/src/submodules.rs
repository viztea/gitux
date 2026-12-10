//! Submodule actions: a submodule's context menu in the sidebar updates it to the commit the
//! repository records (cloning it first when it isn't yet), and the palette updates them all.
//! Updates fetch, so they run in the background like a fetch does.

use gitux_git::{RemoteJob, Submodule, SubmoduleState};
use rune::{El, PointerPress, Tx};
use rune_kit::{Kit, MenuItem, context_menu};

use crate::State;
use crate::style::MenuGlyph;

impl State {
    /// Updates submodule `path`, or every one; `init` clones those not cloned yet.
    pub(crate) fn update_submodules(&mut self, path: Option<String>, init: bool) {
        self.tools.submodule_menu = None;
        if self.op.is_some() {
            self.notice = Some("Wait for the fetch, pull or push running now to finish.".into());
            return;
        }
        self.start_job(RemoteJob::SubmoduleUpdate { path, init });
    }
}

/// Submodule `m`'s sidebar row `item`, with its context menu.
pub fn menu(s: &State, m: &Submodule, item: El, k: &Kit, layer: &mut Vec<El>) -> El {
    let p = m.path.clone();
    let item = item.on_secondary_press(move |s: &mut State, at: PointerPress, _: &mut Tx| s.tools.submodule_menu = Some((p.clone(), at)));
    let point = s.tools.submodule_menu.as_ref().filter(|(p, _)| *p == m.path).map(|(_, at)| *at);
    if point.is_none() {
        return item;
    }
    let (a, b) = (m.path.clone(), m.path.clone());
    let update = match m.state {
        SubmoduleState::Uninitialized => MenuItem::new("Clone and Check Out").key("menu:submodule-init"),
        SubmoduleState::Moved => MenuItem::new("Check Out Recorded Commit").key("menu:submodule-update"),
        _ => MenuItem::new("Update").key("menu:submodule-update"),
    };
    let init = m.state == SubmoduleState::Uninitialized;
    context_menu(format!("submodule-menu:{}", m.path), item, point)
        .item(update.glyph(&crate::icons::FETCH).disabled(m.state == SubmoduleState::Conflicted).on_select(move |s: &mut State| s.update_submodules(Some(a.clone()), init)))
        .separator()
        .item(MenuItem::new("Copy Path").key("menu:submodule-copy").glyph(&crate::icons::COPY).on_select_tx(move |s: &mut State, tx: &mut Tx| {
            s.tools.submodule_menu = None;
            tx.copy(b.clone());
        }))
        .on_close(|s: &mut State| s.tools.submodule_menu = None)
        .build(k, layer)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use crate::tools::testing::*;
    use gitux_git::SubmoduleState;

    #[test]
    fn the_sidebar_menu_puts_a_moved_submodule_back() {
        let lib = Scratch::new("submodule-lib");
        let first = lib.commit("l.txt", "1\n", "lib one");
        let second = lib.commit("l.txt", "2\n", "lib two");
        let repo = Scratch::new("submodule-app");
        repo.commit("a.txt", "a\n", "app");
        repo.git(&["-c", "protocol.file.allow=always", "submodule", "add", "-q", lib.0.to_str().unwrap(), "lib"]);
        repo.git(&["commit", "-q", "-m", "add lib"]);
        let in_lib = |args: &[&str]| {
            let out = std::process::Command::new("git").args(args).current_dir(repo.0.join("lib")).output().unwrap();
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        };
        in_lib(&["checkout", "-q", &first]);

        let mut rt = repo.open();
        assert_eq!(rt.state.submodules[0].state, SubmoduleState::Moved);
        right_click(&mut rt, "submodule:lib");
        assert!(says(&rt, "Check Out Recorded Commit"));
        press(&mut rt, "menu:submodule-update");
        assert!(rt.state.op.is_some(), "it runs in the background");
        for _ in 0..200 {
            std::thread::sleep(std::time::Duration::from_millis(10));
            rt.update(|s, _| {
                s.poll();
            });
            if rt.state.op.is_none() {
                break;
            }
        }
        assert_eq!(rt.state.notice, None);
        assert_eq!(in_lib(&["rev-parse", "HEAD"]), second);
        assert_eq!(rt.state.submodules[0].state, SubmoduleState::Current);
    }
}
