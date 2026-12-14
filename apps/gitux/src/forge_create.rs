//! Create Pull Request: a dialog that opens a pull request on GitHub from the
//! current branch. The title and description start from the branch's commits;
//! the base from the repository's default branch. Opening one is visible to
//! everyone, so the dialog is the confirmation: it says where the pull request
//! will go, and nothing is sent before its button is pressed.

use std::path::Path;
use std::process::Command;

use gitux_forge_github::{self as gh, NewPullRequest};
use rune::{El, ScrollSpec, TextEdit, col, row, text, text_input};
use rune_kit::{Checkbox, Kit};

use crate::forge::Msg;
use crate::modal::{Modal, Tone, button, disabled, field};
use crate::{State, icons, style};

/// The dialog's fields and what gitux worked out about the branch.
pub(crate) struct Draft {
  pub title: TextEdit,
  pub body: TextEdit,
  pub base: TextEdit,
  pub draft: bool,
  /// The local branch.
  pub branch: String,
  /// The head GitHub is told: the branch on the GitHub remote, or
  /// `owner:branch` on a fork.
  pub head: Option<String>,
  /// Why it can't be created yet: the branch isn't on GitHub.
  pub blocker: Option<String>,
  /// Something worth knowing first: commits that aren't pushed.
  pub warning: Option<String>,
  pub sending: bool,
  /// GitHub's answer when it said no.
  pub error: Option<String>
}

/// A title from a branch name: `fix/graph-lanes` reads "Graph lanes".
fn title_from_branch(branch: &str) -> String {
  let last = branch.rsplit('/').next().unwrap_or(branch);
  let words = last.replace(['-', '_'], " ");
  let mut c = words.trim().chars();
  match c.next() {
    Some(f) => f.to_uppercase().chain(c).collect(),
    None => branch.to_string()
  }
}

/// The commits on HEAD that `base` doesn't have, oldest first, as (subject,
/// body).
fn commits_since(root: &Path, base: &str) -> Vec<(String, String)> {
  let range = format!("{base}..HEAD");
  let out = gitux_log::output(
    gitux_log::Kind::Git,
    Command::new(gitux_git::git_program())
      .args(["log", "--reverse", "--format=%s%x1f%b%x1e", &range, "--"])
      .current_dir(root)
  );
  let Ok(out) = out else { return Vec::new() };
  if !out.status.success() {
    return Vec::new();
  }
  String::from_utf8_lossy(&out.stdout)
    .split('\x1e')
    .filter_map(|rec| {
      let (s, b) = rec.trim_start_matches('\n').split_once('\x1f')?;
      Some((s.trim().to_string(), b.trim().to_string()))
    })
    .collect()
}

/// The title and description a pull request of `commits` starts with: one
/// commit's own message, or the branch's name over a list of the commits'
/// subjects.
pub(crate) fn default_message(branch: &str, commits: &[(String, String)]) -> (String, String) {
  match commits {
    [(subject, body)] => (subject.clone(), body.clone()),
    [] => (title_from_branch(branch), String::new()),
    many => (
      title_from_branch(branch),
      many
        .iter()
        .map(|(s, _)| format!("- {s}"))
        .collect::<Vec<_>>()
        .join("\n")
    )
  }
}

impl State {
  /// Opens Create Pull Request for the current branch.
  pub(crate) fn open_create_pr(&mut self) {
    let (Some(branch), Some((remote, forge))) = (self.head.clone(), self.forge.remote.clone())
    else {
      self.notice = Some("Check out a branch to open a pull request from.".into());
      return;
    };
    let base = self.forge.default_branch().unwrap_or("main").to_string();
    let (mut head, mut blocker, mut warning) = (None, None, None);
    match self.refs_info.tracking.get(&branch) {
      None => {
        blocker = Some(format!(
          "Push {branch} first: GitHub needs the branch to open a pull request from."
        ))
      }
      Some(t) if t.gone => {
        blocker = Some(format!(
          "{} is gone from the remote. Push {branch} again first.",
          t.upstream
        ))
      }
      Some(t) => {
        let (r, b) = self.refs_info.split_remote_branch(&t.upstream);
        if r == remote {
          head = Some(b.to_string());
        } else {
          // A fork: the branch is on another GitHub repository on the same
          // host.
          let url = self
            .refs_info
            .remotes
            .iter()
            .find(|x| x.name == r)
            .map(|x| x.url.as_str())
            .unwrap_or_default();
          match gh::parse_remote(url, std::slice::from_ref(&forge.host)) {
            Some(f) if f.host == forge.host => head = Some(format!("{}:{b}", f.owner)),
            _ => {
              blocker = Some(format!(
                "{branch}'s upstream, {}, isn't on {}.",
                t.upstream, forge.host
              ))
            }
          }
        }
        if t.ahead > 0 && head.is_some() {
          let n = if t.ahead == 1 {
            "1 commit".to_string()
          } else {
            format!("{} commits", t.ahead)
          };
          warning = Some(format!(
            "{n} on {branch} aren't pushed: the pull request gets only what's on {}.",
            t.upstream
          ));
        }
      }
    }
    let upstream = format!("{remote}/{base}");
    self.request_git(
      Some(crate::git_requests::ReadKind::CreateRequest),
      move |r| Ok(commits_since(r.root(), &upstream)),
      move |s, result| {
        if s.head.as_deref() != Some(branch.as_str()) {
          return;
        }
        let (title, body) = default_message(&branch, &result.unwrap_or_default());
        let mut title = TextEdit::new(&title);
        title.focused = true;
        s.forge.create = Some(Draft {
          title,
          body: TextEdit::new(&body),
          base: TextEdit::new(&base),
          draft: false,
          branch,
          head,
          blocker,
          warning,
          sending: false,
          error: None
        });
      }
    );
  }

