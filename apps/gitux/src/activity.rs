//! The Activity Log: every git command, other program and GitHub or GitLab
//! request gitux made this run, newest first, with how long each took and how
//! it ended. A row opens to its folder, its full command and what it said on
//! stderr, to copy. From the actions menu, the command palette, or an error's
//! "Show Log".

use gitux_log::{Entry, Kind, Outcome};
use rune::{El, TextEdit, Tx, col, row, text, text_input};
use rune_kit::Kit;

use crate::modal::{Modal, Tone, button};
use crate::{State, icons, style};

/// Which entries show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Show {
  #[default]
  All,
  Git,
  /// Other programs and HTTP requests.
  Network,
  Failed
}

const SHOWS: [(Show, &str); 4] = [
  (Show::All, "All"),
  (Show::Git, "Git"),
  (Show::Network, "Network & CLI"),
  (Show::Failed, "Failed")
];

#[derive(Default)]
pub(crate) struct ActivityLog {
  pub show: Show,
  pub search: TextEdit,
  /// The entry opened to its details.
  pub open: Option<u64>
}

impl Show {
  fn keeps(self, e: &Entry) -> bool {
    match self {
      Show::All => true,
      Show::Git => e.kind == Kind::Git,
      Show::Network => e.kind != Kind::Git,
      Show::Failed => !e.outcome.ok()
    }
  }
}

/// The entries `log` shows, newest first.
pub(crate) fn shown(log: &ActivityLog, all: Vec<Entry>) -> Vec<Entry> {
  let q = log.search.text.trim().to_lowercase();
  all
    .into_iter()
    .rev()
    .filter(|e| log.show.keeps(e))
    .filter(|e| {
      q.is_empty() ||
        e.command.to_lowercase().contains(&q) ||
        e.output.to_lowercase().contains(&q) ||
        e.cwd
          .as_deref()
          .is_some_and(|c| c.to_lowercase().contains(&q))
    })
    .collect()
}

/// `HH:MM:SS` in local time.
fn clock(at_ms: i64) -> String {
  jiff::Timestamp::from_millisecond(at_ms)
    .map(|t| {
      t.to_zoned(jiff::tz::TimeZone::system())
        .strftime("%H:%M:%S")
        .to_string()
    })
    .unwrap_or_default()
}

/// `8 ms`, `1.4 s`, `2m 05s`.
fn took(d: std::time::Duration) -> String {
  let ms = d.as_millis();
  match ms {
    m if m < 1000 => format!("{m} ms"),
    m if m < 60_000 => format!("{:.1} s", m as f64 / 1000.0),
    m => format!("{}m {:02}s", m / 60_000, (m / 1000) % 60)
  }
}

/// What a copy of an entry holds: the command, where, how it ended, and its
/// output.
pub(crate) fn as_text(e: &Entry) -> String {
  let mut out = format!("$ {}\n", e.command);
  if let Some(cwd) = &e.cwd {
    out.push_str(&format!("# in {cwd}\n"));
  }
  out.push_str(&format!(
    "# {} after {}\n",
    match &e.outcome {
      Outcome::Ok => "ok".to_string(),
      Outcome::Failed(why) | Outcome::Error(why) => why.clone()
    },
    took(e.took)
  ));
  if !e.output.is_empty() {
    out.push_str(&e.output);
    out.push('\n');
  }
  out
}

impl State {
  pub(crate) fn open_activity(&mut self, show: Show) {
    self.actions_menu = false;
    self.activity = Some(ActivityLog { show, ..ActivityLog::default() });
  }
}

fn kind_chip(k: Kind) -> El {
  row()
    .w(30.0)
    .h(16.0)
    .radius(3.0)
    .center()
    .fill(style::raised())
    .child(text(k.label()).font(style::MONO_SMALL).color(style::dim()))
}

fn status_mark(o: &Outcome) -> El {
  match o {
    Outcome::Ok => rune::icon(&icons::CI_PASS, 13.0).color(rune::oklch(0.72, 0.16, 150.0)),
    Outcome::Failed(_) | Outcome::Error(_) => {
      rune::icon(&icons::CI_FAIL, 13.0).color(style::danger())
    }
  }
}

