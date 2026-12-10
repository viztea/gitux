//! Bisect in the history: a commit's menu marks it good, bad or skipped (the
//! first mark starts the bisect), each marked commit wears a chip, and while it
//! runs the banner over the main column says how many commits are left, marks
//! the checked-out commit with Good, Bad and Skip, and once git has narrowed it
//! to one, names the first bad commit and jumps to it.

use gitux_git::bisect::{Bisect, Mark};
use rune::{Color, El, Tx, el, oklch, row, text, tok};
use rune_kit::{Button, ButtonVariant, Kit, MenuEntry, MenuItem};

use crate::style::{self, EDGE, GUTTER, ICON_GAP, MenuGlyph};
use crate::{Page, State, icons};

fn good() -> Color {
  oklch(0.74, 0.14, 150.0)
}

fn mark_color(m: Mark) -> Color {
  match m {
    Mark::Good => good(),
    Mark::Bad => style::danger(),
    Mark::Skip => style::dim()
  }
}

fn short(id: &str) -> &str {
  &id[..id.len().min(7)]
}

impl State {
  /// Marks commit `id` (HEAD when `None`); the first mark starts a bisect.
  pub(crate) fn bisect_mark(&mut self, mark: Mark, id: Option<String>) {
    self.commit_menu = None;
    self.tools.submenu = None;
    self.run(|r| r.bisect_mark(mark, id.as_deref()).map(drop));
  }

  /// Reads the bisect when one is in progress; called with each snapshot.
  pub(crate) fn read_bisect(&mut self) {
    let bisecting = self
      .in_progress
      .op
      .as_ref()
      .is_some_and(|o| o.kind == gitux_git::OperationKind::Bisect);
    self.tools.bisect = if bisecting {
      self.repo.as_ref().and_then(|r| r.bisect())
    } else {
      None
    };
  }

  /// Selects commit `id` in the history and scrolls to it.
  fn show_commit(&mut self, id: &str, tx: &mut Tx) {
    let Some(i) = self.commits.iter().position(|c| c.id == id) else {
      self.notice = Some(format!("{} isn't among the commits loaded.", short(id)));
      return;
    };
    self.set_page(Page::History);
    self.select(i);
    tx.scroll_into_view(format!("commit:{id}"));
  }
}

/// The commit menu's Bisect submenu for commit `id`.
pub fn menu_item(s: &State, id: &str) -> MenuItem {
  let running = s.tools.bisect.is_some();
  let mut entries = Vec::new();
  let marks: &[(Mark, &str)] = if running {
    &[
      (Mark::Good, "Mark Good"),
      (Mark::Bad, "Mark Bad"),
      (Mark::Skip, "Skip")
    ]
  } else {
    &[
      (Mark::Bad, "Mark Bad and Start"),
      (Mark::Good, "Mark Good and Start")
    ]
  };
  for &(m, label) in marks {
    let id = id.to_string();
    entries.push(MenuEntry::item(
      MenuItem::new(label)
        .key(format!("menu:bisect-{}", m.verb()))
        .checked(s.tools.bisect.as_ref().and_then(|b| b.mark_of(&id)) == Some(m))
        .on_select(move |s: &mut State| s.bisect_mark(m, Some(id.clone())))
    ));
  }
  if running {
    entries.push(MenuEntry::Separator);
    entries.push(MenuEntry::item(
      MenuItem::new("Stop Bisecting…")
        .key("menu:bisect-stop")
        .on_select(|s: &mut State| {
          s.commit_menu = None;
          s.tools.submenu = None;
          s.ask_abort();
        })
    ));
  }
  let open = s.tools.submenu.as_deref() == Some("bisect");
  MenuItem::new("Bisect")
    .key("menu:bisect")
    .glyph(&icons::BISECT)
    .submenu(entries, open)
    .on_submenu(|s: &mut State, open| {
      s.tools.submenu = open.then(|| "bisect".into());
    })
}

