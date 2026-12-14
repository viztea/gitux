//! Patches: the commit menu's Save as Patch… writes the commit, or every commit
//! picked with it, to numbered `.patch` files in a folder; Apply Patch… in the
//! toolbar's actions menu and the palette applies a patch file, as commits when
//! it came from Save as Patch (or `git format-patch`), as staged changes when
//! it is a plain diff. A patch that conflicts stops with the operation banner
//! and the merge view, like a cherry-pick.

use gitux_git::CommitSummary;
use rune::{FileDialogOptions, Tx};
use rune_kit::MenuItem;

use crate::State;
use crate::style::MenuGlyph;

impl State {
  /// Asks for a folder, then writes `ids` (oldest first) there as patch files.
  pub(crate) fn save_patches(&mut self, ids: Vec<String>, tx: &mut Tx) {
    self.commit_menu = None;
    let title = if ids.len() == 1 {
      "Save Patch To".to_string()
    } else {
      format!("Save {} Patches To", ids.len())
    };
    tx.open_folder(
      FileDialogOptions { title, ..FileDialogOptions::new() },
      move |s: &mut State, picked, _| match picked {
        Ok(Some(dir)) => s.write_patches(&ids, &dir),
        Ok(None) => {}
        Err(e) => s.notice = Some(format!("Couldn't open the folder picker: {}", e.0))
      }
    );
  }

  fn write_patches(&mut self, ids: &[String], dir: &std::path::Path) {
    let (ids, dir) = (ids.to_vec(), dir.to_owned());
    self.request_git(
      None,
      move |r| {
        let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
        r.save_patches(&ids, &dir)
      },
      |s, result| {
        if let Err(error) = result {
          s.notice = Some(error.to_string());
        }
      }
    );
  }

  /// Asks for a patch file, then applies it.
  pub(crate) fn pick_patch(&mut self, tx: &mut Tx) {
    self.actions_menu = false;
    let filters = vec![(
      "Patches".to_string(),
      vec![
        "patch".to_string(),
        "diff".to_string(),
        "mbox".to_string(),
        "eml".to_string(),
      ]
    )];
    let options = FileDialogOptions {
      title: "Apply Patch".into(),
      filters,
      ..FileDialogOptions::new()
    };
    tx.open_file(options, |s: &mut State, picked, _| match picked {
      Ok(Some(file)) => s.apply_patch_file(&file),
      Ok(None) => {}
      Err(e) => s.notice = Some(format!("Couldn't open the file picker: {}", e.0))
    });
  }

  pub(crate) fn apply_patch_file(&mut self, file: &std::path::Path) {
    let file = file.to_owned();
    self.run(move |r| r.apply_patch(&file).map(drop));
  }
}

/// The commit menu's Save as Patch item for commit `c`, or for every commit
/// picked with it.
pub fn save_item(s: &State, c: &CommitSummary) -> MenuItem {
  let ids = s.commits_for(&c.id);
  let label = match ids.len() {
    1 => "Save as Patch…".to_string(),
    n => format!("Save {n} Patches…")
  };
  MenuItem::new(label)
    .key("menu:commit-patch")
    .glyph(&crate::icons::PATCH)
    .on_select_tx(move |s: &mut State, tx: &mut Tx| s.save_patches(ids.clone(), tx))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
  use rune::Mods;

  use crate::tools::testing::*;

  #[test]
  fn save_two_commits_as_patches_then_apply_them_elsewhere() {
    let repo = Scratch::new("patches");
    repo.commit("a.txt", "a\n", "base");
    let one = repo.commit("b.txt", "b\n", "Add b");
    let two = repo.commit("c.txt", "c\n", "Add c");
    let out = repo.0.join(".git/patches-out");
    let mut rt = repo.open();
    let at = |rt: &rune::Runtime<crate::State>, id: &str| {
      rt.state.commits.iter().position(|c| c.id == id).unwrap()
    };
    let (i1, i2) = (at(&rt, &one), at(&rt, &two));
    rt.update(|s, _| {
      s.click_commit(i1, Mods::default());
      s.click_commit(i2, Mods { ctrl: true, cmd: true, ..Default::default() });
    });
    right_click(&mut rt, &format!("commit:{one}"));
    assert!(says(&rt, "Save 2 Patches…"));
    press(&mut rt, "menu:commit-patch");
    assert!(rt.file_dialog().is_some(), "the folder picker is up");
    rt.resolve_file_dialog(Some(out.clone())).unwrap();
    settle(&mut rt);
    assert_eq!(rt.state.notice, None);
    let mut files: Vec<_> = std::fs::read_dir(&out)
      .unwrap()
      .map(|e| e.unwrap().path())
      .collect();
    files.sort();
    assert_eq!(files.len(), 2);
    assert!(files[0].ends_with("0001-Add-b.patch"));

    // Back to before them, then apply both from the actions menu's file picker.
    repo.git(&["reset", "-q", "--hard", "HEAD~2"]);
    for f in &files {
      rt.update(|s, tx| s.pick_patch(tx));
      assert!(rt.file_dialog().is_some(), "the file picker is up");
      rt.resolve_file_dialog(Some(f.clone())).unwrap();
      settle(&mut rt);
      assert_eq!(rt.state.notice, None);
    }
    assert_eq!(repo.git(&["log", "-2", "--format=%s"]), "Add c\nAdd b");
    assert_eq!(
      rt.state.commits[0].summary, "Add c",
      "the history shows them"
    );
  }

  #[test]
  fn a_conflicting_patch_stops_with_the_banner() {
    let repo = Scratch::new("patch-conflict");
    let base = repo.commit("a.txt", "base\n", "base");
    let theirs = repo.commit("a.txt", "theirs\n", "Their edit");
    let out = repo.0.join(".git/patches-out");
    let files = gitux_git::Repo::discover(&repo.0)
      .unwrap()
      .save_patches(&[&theirs], &out)
      .unwrap();
    repo.git(&["reset", "-q", "--hard", &base]);
    repo.commit("a.txt", "ours\n", "Our edit");
    let mut rt = repo.open();
    rt.update(|s, _| s.apply_patch_file(&files[0]));
    settle(&mut rt);
    assert!(
      rt.state
        .notice
        .as_deref()
        .is_some_and(|n| n.contains("skip this patch"))
    );
    assert!(says(&rt, "Applying patches to main (1/1)"));
    assert_eq!(
      rt.state.in_progress.files.len(),
      1,
      "the conflict waits in Local Changes"
    );
    assert!(
      rt.find("operation-skip").is_some(),
      "a patch can be skipped"
    );
    press(&mut rt, "operation-skip");
    assert!(rt.state.in_progress.op.is_none());
    assert_eq!(repo.git(&["log", "-1", "--format=%s"]), "Our edit");
  }
}
