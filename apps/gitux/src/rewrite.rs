//! Quick history edits from the commit menu: Edit Message, Squash into Parent (or squash the
//! commits picked together), Fixup into Parent, and Drop. Edit and squash open a small message
//! dialog; drop asks first. The work itself is `gitux_git`'s: edits and squashes rebuild the
//! commits without touching files, drops run a rebase.

use std::collections::HashSet;

use gitux_git::LabelKind;
use gitux_git::rebase::RebaseEnd;
use rune::{El, TextEdit, auto_grow, text_input};
use rune_kit::{Kit, MenuItem};

use crate::modal::{Modal, Tone, area, button, disabled, field};
use crate::style::MenuGlyph;
use crate::{State, style};

/// The message dialog: one commit gets a new message, or several become one.
#[derive(Debug, Clone, Default)]
pub struct Reword {
    /// The commits, oldest first: one to reword, several to squash.
    pub ids: Vec<String>,
    pub summary: TextEdit,
    pub body: TextEdit,
    /// Why the last try failed.
    pub error: Option<String>,
}

fn short(id: &str) -> &str {
    &id[..id.len().min(7)]
}

/// Splits a message into its summary line and the rest.
fn split(message: &str) -> (String, String) {
    let mut lines = message.splitn(2, '\n');
    let summary = lines.next().unwrap_or_default().trim().to_string();
    let body = lines.next().unwrap_or_default().trim_start_matches('\n').trim_end().to_string();
    (summary, body)
}

impl State {
    /// The commits on HEAD's own line in the loaded history: HEAD and its first parents. Only
    /// these can be rewritten from the menu.
    fn head_line(&self) -> HashSet<&str> {
        let by_id: std::collections::HashMap<&str, &gitux_git::CommitSummary> = self.commits.iter().map(|c| (c.id.as_str(), c)).collect();
        let mut line = HashSet::new();
        let head = self.commits.iter().find(|c| c.labels.iter().any(|l| l.kind == LabelKind::Branch { head: true }));
        let mut at = head;
        while let Some(c) = at {
            line.insert(c.id.as_str());
            at = c.parents.first().and_then(|p| by_id.get(p.as_str()).copied());
        }
        line
    }

    fn open_message_dialog(&mut self, ids: Vec<String>) {
        self.commit_menu = None;
        let Some(repo) = &self.repo else { return };
        let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
        let message = if refs.len() == 1 { repo.full_message(refs[0]) } else { repo.squash_message(&refs) };
        match message {
            Ok(m) => {
                let (summary, body) = split(&m);
                let mut summary = TextEdit::new(summary);
                summary.focused = true;
                self.tools.reword = Some(Reword { ids, summary, body: TextEdit::new(body), error: None });
            }
            Err(e) => self.notice = Some(e.to_string()),
        }
    }

    /// Opens the dialog to give commit `id` a new message.
    pub(crate) fn open_reword(&mut self, id: &str) {
        self.open_message_dialog(vec![id.to_string()]);
    }

    /// Opens the dialog to squash `ids`, consecutive and oldest first, into one commit.
    pub(crate) fn open_squash(&mut self, ids: Vec<String>) {
        self.open_message_dialog(ids);
    }

    /// Runs the open dialog: rewords or squashes, closing it when that works.
    pub(crate) fn submit_reword(&mut self) {
        let Some(rw) = &self.tools.reword else { return };
        let summary = rw.summary.text.trim();
        if summary.is_empty() {
            if let Some(rw) = &mut self.tools.reword {
                rw.error = Some("The summary is empty.".into());
            }
            return;
        }
        let body = rw.body.text.trim();
        let message = if body.is_empty() { summary.to_string() } else { format!("{summary}\n\n{body}") };
        let ids = rw.ids.clone();
        let Some(repo) = &self.repo else { return };
        let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
        let done = if refs.len() == 1 { repo.reword_commit(refs[0], &message) } else { repo.squash_commits(&refs, &message) };
        match done {
            Ok(()) => {
                self.tools.reword = None;
                self.tools.picked_commits.clear();
                self.refresh();
            }
            Err(e) => {
                if let Some(rw) = &mut self.tools.reword {
                    rw.error = Some(e.to_string());
                }
            }
        }
    }