/// The chip after commit `id`'s labels while a bisect has marked it.
pub fn chip(s: &State, id: &str) -> Option<El> {
  let b = s.tools.bisect.as_ref()?;
  let (word, c) = if b.first_bad.as_deref() == Some(id) {
    ("first bad", style::danger())
  } else {
    let m = b.mark_of(id)?;
    (m.verb(), mark_color(m))
  };
  Some(
    row()
      .key(format!("bisect-chip:{id}"))
      .pl(3.0)
      .pr(5.0)
      .h(16.0)
      .gap(3.0)
      .radius(3.0)
      .fill(c.alpha(0.16))
      .items_center()
      .child(rune::icon(&icons::BISECT, 11.0).color(c))
      .child(text(word).font(style::SMALL).color(c))
  )
}

/// What the banner says about the bisect.
fn status(b: &Bisect) -> String {
  match (&b.first_bad, &b.bad, b.good.is_empty(), b.remaining) {
    (Some(_), ..) => "Found the first bad commit".into(),
    (None, None, true, _) => "Mark a bad commit and a good one".into(),
    (None, None, false, _) => "Mark a bad commit".into(),
    (None, Some(_), true, _) => "Mark a good commit".into(),
    (None, Some(_), false, Some((n, steps))) => {
      let steps = if steps == 1 {
        "1 step".to_string()
      } else {
        format!("{steps} steps")
      };
      format!("{n} left to test, about {steps}. Is HEAD good or bad?")
    }
    (None, Some(_), false, None) => "Is HEAD good or bad?".into()
  }
}

/// The banner over the main column while bisecting.
pub fn banner(s: &State, b: &Bisect, k: &Kit, t: &tok::Theme) -> El {
  let head = s
    .in_progress
    .op
    .as_ref()
    .and_then(|o| o.head.clone())
    .unwrap_or_else(|| "HEAD".into());
  let mut bar = row()
    .key("operation-banner")
    .w_full()
    .h(style::STRIP_H + 4.0)
    .pl(GUTTER)
    .pr(EDGE)
    .gap(ICON_GAP)
    .items_center()
    .fill(style::accent().alpha(0.08))
    .border_sides([0.0, 0.0, 0.0, 2.0], style::accent())
    .child(style::glyph(&icons::BISECT, style::accent()))
    .child(
      text(format!("Bisecting {head}"))
        .font(style::STRONG)
        .color(t.text)
        .truncate()
        .min_w(0.0)
        .shrink()
    )
    .child(
      text(status(b))
        .key("bisect-status")
        .font(style::SMALL)
        .color(style::dim())
        .truncate()
        .min_w(0.0)
        .shrink()
    );
  if let Some(found) = &b.first_bad {
    let summary = s
      .commits
      .iter()
      .find(|c| &c.id == found)
      .map(|c| c.summary.clone())
      .unwrap_or_default();
    let id = found.clone();
    bar = bar
      .child(
        text(format!("{} {summary}", short(found)))
          .font(style::MONO_SMALL)
          .color(style::danger())
          .truncate()
          .min_w(0.0)
          .shrink()
      )
      .child(el().grow(1.0))
      .child(
        Button::new("Show Commit")
          .variant(ButtonVariant::Submit)
          .on_press_tx(move |s: &mut State, tx: &mut Tx| s.show_commit(&id, tx))
          .build(k)
          .key("bisect-show")
      );
  } else {
    bar = bar.child(el().grow(1.0));
    for (m, label) in [
      (Mark::Good, "Good"),
      (Mark::Bad, "Bad"),
      (Mark::Skip, "Skip")
    ] {
      bar = bar.child(
        Button::new(label)
          .variant(ButtonVariant::Neutral)
          .on_press(move |s: &mut State| s.bisect_mark(m, None))
          .build(k)
          .key(format!("bisect-{}", m.verb()))
      );
    }
  }
  bar.child(
    style::icon_button(&icons::ABORT, "Stop bisecting…")
      .on_press(|s: &mut State| s.ask_abort())
      .build(k)
      .key("operation-abort")
  )
}

