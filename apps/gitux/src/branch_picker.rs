//! The branch list under the toolbar's Branch button, to type into. Picking a
//! local branch checks it out; picking a remote branch checks it out as a new
//! tracking branch; New Branch opens the name field under the toolbar. Enter
//! takes the first match. Remote branches sit under their remote's name.

use rune::{El, Key, TextEdit, Tx, col, el, row, text, text_input};
use rune_kit::{Kit, Popover};

use crate::style::{self, GUTTER, ICON_GAP, ROW_H};
use crate::{State, icons};

/// What the list offers for `filter`: local branches, then remote branches with
/// no local branch of the same name, each kept when its name holds the filter,
/// ignoring case.
fn matches(s: &State, filter: &str) -> (Vec<String>, Vec<String>) {
  let f = filter.trim().to_lowercase();
  let keep = |n: &str| f.is_empty() || n.to_lowercase().contains(&f);
  let local: Vec<String> = s
    .branches
    .iter()
    .map(|b| b.name.clone())
    .filter(|n| keep(n))
    .collect();
  let remote: Vec<String> = s
    .remotes
    .iter()
    .filter(|r| !r.ends_with("/HEAD"))
    .filter(|r| {
      let short = s.refs_info.split_remote_branch(r).1;
      !s.branches.iter().any(|b| b.name == short)
    })
    .filter(|r| keep(r))
    .cloned()
    .collect();
  (local, remote)
}