    /// Melds commit `id` into its parent, keeping the parent's message.
    pub(crate) fn fixup_into_parent(&mut self, id: &str, parent: &str) {
        self.commit_menu = None;
        let (id, parent) = (id.to_string(), parent.to_string());
        self.run(|r| {
            let message = r.full_message(&parent)?;
            r.squash_commits(&[&parent, &id], &message)
        });
    }

    /// Asks before dropping `ids` from the current branch.
    pub(crate) fn ask_drop(&mut self, ids: Vec<String>) {
        self.commit_menu = None;
        self.confirm = Some(crate::confirm::Confirm::Commit(crate::commit_menu::Pending::Drop(ids)));
    }

    /// Drops `ids` from the current branch with a rebase; a conflict stops it part way.
    pub(crate) fn drop_confirmed(&mut self, ids: &[String]) {
        let Some(repo) = &self.repo else { return };
        let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
        match repo.drop_commits(&refs) {
            Ok(end) => {
                self.tools.picked_commits.clear();
                self.refresh();
                if let RebaseEnd::Stopped(said) = end {
                    self.notice = Some(format!("Dropping stopped part way. {said}").trim().to_string());
                }
            }
            Err(e) => self.notice = Some(e.to_string()),
        }
    }
}

/// The commit menu's history-editing items for commit `c`: for it alone, or for every commit
/// picked with it.
pub fn menu_items(s: &State, c: &gitux_git::CommitSummary) -> Vec<MenuItem> {
    let line = s.head_line();
    let ids = s.commits_for(&c.id);
    let on_line = ids.iter().all(|id| line.contains(id.as_str()));
    let mut items = Vec::new();
    if ids.len() == 1 {
        let parent = c.parents.first().filter(|p| line.contains(p.as_str()) && c.parents.len() == 1).cloned();
        let (a, b, d) = (c.id.clone(), c.id.clone(), c.id.clone());
        let (p1, p2) = (parent.clone(), parent.clone());
        items.push(
            MenuItem::new("Edit Message…")
                .key("menu:commit-reword")
                .glyph(&crate::icons::RENAME)
                .disabled(!on_line)
                .on_select(move |s: &mut State| s.open_reword(&a)),
        );
        items.push(
            MenuItem::new("Squash into Parent…")
                .key("menu:commit-squash")
                .glyph(&crate::icons::MERGE)
                .disabled(!on_line || parent.is_none())
                .on_select(move |s: &mut State| {
                    if let Some(p) = &p1 {
                        s.open_squash(vec![p.clone(), b.clone()]);
                    }
                }),
        );
        items.push(
            MenuItem::new("Fixup into Parent")
                .key("menu:commit-fixup")
                .glyph(&crate::icons::MERGE)
                .disabled(!on_line || parent.is_none())
                .on_select(move |s: &mut State| {
                    if let Some(p) = &p2 {
                        s.fixup_into_parent(&d, p);
                    }
                }),
        );
        let e = c.id.clone();
        items.push(
            MenuItem::new(format!("Drop {}…", short(&c.id)))
                .key("menu:commit-drop")
                .danger_glyph(&crate::icons::TRASH)
                .disabled(!on_line || c.parents.is_empty())
                .on_select(move |s: &mut State| s.ask_drop(vec![e.clone()])),
        );
    } else {
        let n = ids.len();
        let (a, b) = (ids.clone(), ids.clone());
        items.push(
            MenuItem::new(format!("Squash {n} Commits…"))
                .key("menu:commit-squash")
                .glyph(&crate::icons::MERGE)
                .disabled(!on_line)
                .on_select(move |s: &mut State| s.open_squash(a.clone())),
        );
        items.push(
            MenuItem::new(format!("Drop {n} Commits…"))
                .key("menu:commit-drop")
                .danger_glyph(&crate::icons::TRASH)
                .disabled(!on_line)
                .on_select(move |s: &mut State| s.ask_drop(b.clone())),
        );
    }
    items
}

