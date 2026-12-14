//! The bar across the top of the main area: labelled buttons for Fetch, Pull
//! and Push (each opens its options, see `refs_menu`; Pull and Push show how
//! many commits they would move), then Branch and Stash, and what's running.
//! New Branch opens a name field under it, Stash a message field. It is `BAR_H`
//! tall, as the sidebar's title is, so their rules meet.

use gitux_git::RemoteOp;
use rune::{El, Key, TextEdit, col, el, row, text, text_input, tok};
use rune_kit::{Button, ButtonVariant, Kit};

use crate::{State, icons, style};

/// A toolbar button: icon and label, with `count` in a pill after them. Pressed
/// while its popover or field is open; faded while a remote command runs.
fn tool(
  key: &str, icon: &'static rune::Icon, label: &str, help: &str, count: Option<(usize, &str)>,
  pressed: bool, faded: bool
) -> El {
  let ink = if pressed { style::text() } else { style::dim() };
  let mut b = row()
    .key(key.to_string())
    .h(26.0)
    .px(8.0)
    .gap(6.0)
    .items_center()
    .radius(4.0)
    .help(help.to_string())
    .hover(style::raised())
    .press(style::line())
    // Buttons follow labels of fractional width; snapping each one whole keeps its icon on
    // the pixel grid instead of straddling two columns.
    .paint_contained_self()
    .child(rune::icon(icon, style::ICON).color(ink));
  // An icon-only tool stays square.
  if !label.is_empty() {
    b = b.child(text(label.to_string()).font(style::BODY).color(ink));
  } else {
    b = b.px(5.0);
  }
  if pressed {
    b = b.fill(style::raised());
  }
  if let Some((n, key)) = count {
    b = b.child(
      row()
        .key(key.to_string())
        .h(16.0)
        .px(5.0)
        .radius(8.0)
        .items_center()
        .fill(style::line())
        .child(
          text(n.to_string())
            .font(style::MONO_SMALL)
            .color(style::text())
        )
    );
  }
  b.opacity(if faded { 0.45 } else { 1.0 })
}

fn op_button(s: &State, op: RemoteOp, k: &Kit, layer: &mut Vec<El>) -> El {
  let (icon, label, help, key, badge) = match op {
    RemoteOp::Fetch => (
      &icons::FETCH,
      "Fetch",
      "Fetch from remotes…",
      "op:fetch",
      ""
    ),
    RemoteOp::Pull => (
      &icons::PULL,
      "Pull",
      "Pull into the current branch…",
      "op:pull",
      "badge:pull"
    ),
    RemoteOp::Push => (
      &icons::PUSH,
      "Push",
      "Push the current branch…",
      "op:push",
      "badge:push"
    )
  };
  let which = crate::refs_menu::popover_for(op);
  let count = crate::refs_menu::op_count(s, op).map(|n| (n, badge));
  let button = tool(
    key,
    icon,
    label,
    help,
    count,
    s.refs_ui.popover == Some(which),
    s.op.is_some()
  )
  .on_press(move |s: &mut State| s.toggle_popover(which));
  crate::refs_menu::op_trigger(s, op, button, k, layer)
}

fn divider() -> El {
  el().w(1.0).h(16.0).mx(6.0).fill(style::line())
}

/// A field bar under the toolbar, laid out like the search strip: the action's
/// icon on the gutter, the field's text at the indent, then the action and a
/// close button. The accent bar on its left marks it as the mode the window is
/// in.
fn field_bar(key: &str, icon: &'static rune::Icon, field: El, action: El, close: El) -> El {
  row()
    .key(key.to_string())
    .w_full()
    .h(style::STRIP_H + 4.0)
    .pl(style::GUTTER)
    .pr(style::EDGE)
    .gap(style::ICON_GAP)
    .items_center()
    .fill(style::accent().alpha(0.06))
    .border_sides([0.0, 0.0, 0.0, 2.0], style::accent())
    .child(style::glyph(icon, style::accent()))
    .child(field)
    .child(action)
    .child(close)
}