fn entry_row(e: &Entry, open: bool) -> El {
  let id = e.id;
  let failed = !e.outcome.ok();
  let mut head = row()
    .key(format!("activity:{id}"))
    .w_full()
    .h(26.0)
    .pl(8.0)
    // Clear of the scroll bar over the list's right edge.
    .pr(14.0)
    .gap(8.0)
    .items_center()
    .radius(4.0)
    .hover(style::raised())
    .on_press(move |s: &mut State| {
      if let Some(a) = &mut s.activity {
        a.open = if a.open == Some(id) { None } else { Some(id) };
      }
    })
    .child(status_mark(&e.outcome))
    .child(
      text(clock(e.at_ms))
        .font(style::MONO_SMALL)
        .color(style::faint())
    )
    .child(kind_chip(e.kind))
    .child(
      text(e.command.clone())
        .font(style::MONO_SMALL)
        .color(if failed { style::text() } else { style::dim() })
        .truncate()
        .min_w(0.0)
        .shrink()
        .grow(1.0)
    );
  if let Outcome::Failed(why) | Outcome::Error(why) = &e.outcome {
    head = head.child(
      text(why.clone())
        .font(style::SMALL)
        .color(style::danger())
        .truncate()
        .max_w(160.0)
    );
  }
  head = head.child(
    text(took(e.took))
      .font(style::MONO_SMALL)
      .color(style::faint())
      .min_w(56.0)
      .align(rune::Align::End)
  );
  if open {
    head = head.fill(style::raised());
  }
  let mut out = col().w_full().child(head);
  if open {
    let copy = as_text(e);
    let mut detail = col()
      .key(format!("activity-detail:{id}"))
      .w_full()
      .pl(30.0)
      .pr(14.0)
      .py(6.0)
      .gap(6.0)
      .child(
        text(e.command.clone())
          .font(style::MONO_SMALL)
          .color(style::text())
          .w_full()
          .wrap_anywhere()
      );
    if let Some(cwd) = &e.cwd {
      detail = detail.child(
        text(format!("in {cwd}"))
          .font(style::SMALL)
          .color(style::faint())
          .w_full()
          .wrap_anywhere()
      );
    }
    if !e.output.is_empty() {
      detail = detail.child(
        text(e.output.clone())
          .font(style::MONO_SMALL)
          .color(if failed { style::text() } else { style::dim() })
          .w_full()
          .wrap_anywhere()
          .padding(8.0)
          .radius(4.0)
          .fill(style::bg())
      );
    }
    detail = detail.child(
      row().child(
        row()
          .key(format!("activity-copy:{id}"))
          .h(22.0)
          .px(8.0)
          .gap(6.0)
          .items_center()
          .radius(4.0)
          .hover(style::raised())
          .on_press_tx(move |_: &mut State, tx: &mut Tx| tx.copy(copy.clone()))
          .child(rune::icon(&icons::COPY, 12.0).color(style::dim()))
          .child(text("Copy").font(style::SMALL).color(style::dim()))
      )
    );
    out = out.child(detail);
  }
  out
}