  /// Sends the dialog's pull request to GitHub: the one step that writes to the
  /// forge.
  pub(crate) fn create_pr(&mut self) {
    let Some(c) = self.forge.client().cloned() else {
      return;
    };
    let Some(d) = &mut self.forge.create else {
      return;
    };
    if d.sending || d.blocker.is_some() {
      return;
    }
    let Some(head) = d.head.clone() else { return };
    let (title, base) = (
      d.title.text.trim().to_string(),
      d.base.text.trim().to_string()
    );
    if title.is_empty() || base.is_empty() {
      d.error = Some(
        if title.is_empty() {
          "Give the pull request a title."
        } else {
          "Name the branch to merge into."
        }
        .into()
      );
      return;
    }
    if head == base {
      d.error = Some(format!(
        "{base} can't merge into itself: pick another base branch."
      ));
      return;
    }
    d.sending = true;
    d.error = None;
    let new = NewPullRequest {
      title,
      body: d.body.text.trim_end().to_string(),
      head,
      base,
      draft: d.draft
    };
    self.forge_job(move || Msg::Created(c.create_pull_request(&new).map_err(|e| e.to_string())));
  }

  fn create_field(&mut self, which: u8) -> &mut TextEdit {
    let Some(d) = &mut self.forge.create else {
      return &mut self.forge.spare;
    };
    match which {
      0 => &mut d.title,
      1 => &mut d.body,
      _ => &mut d.base
    }
  }
}

fn line(key: &str, icon: &'static rune::Icon, ink: rune::Color, msg: &str) -> El {
  row()
    .key(key.to_string())
    .w_full()
    .gap(style::ICON_GAP)
    .items_start()
    .child(rune::icon(icon, style::ICON).color(ink))
    .child(
      text(msg.to_string())
        .font(rune::TextStyle { line_height: 16.0, ..style::BODY })
        .color(style::dim())
        .grow(1.0)
        .min_w(0.0)
        .wrap()
    )
}