fn field(edit: El) -> El {
  edit.grow(1.0)
}

fn close(key: &str, k: &Kit, f: fn(&mut State)) -> El {
  style::icon_button(&rune_kit::glyphs::CLOSE, "Cancel")
    .on_press(f)
    .build(k)
    .key(key.to_string())
}

fn new_branch_bar(edit: &TextEdit, k: &Kit, t: &tok::Theme) -> El {
  let input = text_input(edit, style::BODY)
    .key("new-branch-name")
    .label("New branch name")
    .placeholder("New branch name, from HEAD", style::faint())
    .color(t.text)
    .on_edit(|s: &mut State| s.new_branch.get_or_insert_with(TextEdit::default))
    .on_submit(|s: &mut State, _| s.create_branch())
    .on_key_preview(|s: &mut State, k, _| {
      if k.key == Key::Escape {
        s.new_branch = None;
        return true;
      }
      false
    });
  let create = Button::new("Create and Check Out")
    .variant(ButtonVariant::Submit)
    .on_press(|s: &mut State| s.create_branch())
    .build(k)
    .key("new-branch-create");
  field_bar(
    "new-branch-bar",
    &icons::BRANCH,
    field(input),
    create,
    close("new-branch-cancel", k, |s| s.new_branch = None)
  )
}

fn stash_bar(edit: &TextEdit, k: &Kit, t: &tok::Theme) -> El {
  let input = text_input(edit, style::BODY)
    .key("stash-message")
    .label("Stash message")
    .placeholder(
      "Stash message (optional); untracked files are included",
      style::faint()
    )
    .color(t.text)
    .on_edit(|s: &mut State| s.stash_message.get_or_insert_with(TextEdit::default))
    .on_submit(|s: &mut State, _| s.stash())
    .on_key_preview(|s: &mut State, k, _| {
      if k.key == Key::Escape {
        s.stash_message = None;
        return true;
      }
      false
    });
  let save = Button::new("Stash All")
    .variant(ButtonVariant::Submit)
    .on_press(|s: &mut State| s.stash())
    .build(k)
    .key("stash-save");
  field_bar(
    "stash-bar",
    &icons::STASH,
    field(input),
    save,
    close("stash-cancel", k, |s| s.stash_message = None)
  )
}