pub(crate) fn view(s: &State, k: &Kit, layer: &mut Vec<El>) {
  let Some(a) = &s.activity else { return };
  let all = gitux_log::entries();
  let total = all.len();
  let failed = all.iter().filter(|e| !e.outcome.ok()).count();
  let list = shown(a, all);

  // Tabs drawn here rather than with the kit's segmented control, whose
  // picked segment sits darker than its track: on the dialog it hardly shows.
  let mut filter = row()
    .key("activity-show")
    .h(30.0)
    .padding(2.0)
    .gap(2.0)
    .items_center()
    .radius(6.0)
    .fill(style::bg())
    .border(1.0, style::edge());
  for (show, label) in SHOWS {
    let on = a.show == show;
    let mut tab = row()
      .key(format!("activity-show:{label}"))
      .h(24.0)
      .px(12.0)
      .center()
      .radius(4.0)
      .on_press(move |s: &mut State| {
        if let Some(a) = &mut s.activity {
          a.show = show;
        }
      })
      .child(
        text(label)
          .font(rune::TextStyle::new(12.0, if on { 600.0 } else { 500.0 }))
          .color(if on { style::text() } else { style::dim() })
      );
    tab = if on {
      tab.fill(style::raised())
    } else {
      tab.hover(style::surface())
    };
    filter = filter.child(tab);
  }
  let search = row()
    .grow(1.0)
    .min_w(0.0)
    .h(30.0)
    .px(8.0)
    .gap(6.0)
    .items_center()
    .radius(5.0)
    .fill(style::bg())
    .border(1.0, style::edge())
    .child(rune::icon(&icons::SEARCH, 13.0).color(style::faint()))
    .child(
      text_input(&a.search, style::BODY)
        .key("activity-search")
        .label("Search the log")
        .placeholder("Search commands and output", style::faint())
        .color(style::text())
        .on_edit(|s: &mut State| &mut s.activity.get_or_insert_with(Default::default).search)
        .grow(1.0)
        .min_w(0.0)
    );
  let bar = row()
    .w_full()
    .gap(10.0)
    .items_center()
    .child(filter)
    .child(search);

  let mut rows = col().key("activity-list").w_full().py(4.0).px(4.0).gap(1.0);
  if list.is_empty() {
    rows = rows.child(
      row().w_full().h(40.0).center().child(
        text(if total == 0 {
          "Nothing yet: git commands and requests show here as gitux makes them."
        } else {
          "Nothing matches."
        })
        .font(style::BODY)
        .color(style::faint())
      )
    );
  }
  for e in &list {
    rows = rows.child(entry_row(e, a.open == Some(e.id)));
  }
  let body = style::scrolls(
    col()
      .key("activity")
      .w_full()
      .h(440.0)
      .radius(5.0)
      .fill(style::bg())
      .border(1.0, style::edge())
      .scroll(rune::ScrollSpec { stick_bottom: false })
      .child(rows)
  );
  let summary = match failed {
    0 => format!("{total} this run"),
    n => format!("{total} this run, {n} failed")
  };
  Modal::new("activity-log", "Activity Log", &icons::LIST, |s| {
    s.activity = None
  })
  .description(
    "The git commands, programs and GitHub/GitLab requests gitux ran. Never their output or \
     tokens: only what went wrong."
  )
  .width(880.0)
  .child(bar)
  .child(body)
  .footer_left(text(summary).font(style::SMALL).color(style::faint()))
  .action(
    button("activity-clear", "Clear", Tone::Plain).on_press(|s: &mut State| {
      gitux_log::clear();
      if let Some(a) = &mut s.activity {
        a.open = None;
      }
    })
  )
  .action(
    button("activity-done", "Done", Tone::Primary).on_press(|s: &mut State| s.activity = None)
  )
  .build(k, layer);
}

#[cfg(test)]
mod tests {
  use std::time::Duration;

  use super::*;

  fn entry(id: u64, kind: Kind, command: &str, outcome: Outcome) -> Entry {
    Entry {
      id,
      kind,
      at_ms: 0,
      command: command.into(),
      cwd: None,
      took: Duration::from_millis(12),
      outcome,
      output: String::new()
    }
  }

  #[test]
  fn filters_and_search_narrow_the_log_newest_first() {
    let all = vec![
      entry(1, Kind::Git, "git status", Outcome::Ok),
      entry(
        2,
        Kind::Http,
        "GET https://api.github.com/x",
        Outcome::Failed("HTTP 401".into())
      ),
      entry(
        3,
        Kind::Git,
        "git push origin main",
        Outcome::Failed("exit 1".into())
      ),
    ];
    let ids =
      |log: &ActivityLog| -> Vec<u64> { shown(log, all.clone()).iter().map(|e| e.id).collect() };
    let mut log = ActivityLog::default();
    assert_eq!(ids(&log), [3, 2, 1]);
    log.show = Show::Git;
    assert_eq!(ids(&log), [3, 1]);
    log.show = Show::Network;
    assert_eq!(ids(&log), [2]);
    log.show = Show::Failed;
    assert_eq!(ids(&log), [3, 2]);
    log.show = Show::All;
    log.search = TextEdit::new("PUSH");
    assert_eq!(ids(&log), [3]);
  }

  #[test]
  fn durations_read_at_a_glance() {
    assert_eq!(took(Duration::from_millis(8)), "8 ms");
    assert_eq!(took(Duration::from_millis(1400)), "1.4 s");
    assert_eq!(took(Duration::from_secs(125)), "2m 05s");
  }
}