/// The message dialog, while open.
pub fn view(s: &State, k: &Kit, layer: &mut Vec<El>) {
    let Some(rw) = &s.tools.reword else { return };
    let (title, action) = match rw.ids.len() {
        1 => (format!("Edit Message of {}", short(&rw.ids[0])), "Save Message"),
        n => (format!("Squash {n} Commits"), "Squash"),
    };
    let summary = text_input(&rw.summary, style::BODY)
        .key("reword-summary")
        .label("Summary")
        .placeholder("Summary", style::faint())
        .color(style::text())
        .w_full()
        .on_edit(|s: &mut State| &mut s.tools.reword.get_or_insert_with(Reword::default).summary)
        .on_submit(|s: &mut State, _| s.submit_reword());
    let body = text_input(&rw.body, style::BODY)
        .key("reword-body")
        .label("Description")
        .placeholder("Optional", style::faint())
        .color(style::text())
        .w_full()
        .on_edit(|s: &mut State| &mut s.tools.reword.get_or_insert_with(Reword::default).body);
    let description = if rw.ids.len() == 1 {
        "Later commits are rewritten on top of it. No file changes, and local changes stay as they are."
    } else {
        "They become one commit holding all their changes. Later commits are rewritten on top; local changes stay as they are."
    };
    let mut m = Modal::new("reword", title, &crate::icons::RENAME, |s| s.tools.reword = None)
        .width(560.0)
        .description(description)
        .child(field("Summary", summary))
        .child(area("Description", auto_grow(body, 4, 12)));
    if let Some(e) = &rw.error {
        m = m.child(rune::text(e.clone()).font(style::SMALL).color(style::danger()).wrap());
    }
    let ready = !rw.summary.text.trim().is_empty();
    m.action(button("reword-cancel", "Cancel", Tone::Plain).on_press(|s: &mut State| s.tools.reword = None))
        .action(if ready {
            button("reword-save", action, Tone::Primary).on_press(|s: &mut State| s.submit_reword())
        } else {
            disabled("reword-save", action, Tone::Primary)
        })
        .build(k, layer);
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use crate::tools::testing::*;

    fn subjects(repo: &Scratch) -> Vec<String> {
        repo.git(&["log", "--format=%s"]).lines().map(String::from).collect()
    }

    #[test]
    fn edit_message_squash_fixup_and_drop_from_the_commit_menu() {
        let repo = Scratch::new("rewrite-menu");
        repo.commit("a.txt", "a\n", "one");
        let two = repo.commit("b.txt", "b\n", "two");
        repo.commit("c.txt", "c\n", "three");
        let mut rt = repo.open();

        // Edit Message opens the dialog filled in; saving rewrites it.
        rt.update(|s, _| s.open_reword(&two));
        assert_eq!(rt.state.tools.reword.as_ref().unwrap().summary.text, "two");
        rt.update(|s, _| {
            let rw = s.tools.reword.as_mut().unwrap();
            rw.summary = rune::TextEdit::new("Two, better".to_string());
            rw.body = rune::TextEdit::new("Why it changed.".to_string());
        });
        rt.frame(0.0);
        press(&mut rt, "reword-save");
        assert!(rt.state.tools.reword.is_none());
        assert_eq!(subjects(&repo), ["three", "Two, better", "one"]);

        // Fixup melds HEAD into its parent under the parent's message.
        let head = rt.state.commits[0].id.clone();
        let parent = rt.state.commits[1].id.clone();
        rt.update(|s, _| s.fixup_into_parent(&head, &parent));
        assert_eq!(subjects(&repo), ["Two, better", "one"]);
        assert!(repo.0.join("c.txt").exists());

        // Squash HEAD into its parent with the combined message, then drop the result.
        repo.commit("d.txt", "d\n", "four");
        rt.update(|s, _| s.refresh());
        let ids = vec![rt.state.commits[1].id.clone(), rt.state.commits[0].id.clone()];
        rt.update(|s, _| s.open_squash(ids));
        assert!(rt.state.tools.reword.as_ref().unwrap().body.text.contains("four"));
        rt.frame(0.0);
        press(&mut rt, "reword-save");
        assert_eq!(subjects(&repo), ["Two, better", "one"]);
        let top = rt.state.commits[0].id.clone();
        rt.update(|s, _| s.ask_drop(vec![top]));
        rt.update(|s, _| s.confirmed());
        assert_eq!(subjects(&repo), ["one"]);
        assert!(!repo.0.join("d.txt").exists());
    }
}