pub fn view(s: &State, k: &Kit, t: &tok::Theme, layer: &mut Vec<El>) -> El {
  let progress = match crate::refs_menu::progress(s) {
    Some(label) => row()
      .key("op-progress")
      .gap(6.0)
      .items_center()
      .child(el().size(6.0, 6.0).radius(3.0).fill(style::accent()))
      .child(text(label).font(style::SMALL).color(style::dim())),
    None => el()
  };
  // Branch names the checked-out branch and opens the branch list: switch,
  // check out a remote branch, or start a new one.
  let (branch_label, branch_help) = branch_summary(s);
  let branch = tool(
    "branch-switcher",
    &icons::BRANCH,
    &branch_label,
    &branch_help,
    None,
    s.branch_picker.is_some() || s.new_branch.is_some(),
    false
  )
  .child(rune::icon(&rune_kit::glyphs::CHEVRON_DOWN, 10.0).color(style::faint()))
  .on_press(|s: &mut State| s.toggle_branch_picker());
  let new_branch = crate::branch_picker::view(s, branch, k, layer);
  let mut bar = row()
    .key("toolbar")
    .w_full()
    .h(style::BAR_H)
    // The first button's box starts on the sidebar island's left edge.
    .pl(0.0)
    .pr(2.0)
    .gap(2.0)
    .items_center();
  if s.repo.is_some() {
    bar = bar
      .child(op_button(s, RemoteOp::Fetch, k, layer))
      .child(op_button(s, RemoteOp::Pull, k, layer))
      .child(op_button(s, RemoteOp::Push, k, layer))
      .child(divider())
      .child(new_branch)
      .child(stash_button(s))
      .child(changes_button(s))
      .child(actions(s, k, layer))
      .child(crate::forge::toolbar_item(s, t))
      .child(crate::gitlab_view::toolbar(s).unwrap_or_else(el))
      .child(el().grow(1.0).min_w(8.0))
      .child(progress)
      .child(fetched(s))
      .child(
        icon_tool(
          "toolbar-refresh",
          &icons::REFRESH,
          "Refresh: reread the repository (F5)"
        )
        .on_press(|s: &mut State| {
          s.refresh();
          s.refresh_forges();
        })
      )
      .child(divider())
      .child(web_button(s))
      .child(
        icon_tool("toolbar-terminal", &icons::TERMINAL, "Open in Terminal")
          .on_press(|s: &mut State| s.open_terminal())
      )
      .child(
        icon_tool("toolbar-folder", &icons::FOLDER, "Open in File Manager")
          .on_press(|s: &mut State| s.open_in_app("."))
      )
      .child(
        icon_tool("toolbar-settings", &icons::SETTINGS, "Settings")
          .on_press(|s: &mut State| s.open_settings(None))
      );
  } else {
    bar = bar.child(el().grow(1.0));
  }
  if let Some(edit) = &s.new_branch {
    return col()
      .w_full()
      .gap(style::GAP)
      .child(bar)
      .child(style::island(new_branch_bar(edit, k, t)));
  }
  if let Some(edit) = &s.stash_message {
    return col()
      .w_full()
      .gap(style::GAP)
      .child(bar)
      .child(style::island(stash_bar(edit, k, t)));
  }
  bar
}