/// `remote` (`origin/x`, …) grouped by remote, in order of first appearance:
/// each remote's name, and its branches' full and short names.
fn by_remote<'a>(s: &State, remote: &'a [String]) -> Vec<(String, Vec<(&'a str, String)>)> {
  let mut groups: Vec<(String, Vec<(&str, String)>)> = Vec::new();
  for full in remote {
    let (name, short) = s.refs_info.split_remote_branch(full);
    let entry = (full.as_str(), short.to_string());
    match groups.iter_mut().find(|(r, _)| r == name) {
      Some((_, list)) => list.push(entry),
      None => groups.push((name.to_string(), vec![entry]))
    }
  }
  groups
}

impl State {
  fn close_picker(&mut self) {
    self.branch_picker = None;
  }

  /// Checks out local branch `name`.
  pub(crate) fn pick_branch(&mut self, name: &str) {
    self.close_picker();
    if self.head.as_deref() != Some(name) {
      self.checkout(gitux_git::Checkout::Local(name.into()));
    }
  }

  /// Checks out remote branch `full` (`origin/x`) as a new local branch
  /// tracking it.
  fn pick_remote(&mut self, full: &str) {
    self.close_picker();
    self.checkout(gitux_git::Checkout::Remote(full.into()));
  }

  /// Takes the first match, as Enter in the filter does.
  fn pick_first(&mut self) {
    let filter = self
      .branch_picker
      .as_ref()
      .map(|e| e.text.clone())
      .unwrap_or_default();
    let (local, remote) = matches(self, &filter);
    if let Some(b) = local.first() {
      self.pick_branch(&b.clone());
    } else if let Some(r) = remote.first() {
      self.pick_remote(&r.clone());
    }
  }

  fn new_branch_from_picker(&mut self) {
    let filter = self
      .branch_picker
      .take()
      .map(|e| e.text.clone())
      .unwrap_or_default();
    let mut e = TextEdit::new(filter.trim());
    e.focused = true;
    self.stash_message = None;
    self.new_branch = Some(e);
  }
}

fn item(key: String, icon: El, label: String, strong: bool, trailing: Option<El>) -> El {
  let mut r = row()
    .key(key)
    .w_full()
    .h(ROW_H + 2.0)
    .px(8.0)
    .gap(ICON_GAP)
    .radius(4.0)
    .items_center()
    .hover(style::raised())
    .child(el().w(style::ICON).center().child(icon))
    .child(
      col().grow(1.0).min_w(0.0).child(
        text(label)
          .font(style::BODY)
          .color(if strong { style::text() } else { style::dim() })
          .truncate()
      )
    );
  if let Some(t) = trailing {
    r = r.child(t);
  }
  r
}

fn heading(label: &str) -> El {
  row()
    .w_full()
    .h(ROW_H)
    .px(8.0)
    .mt(4.0)
    .items_center()
    .child(style::label(label))
}

fn list(s: &State, filter: &str) -> El {
  let (local, remote) = matches(s, filter);
  let mut out = col().key("branch-list").w_full().px(4.0).pb(4.0);
  if !local.is_empty() {
    out = out.child(heading("Branches"));
  }
  for b in &local {
    let head = s.head.as_deref() == Some(b.as_str());
    let icon = if head {
      rune::icon(&rune_kit::glyphs::CHECK_SMALL, style::ICON).color(style::text())
    } else {
      style::glyph(&icons::BRANCH, style::faint())
    };
    let n = b.clone();
    out = out.child(
      item(
        format!("pick-branch:{b}"),
        icon,
        b.clone(),
        head,
        crate::refs_menu::tracking_counts(s, b)
      )
      .on_press(move |s: &mut State| s.pick_branch(&n))
    );
  }
  for (name, branches) in by_remote(s, &remote) {
    out = out.child(
      heading(&name)
        .key(format!("pick-remote-group:{name}"))
        .gap(6.0)
        .child(el().grow(1.0))
        .child(
          rune::icon(&icons::REMOTE, 12.0)
            .color(style::faint())
            .help(format!("Branches on {name}"))
        )
    );
    for (full, short) in branches {
      let n = full.to_string();
      out = out.child(
        item(
          format!("pick-remote:{full}"),
          style::glyph(&icons::BRANCH, style::faint()),
          short,
          false,
          None
        )
        .help(format!("Check out {full} as a new local branch"))
        .on_press(move |s: &mut State| s.pick_remote(&n))
      );
    }
  }
  if local.is_empty() && remote.is_empty() {
    out = out.child(
      row().h(ROW_H + 4.0).px(8.0).items_center().child(
        text("No branch matches")
          .font(style::BODY)
          .color(style::faint())
      )
    );
  }
  let label = if filter.trim().is_empty() {
    "New branch…".to_string()
  } else {
    format!("New branch “{}”…", filter.trim())
  };
  col()
    .w_full()
    .child(style::scrolls(
      col()
        .w_full()
        .max_h(360.0)
        .scroll(rune::ScrollSpec { stick_bottom: false })
        .child(out)
    ))
    .child(style::hline())
    .child(
      col().w_full().padding(4.0).child(
        item(
          "pick-new-branch".into(),
          style::glyph(&rune_kit::glyphs::PLUS, style::dim()),
          label,
          false,
          None
        )
        .on_press(|s: &mut State| s.new_branch_from_picker())
      )
    )
}

impl State {
  /// Opens the branch list, or closes it when open.
  pub(crate) fn toggle_branch_picker(&mut self) {
    self.branch_picker = match self.branch_picker.take() {
      Some(_) => None,
      None => {
        let mut e = TextEdit::default();
        e.focused = true;
        self.stash_message = None;
        self.new_branch = None;
        Some(e)
      }
    };
  }
}

/// The branch list hung under `button` (the toolbar's Branch), open while
/// `s.branch_picker` is.
pub fn view(s: &State, button: El, k: &Kit, layer: &mut Vec<El>) -> El {
  let mut pop = Popover::new("branch-popover")
    .trigger(button)
    .open(s.branch_picker.is_some())
    .width(300.0)
    .padding(0.0)
    .arrow(false)
    .surface_fill(style::surface())
    .on_close(|s: &mut State| s.branch_picker = None);
  if let Some(edit) = &s.branch_picker {
    let field = text_input(edit, style::BODY)
      .key("branch-filter")
      .label("Filter branches")
      .placeholder("Switch to branch…", style::faint())
      .color(style::text())
      .grow(1.0)
      .on_edit(|s: &mut State| s.branch_picker.get_or_insert_with(TextEdit::default))
      .on_key_preview(|s: &mut State, k, _: &mut Tx| match k.key {
        Key::Enter => {
          s.pick_first();
          true
        }
        Key::Escape => {
          s.branch_picker = None;
          true
        }
        _ => false
      });
    let search = row()
      .w_full()
      .h(34.0)
      .px(GUTTER)
      .gap(ICON_GAP)
      .items_center()
      .child(style::glyph(&icons::SEARCH, style::faint()))
      .child(field);
    pop = pop.child(
      col()
        .key("branch-picker")
        .w_full()
        .child(search)
        .child(style::hline())
        .child(list(s, &edit.text))
    );
  }
  pop.build(k, layer)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
  use super::*;

  #[test]
  fn the_filter_ignores_case_and_hides_remotes_already_checked_out() {
    let s = State {
      branches: ["main", "feature/Login", "dev"]
        .into_iter()
        .map(|n| gitux_git::Branch { name: n.into(), is_head: n == "main" })
        .collect(),
      remotes: vec![
        "origin/HEAD".into(),
        "origin/main".into(),
        "origin/release".into(),
      ],
      ..State::default()
    };
    let (local, remote) = matches(&s, "");
    assert_eq!(local, ["main", "feature/Login", "dev"]);
    assert_eq!(
      remote,
      ["origin/release"],
      "main is already local and HEAD isn't a branch"
    );
    let (local, remote) = matches(&s, "LOG");
    assert_eq!((local, remote), (vec!["feature/Login".to_string()], vec![]));
  }

  #[test]
  fn remote_branches_group_under_their_remote() {
    let s = State::default();
    let remote: Vec<String> = ["origin/feature/homepage", "upstream/main", "origin/fix"]
      .map(String::from)
      .to_vec();
    let groups = by_remote(&s, &remote);
    let names: Vec<(&str, Vec<&str>)> = groups
      .iter()
      .map(|(r, bs)| (r.as_str(), bs.iter().map(|(_, b)| b.as_str()).collect()))
      .collect();
    assert_eq!(
      names,
      [
        ("origin", vec!["feature/homepage", "fix"]),
        ("upstream", vec!["main"])
      ]
    );
    assert_eq!(
      groups[0].1[0].0, "origin/feature/homepage",
      "picks keep the full name"
    );
  }
}