/// Palette commands that mark HEAD; they do nothing unless a bisect is running.
pub const COMMANDS: &[crate::palette::Command] = &[
  crate::palette::Command {
    id: "bisect.good",
    title: "Bisect: mark HEAD good",
    keys: None,
    run: |s, _| {
      if s.tools.bisect.is_some() {
        s.bisect_mark(Mark::Good, None)
      }
    }
  },
  crate::palette::Command {
    id: "bisect.bad",
    title: "Bisect: mark HEAD bad",
    keys: None,
    run: |s, _| {
      if s.tools.bisect.is_some() {
        s.bisect_mark(Mark::Bad, None)
      }
    }
  },
  crate::palette::Command {
    id: "bisect.skip",
    title: "Bisect: skip HEAD",
    keys: None,
    run: |s, _| {
      if s.tools.bisect.is_some() {
        s.bisect_mark(Mark::Skip, None)
      }
    }
  },
  crate::palette::Command {
    id: "bisect.stop",
    title: "Stop bisecting…",
    keys: None,
    run: |s, _| {
      if s.tools.bisect.is_some() {
        s.ask_abort()
      }
    }
  }
];

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
  use gitux_git::bisect::Mark;

  use crate::tools::testing::*;

  fn broken(repo: &Scratch) -> bool {
    std::fs::read_to_string(repo.0.join("bug.txt"))
      .unwrap()
      .starts_with("broken")
  }

  #[test]
  fn marking_from_the_menu_and_banner_finds_the_first_bad_commit() {
    let repo = Scratch::new("bisect");
    let mut ids = Vec::new();
    for i in 1..=8 {
      std::fs::write(
        repo.0.join("bug.txt"),
        if i >= 5 { "broken\n" } else { "fine\n" }
      )
      .unwrap();
      ids.push(repo.commit("n.txt", &format!("{i}\n"), &format!("c{i}")));
    }
    let mut rt = repo.open();

    // The newest commit is bad: its menu starts the bisect.
    right_click(&mut rt, &format!("commit:{}", ids[7]));
    rt.update(|s, _| s.tools.submenu = Some("bisect".into()));
    press(&mut rt, "menu:bisect-bad");
    assert!(rt.state.tools.bisect.is_some(), "a bisect started");
    assert!(
      rt.find(&format!("bisect-chip:{}", ids[7])).is_some(),
      "the bad commit wears a chip"
    );
    assert!(says(&rt, "Mark a good commit"));

    rt.update(|s, _| s.bisect_mark(Mark::Good, Some(ids[0].clone())));
    settle(&mut rt);
    let b = rt.state.tools.bisect.clone().unwrap();
    assert!(b.remaining.is_some());
    assert!(rt.elements().iter().any(|e| {
      e.text
        .as_deref()
        .is_some_and(|t| t.contains("left to test"))
    }));

    // Answer from the banner until git names the culprit.
    for _ in 0..8 {
      if rt.state.tools.bisect.as_ref().unwrap().first_bad.is_some() {
        break;
      }
      press(
        &mut rt,
        if broken(&repo) {
          "bisect-bad"
        } else {
          "bisect-good"
        }
      );
    }
    assert_eq!(
      rt.state.tools.bisect.as_ref().unwrap().first_bad.as_deref(),
      Some(ids[4].as_str())
    );
    assert!(says(&rt, "Found the first bad commit"));
    press(&mut rt, "bisect-show");
    assert_eq!(
      rt.state.selected.map(|i| rt.state.commits[i].id.clone()),
      Some(ids[4].clone())
    );
    assert!(rt.find(&format!("bisect-chip:{}", ids[4])).is_some());

    // Stopping asks, then puts main back.
    press(&mut rt, "operation-abort");
    press(&mut rt, "confirm-ok");
    assert!(rt.state.tools.bisect.is_none());
    assert_eq!(rt.state.head.as_deref(), Some("main"));
    assert!(rt.find("operation-banner").is_none());
  }
}
