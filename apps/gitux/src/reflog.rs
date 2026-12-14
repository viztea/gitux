//! The reflog dialog: where HEAD, or the current branch, has pointed lately,
//! newest first, so work lost to a reset, a rebase or a deleted branch can be
//! found and brought back. Pick a move, then check its commit out, branch from
//! it, or reset the current branch to it.

use gitux_git::reflog::ReflogEntry;
use rune::{El, GrowthSpec, ScrollSpec, Tx, col, el, row, text};
use rune_kit::{Kit, SegmentedControl};

use crate::commit_menu::FormKind;
use crate::modal::{Modal, Tone, button, disabled};
use crate::style::{self, GUTTER, ICON_GAP, ROW_H};
use crate::{Page, State};

/// How many moves the dialog reads.
const LIMIT: usize = 1000;

/// The reflog dialog while it is open.
pub struct ReflogDialog {
  /// `HEAD`, or the branch whose moves show.
  pub target: String,
  pub entries: Result<Vec<ReflogEntry>, String>,
  /// Index into `entries`.
  pub selected: Option<usize>
}

/// What to do with the picked move's commit.
#[derive(Clone, Copy)]
enum Restore {
  CheckOut,
  Branch,
  Reset
}

impl State {
  /// Opens the reflog on `target`: `HEAD` or a branch.
  pub(crate) fn open_reflog(&mut self, target: &str) {
    let target = target.to_owned();
    let requested = target.clone();
    self.request_git(
      Some(crate::git_requests::ReadKind::Reflog),
      move |r| r.reflog(&requested, LIMIT),
      move |s, result| {
        s.tools.reflog = Some(ReflogDialog {
          target,
          entries: result.map_err(|e| e.to_string()),
          selected: None
        });
      }
    );
  }

  fn restore(&mut self, how: Restore) {
    let Some(d) = self.tools.reflog.take() else {
      return;
    };
    let Some(id) = d
      .selected
      .and_then(|i| d.entries.as_ref().ok()?.get(i))
      .map(|e| e.id.clone())
    else {
      self.tools.reflog = Some(d);
      return;
    };
    match how {
      Restore::CheckOut => self.checkout_commit(&id),
      Restore::Branch | Restore::Reset => {
        self.set_page(Page::History);
        self.open_form(
          &id,
          if matches!(how, Restore::Branch) {
            FormKind::Branch
          } else {
            FormKind::Reset
          }
        );
      }
    }
  }
}

fn entry_row(s: &State, i: usize, now: &jiff::Zoned) -> El {
  let Some(d) = &s.tools.reflog else {
    return el();
  };
  let Some(e) = d.entries.as_ref().ok().and_then(|v| v.get(i)) else {
    return el();
  };
  let what = if e.message.is_empty() || e.action.starts_with("commit") {
    e.summary.clone()
  } else {
    e.message.clone()
  };
  let r = row()
    .key(format!("reflog:{i}"))
    .w_full()
    .h(ROW_H)
    .px(GUTTER)
    .gap(GUTTER)
    .items_center()
    .hover(style::raised())
    .on_press(move |s: &mut State| {
      if let Some(d) = &mut s.tools.reflog {
        d.selected = Some(i);
      }
    })
    .child(
      text(e.selector.clone())
        .font(style::MONO_SMALL)
        .color(style::faint())
        .w(86.0)
        .truncate()
    )
    .child(
      text(e.short_id().to_string())
        .font(style::MONO_SMALL)
        .color(style::dim())
        .w(56.0)
    )
    .child(
      text(e.action.clone())
        .font(style::SMALL)
        .color(style::dim())
        .w(120.0)
        .truncate()
    )
    .child(
      col()
        .grow(1.0)
        .min_w(0.0)
        .child(text(what).font(style::BODY).color(style::text()).truncate())
    )
    .child(
      text(crate::history::short_time(e.time, now))
        .font(style::SMALL)
        .color(style::faint())
        .w(112.0)
        .truncate()
    );
  if d.selected == Some(i) {
    style::selected(r)
  } else {
    r
  }
}

