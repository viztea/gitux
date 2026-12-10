//! Several commits picked in the history at once: Ctrl-click adds or removes one, Shift-click
//! takes the run from the selected commit. The commit menu then cherry-picks or reverts them
//! all, in history order; a conflict on the way stops for the merge view, and the banner's
//! Continue goes on with the rest.

use gitux_git::LabelKind;
use rune::Mods;
use rune_kit::MenuItem;

use crate::State;
use crate::style::MenuGlyph;

impl State {
    /// A click on history row `i`, with the modifier keys held.
    pub(crate) fn click_commit(&mut self, i: usize, mods: Mods) {
        let Some(id) = self.commits.get(i).map(|c| c.id.clone()) else { return };
        let picked = &mut self.tools.picked_commits;
        if mods.cmd || mods.ctrl {
            if picked.is_empty()
                && let Some(anchor) = self.selected.and_then(|a| self.commits.get(a))
            {
                picked.push(anchor.id.clone());
            }
            if let Some(at) = picked.iter().position(|p| *p == id) {
                picked.remove(at);
                if self.selected == Some(i)
                    && let Some(j) = picked.last().and_then(|l| self.commits.iter().position(|c| &c.id == l))
                {
                    self.select(j);
                }
            } else {
                picked.push(id);
                self.select(i);
            }
            return;
        }
        if mods.shift
            && let Some(anchor) = self.selected
        {
            let shown = self.visible();
            let (Some(a), Some(b)) = (shown.iter().position(|&j| j == anchor), shown.iter().position(|&j| j == i)) else { return };
            let (lo, hi) = (a.min(b), a.max(b));
            self.tools.picked_commits = shown[lo..=hi].iter().map(|&j| self.commits[j].id.clone()).collect();
            return;
        }
        self.tools.picked_commits.clear();
        // Clicking the selected commit again closes its details, as in a blame.
        if self.selected == Some(i) && self.detail.is_some() {
            self.close_commit();
        } else {
            self.select(i);
        }
    }

    /// Whether commit `id` is one of several picked.
    pub(crate) fn commit_picked(&self, id: &str) -> bool {
        self.tools.picked_commits.len() > 1 && self.tools.picked_commits.iter().any(|p| p == id)
    }

    /// The picked commits, oldest first, when `id` is one of several picked; otherwise just `id`.
    pub(crate) fn commits_for(&self, id: &str) -> Vec<String> {
        if !self.commit_picked(id) {
            return vec![id.to_string()];
        }
        // The history lists children before parents, so walking it backwards is oldest first.
        self.commits.iter().rev().filter(|c| self.tools.picked_commits.contains(&c.id)).map(|c| c.id.clone()).collect()
    }

    fn pick_many(&mut self, ids: Vec<String>, revert: bool) {
        self.commit_menu = None;
        let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
        let ok = if revert {
            // Undo the newest first, so each revert applies to what came after it.
            let newest_first: Vec<&str> = ids.iter().rev().copied().collect();
            self.run(|r| r.revert_commits(&newest_first))
        } else {
            self.run(|r| r.cherry_pick_commits(&ids))
        };
        // On success, or stopped on a conflict, the pick is done with.
        if ok || self.in_progress.op.is_some() {
            self.tools.picked_commits.clear();
        }
    }
}

fn short(id: &str) -> &str {
    &id[..id.len().min(7)]
}

/// The commit menu's cherry-pick item for commit `c`, for it or for every commit picked with it.
pub fn cherry_pick_item(s: &State, c: &gitux_git::CommitSummary) -> MenuItem {
    let ids = s.commits_for(&c.id);
    let head = s.head_name();
    // Picking HEAD's own commit onto it does nothing.
    let head_id = s.commits.iter().find(|c| c.labels.iter().any(|l| l.kind == LabelKind::Branch { head: true })).map(|c| c.id.clone());
    let has_head = head_id.is_some_and(|h| ids.contains(&h));
    let label = match ids.len() {
        1 => format!("Cherry-pick {} onto {head}", short(&c.id)),
        n => format!("Cherry-pick {n} commits onto {head}"),
    };
    MenuItem::new(label)
        .key("menu:commit-cherry-pick")
        .glyph(&crate::icons::CHERRY_PICK)
        .disabled(has_head)
        .on_select(move |s: &mut State| s.pick_many(ids.clone(), false))
}