/// The repository's other actions, under a "…" button: stash, new branch, the
/// folder, and the Settings dialog.
fn actions(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
  let button = tool(
    "repo-actions",
    &icons::MORE,
    "",
    "More repository actions",
    None,
    s.actions_menu,
    false
  )
  .on_press(|s: &mut State| s.actions_menu = !s.actions_menu);
  let mut pop = rune_kit::Popover::new("repo-actions-popover")
    .trigger(button)
    .open(s.actions_menu)
    .width(240.0)
    .padding(0.0)
    .arrow(false)
    .surface_fill(style::surface())
    .on_close(|s: &mut State| s.actions_menu = false);
  if s.actions_menu {
    let item = |key: &str, icon: &'static rune::Icon, label: &str, enabled: bool| {
      let r = row()
        .key(key.to_string())
        .w_full()
        .h(style::ROW_H + 2.0)
        .px(8.0)
        .gap(style::ICON_GAP)
        .radius(4.0)
        .items_center()
        .child(rune::icon(icon, style::ICON).color(if enabled {
          style::dim()
        } else {
          style::faint()
        }))
        .child(text(label.to_string()).font(style::BODY).color(if enabled {
          style::text()
        } else {
          style::faint()
        }));
      if enabled { r.hover(style::raised()) } else { r }
    };
    let dirty = !s.status.is_clean();
    let has_stash = !s.stashes.is_empty();
    let mut list = col().w_full().padding(4.0);
    list = list
      .child(
        item("action:stash", &icons::STASH, "Stash Changes…", dirty).on_press(
          move |s: &mut State| {
            if dirty {
              s.actions_menu = false;
              let mut e = TextEdit::default();
              e.focused = true;
              s.new_branch = None;
              s.commit_form = None;
              s.stash_message = Some(e);
            }
          }
        )
      )
      .child(
        item(
          "action:stash-pop",
          &icons::UNSTAGE,
          "Pop Latest Stash",
          has_stash
        )
        .on_press(move |s: &mut State| {
          if has_stash {
            s.actions_menu = false;
            s.run(move |r| r.stash_pop(0));
          }
        })
      )
      .child(el().w_full().h(1.0).my(4.0).fill(style::line()))
      .child(
        item("action:new-branch", &icons::BRANCH, "New Branch…", true).on_press(|s: &mut State| {
          s.actions_menu = false;
          let mut e = TextEdit::default();
          e.focused = true;
          s.stash_message = None;
          s.commit_form = None;
          s.new_branch = Some(e);
        })
      )
      .child(
        item("action:ignore", &icons::IGNORE, "Manage Git Ignore…", true)
          .on_press(|s: &mut State| s.open_ignore(None))
      )
      .child(
        item("action:activity", &icons::LIST, "Activity Log…", true)
          .on_press(|s: &mut State| s.open_activity(crate::activity::Show::All))
      )
      .child(
        item("action:reflog", &icons::HISTORY, "Reflog…", true).on_press(|s: &mut State| {
          s.actions_menu = false;
          s.open_reflog("HEAD");
        })
      )
      .child(
        item("action:apply-patch", &icons::PATCH, "Apply Patch…", true)
          .on_press_tx(|s: &mut State, tx: &mut rune::Tx| s.pick_patch(tx))
      )
      .child(el().w_full().h(1.0).my(4.0).fill(style::line()))
      .child(match repo_web(s) {
        Some((name, url)) => item(
          "action:open-web",
          &icons::OPEN,
          &format!("Open on {name}"),
          true
        )
        .on_press(move |s: &mut State| {
          s.open_repo_web(name, &url);
        }),
        None => el()
      })
      .child(
        item(
          "action:open-folder",
          &icons::FOLDER,
          "Open in File Manager",
          true
        )
        .on_press(|s: &mut State| {
          s.actions_menu = false;
          s.open_in_app(".");
        })
      )
      .child(
        item(
          "action:open-terminal",
          &icons::TERMINAL,
          "Open in Terminal",
          true
        )
        .on_press(|s: &mut State| {
          s.actions_menu = false;
          s.open_terminal();
        })
      )
      .child(
        item(
          "action:copy-path",
          &icons::COPY,
          "Copy Repository Path",
          true
        )
        .on_press_tx(|s: &mut State, tx: &mut rune::Tx| {
          s.actions_menu = false;
          if let Some(r) = &s.repo {
            tx.copy(r.root().display().to_string());
          }
        })
      )
      .child(el().w_full().h(1.0).my(4.0).fill(style::line()))
      .child(
        item("action:settings", &icons::SETTINGS, "Settings…", true)
          .on_press(|s: &mut State| s.open_settings(None))
      );
    pop = pop.child(list);
  }
  pop.build(k, layer)
}

/// The Branch button's label and tooltip: the checked-out branch (or the
/// detached commit), and where it tracks and how far apart they are.
fn branch_summary(s: &State) -> (String, String) {
  let Some(head) = &s.head else {
    return (
      "Detached".into(),
      format!(
        "HEAD is detached at {}. Switch or create a branch.",
        s.head_name()
      )
    );
  };
  let tracking = match s.refs_info.tracking.get(head) {
    None => "no upstream".to_string(),
    Some(t) if t.gone => format!("{} is gone", t.upstream),
    Some(t) => match (t.ahead, t.behind) {
      (0, 0) => format!("up to date with {}", t.upstream),
      (a, 0) => format!("{a} ahead of {}", t.upstream),
      (0, b) => format!("{b} behind {}", t.upstream),
      (a, b) => format!("{a} ahead, {b} behind {}", t.upstream)
    }
  };
  (
    head.clone(),
    format!("{head}: {tracking}. Switch or create a branch.")
  )
}

/// The repository's page on GitHub or GitLab, and which: from the remote that
/// names one.
pub(crate) fn repo_web(s: &State) -> Option<(&'static str, String)> {
  if let Some(url) = s.web_url(&gitux_forge_github::WebTarget::Repository) {
    return Some((crate::forge::NAME, url));
  }
  s.gitlab.project.as_ref().map(|p| ("GitLab", p.web_url()))
}