/// The reflog dialog, when open.
pub fn view(s: &State, k: &Kit, layer: &mut Vec<El>) {
  let Some(d) = &s.tools.reflog else { return };
  let mut targets = vec!["HEAD".to_string()];
  targets.extend(s.head.clone());
  let names: Vec<&str> = targets.iter().map(String::as_str).collect();
  let at = targets.iter().position(|t| *t == d.target);
  let chooser = SegmentedControl::new(&names, at)
    .label("Whose moves")
    .on_pick(|s: &mut State, i: usize, _: &mut Tx| {
      let target = if i == 0 {
        Some("HEAD".to_string())
      } else {
        s.head.clone()
      };
      if let Some(t) = target {
        s.open_reflog(&t);
      }
    })
    .build(k)
    .key("reflog-target");
  let count = match &d.entries {
    Ok(v) => format!("{} moves", v.len()),
    Err(_) => String::new()
  };
  let strip = row()
    .w_full()
    .h(style::STRIP_H + 6.0)
    .px(GUTTER)
    .gap(ICON_GAP)
    .items_center()
    .child(chooser)
    .child(el().grow(1.0))
    .child(style::label(&count));
  let list: El = match &d.entries {
    Err(e) => col()
      .w_full()
      .grow(1.0)
      .center()
      .child(text(e.clone()).font(style::BODY).color(style::faint())),
    Ok(v) if v.is_empty() => col().w_full().grow(1.0).center().child(
      text("No moves recorded yet")
        .font(style::BODY)
        .color(style::faint())
    ),
    Ok(v) => {
      let now = jiff::Zoned::now();
      let rows = col()
        .key("reflog-rows")
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
          v.len(),
          ROW_H,
          |_: &State, i| std::borrow::Cow::Owned(format!("reflog:{i}")),
          move |s: &State, i| entry_row(s, i, &now)
        );
      style::scrolls(
        col()
          .key("reflog-scroll")
          .w_full()
          .grow(1.0)
          .min_h(0.0)
          .scroll(ScrollSpec { stick_bottom: false })
          .child(rows)
      )
    }
  };
  let picked = d.selected.and_then(|i| d.entries.as_ref().ok()?.get(i));
  // A long branch name would crowd the footer.
  let head = s.head_name();
  let reset = if head.chars().count() <= 16 {
    format!("Reset {head} Here…")
  } else {
    "Reset Branch Here…".into()
  };
  let action = |key: &str, label: String, tone: Tone, how: Restore| match picked {
    Some(_) => button(key, &label, tone).on_press(move |s: &mut State| s.restore(how)),
    None => disabled(key, &label, tone)
  };
  let left = match picked {
    Some(e) => text(format!("{} · {}", e.selector, e.short_id()))
      .font(style::MONO_SMALL)
      .color(style::dim()),
    None => text("Pick a move to restore")
      .font(style::SMALL)
      .color(style::faint())
  };
  Modal::new("reflog", "Reflog", &crate::icons::HISTORY, |s| {
    s.tools.reflog = None
  })
  .width(780.0)
  .height(500.0)
  .flush()
  .child(strip)
  .child(style::hline())
  .child(list)
  .footer_left(left)
  .action(action(
    "reflog-checkout",
    "Check Out".into(),
    Tone::Plain,
    Restore::CheckOut
  ))
  .action(action(
    "reflog-branch",
    "Create Branch…".into(),
    Tone::Plain,
    Restore::Branch
  ))
  .action(action("reflog-reset", reset, Tone::Primary, Restore::Reset))
  .build(k, layer);
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
  use crate::commit_menu::FormKind;
  use crate::tools::testing::*;

  #[test]
  fn a_commit_lost_to_a_hard_reset_comes_back_on_a_branch() {
    let repo = Scratch::new("reflog");
    repo.commit("a.txt", "1\n", "first");
    let lost = repo.commit("a.txt", "2\n", "precious work");
    repo.git(&["reset", "-q", "--hard", "HEAD~1"]);
    let mut rt = repo.open();
    assert!(
      !rt.state.commits.iter().any(|c| c.id == lost),
      "gone from the history"
    );

    rt.update(|s, _| s.open_reflog("HEAD"));
    settle(&mut rt);
    let entries = rt
      .state
      .tools
      .reflog
      .as_ref()
      .unwrap()
      .entries
      .clone()
      .unwrap();
    assert_eq!(entries[0].action, "reset");
    let at = entries
      .iter()
      .position(|e| e.id == lost)
      .expect("the lost commit is listed");
    assert!(says(&rt, "precious work"));
    assert!(rt.find("reflog-reset").is_some());

    press(&mut rt, &format!("reflog:{at}"));
    assert_eq!(rt.state.tools.reflog.as_ref().unwrap().selected, Some(at));
    press(&mut rt, "reflog-branch");
    assert!(
      rt.state.tools.reflog.is_none(),
      "the dialog hands over to the branch bar"
    );
    let form = rt.state.commit_form.clone().expect("the branch bar opens");
    assert_eq!(
      (form.kind, form.id.as_str()),
      (FormKind::Branch, lost.as_str())
    );
    rt.update(|s, _| {
      if let Some(f) = &mut s.commit_form {
        f.name = rune::TextEdit::new("rescued");
      }
      s.submit_form();
    });
    assert_eq!(rt.state.head.as_deref(), Some("rescued"));
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), lost);
  }

  #[test]
  fn the_branch_reflog_is_one_click_away() {
    let repo = Scratch::new("reflog-branch");
    repo.commit("a.txt", "1\n", "first");
    repo.git(&["switch", "-q", "-c", "side"]);
    repo.git(&["switch", "-q", "main"]);
    let mut rt = repo.open();
    rt.update(|s, _| s.open_reflog("HEAD"));
    settle(&mut rt);
    assert_eq!(
      rt.state
        .tools
        .reflog
        .as_ref()
        .unwrap()
        .entries
        .as_ref()
        .unwrap()
        .len(),
      3
    );
    rt.update(|s, _| s.open_reflog("main"));
    settle(&mut rt);
    let d = rt.state.tools.reflog.as_ref().unwrap();
    assert_eq!(d.target, "main");
    assert_eq!(
      d.entries.as_ref().unwrap().len(),
      1,
      "main itself only moved once"
    );
  }
}