/// The commit menu's revert item for commit `c`, for it or for every commit picked with it.
pub fn revert_item(s: &State, c: &gitux_git::CommitSummary) -> MenuItem {
    let ids = s.commits_for(&c.id);
    let label = match ids.len() {
        1 => format!("Revert {}", short(&c.id)),
        n => format!("Revert {n} commits"),
    };
    MenuItem::new(label).key("menu:commit-revert").glyph(&crate::icons::REVERT).on_select(move |s: &mut State| s.pick_many(ids.clone(), true))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use crate::tools::testing::*;
    use rune::Mods;

    fn ctrl() -> Mods {
        Mods { ctrl: true, cmd: true, ..Default::default() }
    }

    #[test]
    fn ctrl_and_shift_pick_several_then_the_menu_cherry_picks_them_in_order() {
        let repo = Scratch::new("picks");
        repo.commit("a.txt", "a\n", "base");
        repo.git(&["switch", "-q", "-c", "topic"]);
        let ids: Vec<String> = (1..=3).map(|n| repo.commit(&format!("f{n}.txt"), "x\n", &format!("topic {n}"))).collect();
        repo.git(&["switch", "-q", "main"]);
        let mut rt = repo.open();
        let at = |rt: &rune::Runtime<crate::State>, id: &str| rt.state.commits.iter().position(|c| c.id == id).unwrap();

        // Shift takes the run from the selected commit.
        let (one, three) = (at(&rt, &ids[0]), at(&rt, &ids[2]));
        rt.update(|s, _| {
            s.click_commit(three, Mods::default());
            s.click_commit(one, Mods { shift: true, ..Default::default() });
        });
        assert_eq!(rt.state.tools.picked_commits.len(), 3);
        // Ctrl takes one out, and puts it back.
        let two = at(&rt, &ids[1]);
        rt.update(|s, _| s.click_commit(two, ctrl()));
        assert_eq!(rt.state.tools.picked_commits.len(), 2);
        assert!(!rt.state.commit_picked(&ids[1]));
        rt.update(|s, _| s.click_commit(two, ctrl()));
        assert!(rt.state.commit_picked(&ids[1]));

        right_click(&mut rt, &format!("commit:{}", ids[1]));
        assert!(says(&rt, "Cherry-pick 3 commits onto main"), "the menu speaks for the pick");
        assert!(says(&rt, "Revert 3 commits"));
        press(&mut rt, "menu:commit-cherry-pick");
        assert_eq!(rt.state.notice, None);
        assert_eq!(repo.git(&["log", "-3", "--format=%s", "main"]), "topic 3\ntopic 2\ntopic 1", "oldest first");
        assert!(rt.state.tools.picked_commits.is_empty());

        // A plain click picks nothing more.
        rt.update(|s, _| s.click_commit(0, Mods::default()));
        assert!(rt.state.tools.picked_commits.is_empty());
    }

    #[test]
    fn reverting_several_undoes_them_newest_first() {
        let repo = Scratch::new("picks-revert");
        repo.commit("a.txt", "1\n", "one");
        let two = repo.commit("a.txt", "2\n", "two");
        let three = repo.commit("a.txt", "3\n", "three");
        let mut rt = repo.open();
        let (i2, i3) = (rt.state.commits.iter().position(|c| c.id == two).unwrap(), rt.state.commits.iter().position(|c| c.id == three).unwrap());
        rt.update(|s, _| {
            s.click_commit(i2, Mods::default());
            s.click_commit(i3, ctrl());
        });
        right_click(&mut rt, &format!("commit:{two}"));
        press(&mut rt, "menu:commit-revert");
        assert_eq!(rt.state.notice, None);
        assert_eq!(std::fs::read_to_string(repo.0.join("a.txt")).unwrap(), "1\n");
        assert!(repo.git(&["log", "-1", "--format=%s"]).starts_with("Revert \"two\""));
    }
}