/// The dialog, while open.
pub(crate) fn view(s: &State, k: &Kit, layer: &mut Vec<El>) {
  let Some(d) = &s.forge.create else { return };
  let Some((_, forge)) = &s.forge.remote else {
    return;
  };
  let title = text_input(&d.title, style::BODY)
    .key("pr-create-title")
    .label("Title")
    .placeholder("Title", style::faint())
    .color(style::text())
    .on_edit(|s: &mut State| s.create_field(0))
    .on_submit(|s: &mut State, _| s.create_pr());
  let body = text_input(&d.body, style::BODY)
    .key("pr-create-body")
    .label("Description")
    .placeholder("Description (Markdown)", style::faint())
    .color(style::text())
    .w_full()
    .on_edit(|s: &mut State| s.create_field(1));
  let body = col()
    .w_full()
    .gap(6.0)
    .child(style::label("Description"))
    .child(
      col()
        .w_full()
        .h(140.0)
        .px(8.0)
        .py(6.0)
        .radius(5.0)
        .fill(style::bg())
        .border(1.0, style::edge())
        .child(style::scrolls(
          col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec { stick_bottom: false })
            .child(body)
        ))
    );
  let base = text_input(&d.base, style::BODY)
    .key("pr-create-base")
    .label("Base branch")
    .placeholder("Branch to merge into", style::faint())
    .color(style::text())
    .on_edit(|s: &mut State| s.create_field(2))
    .on_submit(|s: &mut State, _| s.create_pr());
  let draft = Checkbox::new(d.draft)
    .label("Open as a draft")
    .on_toggle(|s: &mut State| {
      if let Some(d) = &mut s.forge.create {
        d.draft = !d.draft;
      }
    })
    .build(k)
    .key("pr-create-draft");
  let mut m = Modal::new(
    "pr-create",
    "Create Pull Request",
    &icons::PULL_REQUEST,
    |s| s.forge.create = None
  )
  .width(540.0)
  .description(format!(
    "This opens a pull request on {}/{}, where everyone who can see the repository sees it. \
     Nothing is sent to GitHub until you press Create Pull Request.",
    forge.host,
    forge.slug()
  ))
  .child(field("Title", title))
  .child(body)
  .child(field("Base branch", base))
  .child(draft);
  if let Some(b) = &d.blocker {
    m = m.child(line(
      "pr-create-blocker",
      &icons::WARNING,
      style::danger(),
      b
    ));
  }
  if let Some(w) = &d.warning {
    m = m.child(line("pr-create-warning", &icons::WARNING, style::dim(), w));
  }
  if let Some(e) = &d.error {
    m = m.child(line("pr-create-error", &icons::WARNING, style::danger(), e));
  }
  let from = d.head.clone().unwrap_or_else(|| d.branch.clone());
  let ready = d.blocker.is_none() && !d.sending;
  let label = if d.sending {
    "Creating…"
  } else {
    "Create Pull Request"
  };
  let ok = if ready {
    button("pr-create-ok", label, Tone::Primary).on_press(|s: &mut State| s.create_pr())
  } else {
    disabled("pr-create-ok", label, Tone::Primary)
  };
  m.footer_left(
    text(format!("{from} → {}", d.base.text.trim()))
      .font(style::MONO_SMALL)
      .color(style::faint())
      .truncate()
      .max_w(260.0)
  )
  .action(
    button("pr-create-cancel", "Cancel", Tone::Plain)
      .on_press(|s: &mut State| s.forge.create = None)
  )
  .action(ok)
  .build(k, layer);
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
  use gitux_forge_github::FixtureTransport;

  use super::*;
  use crate::forge::tests::{Forge, press, runtime, with_fixtures};

  #[test]
  fn defaults_come_from_the_commits() {
    let one = vec![(
      "Reuse freed lanes".to_string(),
      "Saves a column.".to_string()
    )];
    assert_eq!(
      default_message("graph-lanes", &one),
      ("Reuse freed lanes".into(), "Saves a column.".into())
    );
    let two = vec![
      ("A".to_string(), String::new()),
      ("B".to_string(), "b".to_string()),
    ];
    assert_eq!(
      default_message("fix/graph_lanes", &two),
      ("Graph lanes".into(), "- A\n- B".into())
    );
    assert_eq!(default_message("wip", &[]), ("Wip".into(), String::new()));
  }

  #[test]
  fn the_dialog_is_the_confirmation_and_sends_once() {
    let repo = Forge::new("create");
    // A branch with no pull request yet, pushed, two commits past main.
    repo.git(&["checkout", "-q", "-b", "forge"]);
    repo.commit("Read pull requests");
    repo.git(&["push", "-q", "-u", "origin", "forge"]);
    let (s, client) = with_fixtures(&repo.work(), FixtureTransport::new());
    let posts = || {
      client
        .transport()
        .sent()
        .into_iter()
        .filter(|(l, _)| l.starts_with("POST /"))
        .count()
    };
    let mut rt = runtime(s);
    assert!(rt.find("pr-current").is_none());
    press(&mut rt, "pr-create");
    {
      let d = rt.state.forge.create.as_ref().expect("the dialog opens");
      assert_eq!(d.head.as_deref(), Some("forge"));
      assert_eq!(d.base.text, "main");
      assert_eq!(d.title.text, "Forge");
      assert_eq!(
        d.body.text,
        "- Count lanes before drawing\n- Reuse freed lanes\n- Read pull requests"
      );
      assert!(d.blocker.is_none() && d.warning.is_none());
    }
    assert_eq!(posts(), 0, "opening the dialog sends nothing");
    // Cancel sends nothing either.
    press(&mut rt, "pr-create-cancel");
    assert!(rt.state.forge.create.is_none());
    assert_eq!(posts(), 0);

    press(&mut rt, "pr-create");
    press(&mut rt, "pr-create-draft");
    press(&mut rt, "pr-create-ok");
    assert_eq!(posts(), 1);
    let (line, body) = client
      .transport()
      .sent()
      .into_iter()
      .find(|(l, _)| l.starts_with("POST /"))
      .unwrap();
    assert_eq!(line, "POST /repos/anomalyco/gitux/pulls");
    let body = body.unwrap();
    for part in [
      r#""head":"forge""#,
      r#""base":"main""#,
      r#""draft":true"#,
      r#""title":"Forge""#
    ] {
      assert!(body.contains(part), "{part} in {body}");
    }
    assert!(rt.state.forge.create.is_none(), "the dialog closes");
    assert_eq!(rt.state.forge.open, Some(77), "the new pull request shows");
  }

  #[test]
  fn an_unpushed_branch_cant_be_sent() {
    let repo = Forge::new("unpushed");
    repo.git(&["checkout", "-q", "-b", "local-only"]);
    let (s, client) = with_fixtures(&repo.work(), FixtureTransport::new());
    let mut rt = runtime(s);
    press(&mut rt, "pr-create");
    assert!(rt.find("pr-create-blocker").is_some());
    press(&mut rt, "pr-create-ok");
    rt.state.create_pr();
    assert!(
      client
        .transport()
        .sent()
        .iter()
        .all(|(l, _)| !l.starts_with("POST /")),
      "nothing was sent"
    );
    assert!(rt.state.forge.create.is_some());
  }
}