impl State {
  /// Opens the repository's page in the browser.
  pub(crate) fn open_repo_web(&mut self, service: &str, url: &str) {
    self.actions_menu = false;
    if service == "GitLab" {
      self.open_gitlab_url(url)
    } else {
      self.open_url(url)
    }
  }

  /// Opens the repository on GitHub or GitLab, or says it has no remote on
  /// either.
  pub(crate) fn open_repo_on_web(&mut self) {
    match repo_web(self) {
      Some((name, url)) => self.open_repo_web(name, &url),
      None => self.notice = Some("This repository has no remote on GitHub or GitLab.".into())
    }
  }
}

/// Open on GitHub or GitLab, while the repository has a remote there.
fn web_button(s: &State) -> El {
  match repo_web(s) {
    Some((name, url)) => icon_tool("toolbar-web", &icons::OPEN, &format!("Open on {name}"))
      .on_press(move |s: &mut State| s.open_repo_web(name, &url)),
    None => el()
  }
}

/// An icon-only toolbar button.
fn icon_tool(key: &str, icon: &'static rune::Icon, help: &str) -> El {
  tool(key, icon, "", help, None, false, false)
}

/// Stash: sets the working tree's changes aside under a message; faded with
/// nothing to stash.
fn stash_button(s: &State) -> El {
  let dirty = !s.status.is_clean();
  let saved = match s.stashes.len() {
    0 => "No stashes saved".to_string(),
    1 => "1 stash saved".to_string(),
    n => format!("{n} stashes saved")
  };
  let help = if dirty {
    format!("Stash the working tree's changes ({saved})")
  } else {
    format!("Nothing to stash ({saved})")
  };
  tool(
    "toolbar-stash",
    &icons::STASH,
    "Stash",
    &help,
    None,
    s.stash_message.is_some(),
    !dirty
  )
  .on_press(move |s: &mut State| {
    if dirty {
      let mut e = TextEdit::default();
      e.focused = true;
      s.new_branch = None;
      s.commit_form = None;
      s.stash_message = Some(e);
    }
  })
}

/// Local Changes, with how many files are changed; pressed on that page.
fn changes_button(s: &State) -> El {
  let n = s.status.staged.len() + s.status.unstaged.len();
  let help = match n {
    0 => "Local Changes: the working tree is clean".to_string(),
    1 => "Local Changes: 1 file changed".to_string(),
    n => format!("Local Changes: {n} files changed")
  };
  let count = (n > 0).then_some((n, "badge:changes"));
  tool(
    "toolbar-changes",
    &icons::CHANGES,
    "Changes",
    &help,
    count,
    s.page == crate::Page::Changes && !s.file_view.is_open(),
    false
  )
  .on_press(|s: &mut State| s.set_page(crate::Page::Changes))
}

/// When the remotes were last fetched, while the repository has any.
fn fetched(s: &State) -> El {
  let (Some(at), false) = (s.last_fetch, s.refs_info.remotes.is_empty()) else {
    return el();
  };
  text(format!("Fetched {}", ago(at.elapsed().as_secs())))
    .key("toolbar-fetched")
    .font(style::SMALL)
    .color(style::faint())
    .help("The last fetch from the remotes".to_string())
    .mx(6.0)
}

fn ago(secs: u64) -> String {
  match secs {
    0..60 => "just now".into(),
    60..3600 => format!("{} min ago", secs / 60),
    3600..86_400 => format!("{} h ago", secs / 3600),
    _ => format!("{} d ago", secs / 86_400)
  }
}

#[cfg(test)]
mod tests {
  #[test]
  fn fetch_ages_read_plainly() {
    assert_eq!(super::ago(5), "just now");
    assert_eq!(super::ago(125), "2 min ago");
    assert_eq!(super::ago(7300), "2 h ago");
    assert_eq!(super::ago(200_000), "2 d ago");
  }
}
