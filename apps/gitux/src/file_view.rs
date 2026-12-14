//! One file through time, as Fork's File History and Blame windows show it, in
//! place of the main column until closed (the close button or Esc).
//!
//! History lists the commits that touched the file, following renames; picking
//! one shows that commit's diff of just this file. Blame shows the file with,
//! beside each run of lines from one commit, its short id, author and age.
//! Hovering a run highlights every line from that commit; clicking it selects
//! the commit in the history and shows its details underneath.
//!
//! Right-click a file in a commit's file list or on the Local Changes page for
//! "File History" and "Blame".

use std::ops::Range;

use gitux_git::blame::{BlameLine, FileRevision, blame_groups};
use rune::{
  Cx, El, GrowthSpec, Key, KeyEvent, PointerPress, ScrollSpec, Tx, col, el, row, text, tok
};
use rune_kit::diff::{DiffMode, DiffState};
use rune_kit::{Kit, MenuItem, SegmentedControl, context_menu};

use crate::git_requests::ReadKind;
use crate::style::{self, EDGE, GAP, GUTTER, ICON_GAP, MenuGlyph, ROW_H, island};
use crate::{Page, State, detail, history, icons, lines};

/// How many commits the History tab reads.
const HISTORY_LIMIT: usize = 1000;
/// One source line in Blame: the diff's code line height, so both read alike.
const LINE_H: f32 = 18.0;
/// Blame's left column: short id, author and age of each run of lines.
const GUTTER_W: f32 = 260.0;
/// Column widths in the History tab, as the main history table has them.
const AUTHOR_W: f32 = 150.0;
const DATE_W: f32 = 104.0;
const ID_W: f32 = 64.0;

/// The two tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FileTab {
  #[default]
  History,
  Blame
}

/// The file view's state; `path` is `None` while it is closed.
#[derive(Default)]
pub struct FileView {
  pub path: Option<String>,
  pub tab: FileTab,
  /// Commits that touched the file, newest first.
  pub revisions: Vec<FileRevision>,
  /// Why they couldn't be read.
  pub history_error: Option<String>,
  /// Index into `revisions` whose diff shows.
  pub selected: Option<usize>,
  pub diff: DiffState,
  pub diff_error: Option<String>,
  /// The revision's change and file versions the diff was built from.
  pub diff_source: Option<(gitux_git::FileChange, gitux_git::FileVersions)>,
  /// The two sides when the file is an image.
  pub diff_images: Option<crate::diff_tools::Images>,
  /// The two sides when the file is a sound.
  pub diff_sounds: Option<crate::media::Sounds>,
  /// Each line with its commit, read when the Blame tab first shows; `None`
  /// until then.
  pub blame: Option<Result<Vec<BlameLine>, String>>,
  /// Runs of consecutive lines from one commit, as ranges into the blame's
  /// lines.
  pub groups: Vec<Range<usize>>,
  /// Each blamed commit's age as heat, 0 for the oldest to 1 for the newest.
  pub heat: std::collections::HashMap<String, f32>,
  /// The commit whose lines the pointer is over.
  pub hover: Option<String>,
  /// The commit clicked in Blame; its details show under the file.
  pub picked: Option<String>,
  /// The file row whose "File History / Blame" menu is open: its key, the
  /// file's path, and where it was opened.
  pub menu: Option<(String, String, PointerPress)>
}

impl FileView {
  pub fn is_open(&self) -> bool {
    self.path.is_some()
  }
}

impl State {
  /// Opens the file view on `path` (relative to the repository root) at `tab`.
  pub(crate) fn open_file_view(&mut self, path: &str, tab: FileTab) {
    self.close_file_view();
    let path = path.to_owned();
    self.file_view = FileView {
      path: Some(path.clone()),
      tab,
      ..FileView::default()
    };
    let requested = path.clone();
    self.request_git(
      Some(ReadKind::FileHistory),
      move |repo| repo.file_history(&requested, HISTORY_LIMIT),
      move |s, result| {
        if s.file_view.path.as_deref() == Some(path.as_str()) {
          match result {
            Ok(revisions) => s.file_view.revisions = revisions,
            Err(error) => s.file_view.history_error = Some(error.to_string())
          }
          s.select_revision(0);
        }
      }
    );
    self.set_file_tab(tab);
  }

  pub(crate) fn close_file_view(&mut self) {
    self.cancel_git_read(ReadKind::FileHistory);
    self.cancel_git_read(ReadKind::Blame);
    self.cancel_git_read(ReadKind::Revision);
    self.file_view = FileView::default();
  }

  /// Switches tab, reading the blame the first time it shows.
  pub(crate) fn set_file_tab(&mut self, tab: FileTab) {
    self.file_view.tab = tab;
    if tab != FileTab::Blame || self.file_view.blame.is_some() {
      return;
    }
    let Some(path) = self.file_view.path.clone() else {
      return;
    };
    let requested = path.clone();
    self.request_git(
      Some(ReadKind::Blame),
      move |repo| {
        repo
          .blame(&requested, None)
          .or_else(|e| repo.blame(&requested, Some("HEAD")).map_err(|_| e))
      },
      move |s, result| {
        if s.file_view.path.as_deref() == Some(path.as_str()) {
          let blame = result.map_err(|e| e.to_string());
          s.file_view.groups = blame.as_ref().map(|l| blame_groups(l)).unwrap_or_default();
          s.file_view.heat = blame.as_ref().map(|l| heat(l)).unwrap_or_default();
          s.file_view.blame = Some(blame);
        }
      }
    );
  }

  /// Shows revision `i`'s diff of the file.
  pub(crate) fn select_revision(&mut self, i: usize) {
    let Some(r) = self.file_view.revisions.get(i) else {
      return;
    };
    let (id, change) = (r.commit.id.clone(), r.change.clone());
    let requested = change.clone();
    let path = self.file_view.path.clone();
    self.file_view.selected = Some(i);
    self.file_view.diff.set_files(Vec::new());
    self.file_view.diff_source = None;
    self.file_view.diff_images = None;
    self.file_view.diff_sounds = None;
    self.file_view.diff_error = None;
    self.request_git(
      Some(ReadKind::Revision),
      move |repo| repo.file_versions(&id, &requested),
      move |s, result| {
        if s.file_view.path != path || s.file_view.selected != Some(i) {
          return;
        }
        match result {
          Ok(versions) => {
            let diff = lines::file_diff(&change, &versions, s.diff_options());
            let fv = &mut s.file_view;
            fv.diff.set_files(vec![diff]);
            fv.diff.set_wrap(s.settings.diff.wrap);
            fv.diff_source = Some((change, versions));
            s.diff_nav = None;
            s.load_diff_images(crate::diff_tools::Which::File);
          }
          Err(error) => s.file_view.diff_error = Some(error.to_string())
        }
      }
    );
  }

  /// Picks the commit `id` from Blame and shows its details under the file.
  pub(crate) fn pick_blame(&mut self, id: &str) {
    if self.file_view.picked.as_deref() == Some(id) {
      self.close_commit();
      return;
    }
    self.file_view.picked = Some(id.to_owned());
    // To the history under the file view, which stays open.
    let fv = std::mem::take(&mut self.file_view);
    self.set_page(Page::History);
    self.file_view = fv;
    match self.commits.iter().position(|c| c.id == id) {
      Some(i) => self.select(i),
      None => {
        self.selected = None;
        self.detail = None;
        self.selected_file = None;
        self.clear_diff();
        let id = id.to_owned();
        let requested = id.clone();
        self.request_git(
          Some(ReadKind::Commit),
          move |repo| repo.commit(&requested),
          move |s, result| {
            if s.file_view.picked.as_deref() == Some(id.as_str()) {
              s.detail = Some(result.map_err(|e| e.to_string()));
            }
          }
        );
      }
    }
  }

  /// Moves the History tab's selection `delta` rows.
  fn step_revision(&mut self, delta: isize, tx: &mut Tx) {
    let revisions = &self.file_view.revisions;
    let Some(last) = revisions.len().checked_sub(1) else {
      return;
    };
    let i = match self.file_view.selected {
      Some(i) => i.saturating_add_signed(delta).min(last),
      None => 0
    };
    let key = revision_key(&revisions[i].commit.id);
    self.select_revision(i);
    tx.scroll_into_view(key);
  }
}

/// The window's keys while the file view is open: Esc closes it, the arrows
/// walk History.
pub(crate) fn on_key(s: &mut State, k: &KeyEvent, tx: &mut Tx) -> bool {
  if !s.file_view.is_open() {
    return false;
  }
  match k.key {
    Key::Escape => s.close_file_view(),
    Key::Up if s.file_view.tab == FileTab::History => s.step_revision(-1, tx),
    Key::Down if s.file_view.tab == FileTab::History => s.step_revision(1, tx),
    _ => return false
  }
  true
}

/// The "File History" and "Blame" items for a file's context menu.
pub(crate) fn menu_items(path: &str) -> [MenuItem; 2] {
  let (a, b) = (path.to_owned(), path.to_owned());
  [
    MenuItem::new("File History")
      .key("menu:file-history")
      .glyph(&crate::icons::HISTORY)
      .on_select(move |s: &mut State| {
        s.file_view.menu = None;
        s.open_file_view(&a, FileTab::History);
      }),
    MenuItem::new("Blame")
      .key("menu:blame")
      .glyph(&crate::icons::BLAME)
      .on_select(move |s: &mut State| {
        s.file_view.menu = None;
        s.open_file_view(&b, FileTab::Blame);
      })
  ]
}

/// `item`, the row keyed `key` for the file at `path`, with the one right-click
/// menu every file row shares: stage, unstage or discard it (for a local change
/// on `side`), file history and blame, copy its path and open it.
pub(crate) fn with_menu(
  s: &State, item: El, key: &str, path: &str, side: Option<gitux_git::Side>, k: &Kit,
  layer: &mut Vec<El>
) -> El {
  file_menu(s, menu_trigger(item, key, path), key, path, side, k, layer)
}

/// `item`, made to open the menu of row `key` (for `path`) on a right click.
pub(crate) fn menu_trigger(item: El, key: &str, path: &str) -> El {
  let (row, file) = (key.to_owned(), path.to_owned());
  item.on_secondary_press(move |s: &mut State, at: PointerPress, _: &mut Tx| {
    s.file_view.menu = Some((row.clone(), file.clone(), at));
  })
}

/// The file menu of row `key`, when it is open, around `item`: the row itself,
/// or an empty stand-in for a row a virtual list builds without the overlay
/// layer.
pub(crate) fn file_menu(
  s: &State, item: El, key: &str, path: &str, side: Option<gitux_git::Side>, k: &Kit,
  layer: &mut Vec<El>
) -> El {
  let point = s
    .file_view
    .menu
    .as_ref()
    .filter(|(r, ..)| r == key)
    .map(|(_, _, at)| *at);
  if point.is_none() {
    return item;
  }
  let [history, blame] = menu_items(path);
  let mut menu = context_menu(format!("file-menu:{key}"), item, point);
  // On a selection of several files, the working-tree actions take them all.
  let n = side.map_or(1, |sd| s.targets(sd, path).len());
  let files = |verb: &str| {
    if n > 1 {
      format!("{verb} {n} Files")
    } else {
      verb.to_string()
    }
  };
  match side {
    Some(gitux_git::Side::Unstaged) => {
      let (a, b) = (path.to_owned(), path.to_owned());
      menu = menu
        .item(
          MenuItem::new(files("Stage"))
            .key("menu:stage")
            .glyph(&crate::icons::STAGE)
            .on_select(move |s: &mut State| {
              s.file_view.menu = None;
              s.toggle_stage(gitux_git::Side::Unstaged, &a);
            })
        )
        .item(
          MenuItem::new(if n > 1 {
            format!("Discard {n} Files…")
          } else {
            "Discard Changes…".into()
          })
          .key("menu:discard")
          .danger_glyph(&crate::icons::DISCARD)
          .on_select(move |s: &mut State| {
            s.file_view.menu = None;
            s.ask_discard(Some(&b));
          })
        )
        .separator();
    }
    Some(gitux_git::Side::Staged) => {
      let a = path.to_owned();
      menu = menu
        .item(
          MenuItem::new(files("Unstage"))
            .key("menu:unstage")
            .glyph(&crate::icons::UNSTAGE)
            .on_select(move |s: &mut State| {
              s.file_view.menu = None;
              s.toggle_stage(gitux_git::Side::Staged, &a);
            })
        )
        .separator();
    }
    None => {}
  }
  if side == Some(gitux_git::Side::Unstaged) {
    let p = path.to_owned();
    menu = menu
      .item(
        MenuItem::new("Ignore…")
          .key("menu:ignore")
          .glyph(&crate::icons::IGNORE)
          .on_select(move |s: &mut State| s.open_ignore(Some((&p, false))))
      )
      .separator();
  }
  let (c, o) = (path.to_owned(), path.to_owned());
  let menu = menu
    .item(history)
    .item(blame)
    .separator()
    .item(
      MenuItem::new("Copy Path")
        .key("menu:copy-path")
        .glyph(&crate::icons::COPY)
        .on_select_tx(move |s: &mut State, tx: &mut Tx| {
          s.file_view.menu = None;
          tx.copy(c.clone());
        })
    )
    .item(
      MenuItem::new("Open")
        .key("menu:open")
        .glyph(&crate::icons::OPEN)
        .on_select(move |s: &mut State| {
          s.file_view.menu = None;
          s.open_in_app(&o);
        })
    );
  let menu = match crate::forge::file_web_item(s, path) {
    Some(w) => menu.item(w),
    None => menu
  };
  let menu =
    match crate::gitlab_view::open_item(s.gitlab_file_url(path), |s| s.file_view.menu = None) {
      Some(open) => menu.item(open),
      None => menu
    };
  menu
    .on_close(|s: &mut State| s.file_view.menu = None)
    .build(k, layer)
}

/// How long ago `seconds` was, from `now`, in the largest whole unit: "3 days
/// ago".
pub(crate) fn relative_time(seconds: i64, now: i64) -> String {
  let ago = (now - seconds).max(0);
  let (n, unit) = match ago {
    0..60 => return "just now".into(),
    60..3_600 => (ago / 60, "minute"),
    3_600..86_400 => (ago / 3_600, "hour"),
    86_400..604_800 => (ago / 86_400, "day"),
    604_800..2_629_746 => (ago / 604_800, "week"),
    2_629_746..31_556_952 => (ago / 2_629_746, "month"),
    _ => (ago / 31_556_952, "year")
  };
  if n == 1 {
    format!("1 {unit} ago")
  } else {
    format!("{n} {unit}s ago")
  }
}

fn revision_key(id: &str) -> String {
  format!("file-rev:{id}")
}

/// The strip across the top: the file's name and folder, the tabs, and close.
fn header(s: &State, path: &str, k: &Kit, t: &tok::Theme) -> El {
  let (dir, name) = match path.rsplit_once('/') {
    Some((dir, name)) => (dir.to_owned(), name.to_owned()),
    None => (String::new(), path.to_owned())
  };
  let tabs = SegmentedControl::new(
    &["History", "Blame"],
    Some((s.file_view.tab == FileTab::Blame) as usize)
  )
  .width(Some(160.0))
  .on_pick(|s: &mut State, i, _: &mut Tx| {
    s.set_file_tab(if i == 1 {
      FileTab::Blame
    } else {
      FileTab::History
    })
  })
  .build(k)
  .key("file-tabs");
  row()
    .key("file-view-header")
    .w_full()
    .h(style::STRIP_H)
    .pl(GUTTER)
    .pr(EDGE)
    .gap(ICON_GAP)
    .items_center()
    .fill(style::panel())
    .child(style::glyph(&icons::FILE, style::dim()))
    .child(text(name).font(style::STRONG).color(t.text).truncate())
    .child(
      text(dir)
        .font(style::BODY)
        .color(style::faint())
        .truncate_head()
        .min_w(0.0)
        .shrink()
    )
    .child(el().w(GUTTER))
    .child(tabs)
    .child(el().grow(1.0))
    .child(
      style::icon_button(&icons::CLOSE, "Close (Esc)")
        .on_press(|s: &mut State| s.close_file_view())
        .build(k)
        .key("file-view-close")
    )
}

/// A message centred in a pane.
fn message(key: &str, msg: &str) -> El {
  col()
    .key(key.to_owned())
    .grow(1.0)
    .w_full()
    .self_stretch()
    .center()
    .padding(24.0)
    .child(text(msg.to_owned()).font(style::BODY).color(style::faint()))
}

/// One History row in the main history's columns.
fn table_row(h: f32, cells: [El; 5]) -> El {
  let [kind, desc, author, date, id] = cells;
  row()
    .w_full()
    .h(h)
    .px(GUTTER)
    .gap(GUTTER)
    .items_center()
    .child(el().w(style::ICON).child(kind))
    .child(col().grow(1.0).min_w(0.0).child(desc))
    .child(col().w(AUTHOR_W).child(author))
    .child(col().w(DATE_W).child(date))
    .child(col().w(ID_W).child(id))
}

fn revision_list(s: &State, revisions: &[FileRevision], t: &tok::Theme) -> El {
  let current = s.file_view.path.as_deref().unwrap_or_default();
  let now = jiff::Zoned::now();
  let header = table_row(
    style::STRIP_H,
    [
      el(),
      style::label("Description"),
      style::label("Author"),
      style::label("Date"),
      style::label("Commit")
    ]
  )
  .fill(style::panel());
  let mut list = col().key("file-revisions").w_full();
  for (i, r) in revisions.iter().enumerate() {
    let c = &r.commit;
    let selected = s.file_view.selected == Some(i);
    let (letter, color) = detail::badge(r.change.kind);
    // Before a rename the file had another name; say which.
    let mut desc = row().w_full().gap(ICON_GAP).items_center().child(
      col().min_w(0.0).shrink().child(
        text(c.summary.clone())
          .font(style::BODY)
          .color(t.text)
          .truncate()
      )
    );
    if r.change.path != current {
      desc = desc.child(
        text(r.change.path.clone())
          .font(style::BODY)
          .color(style::faint())
          .truncate_head()
          .min_w(0.0)
          .shrink()
      );
    }
    let author = row()
      .gap(ICON_GAP)
      .items_center()
      .child(history::avatar(&c.author, 16.0))
      .child(
        text(c.author.clone())
          .font(style::BODY)
          .color(t.text_secondary)
          .truncate()
          .min_w(0.0)
          .shrink()
      );
    let item = table_row(
      ROW_H,
      [
        detail::badge_el(letter, color),
        desc,
        author,
        text(history::short_time(c.time, &now))
          .font(style::BODY)
          .color(t.text_secondary)
          .truncate(),
        text(c.short_id().to_owned())
          .font(style::MONO)
          .color(if selected { t.text } else { style::faint() })
          .truncate()
      ]
    )
    .key(revision_key(&c.id))
    .on_press(move |s: &mut State| s.select_revision(i));
    list = list.child(if selected {
      style::selected(item)
    } else if i % 2 == 1 {
      item.fill(t.hover)
    } else {
      item
    });
  }
  col()
    .key("file-history")
    .grow(1.0)
    .w_full()
    .min_h(0.0)
    .child(header)
    .child(style::hline())
    .child(style::scrolls(
      col()
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .scroll(ScrollSpec { stick_bottom: false })
        .child(list)
    ))
}

/// The selected revision's diff of the file, under the unified/split switch.
fn revision_diff(s: &State, k: &Kit, t: &tok::Theme, layer: &mut Vec<El>) -> El {
  if let Some(e) = &s.file_view.diff_error {
    return message("file-diff", e);
  }
  let Some(i) = s.file_view.selected else {
    return message("file-diff", "Select a commit to see its changes");
  };
  let summary = s
    .file_view
    .revisions
    .get(i)
    .map(|r| r.commit.summary.clone())
    .unwrap_or_default();
  let split = s.file_view.diff.mode() == DiffMode::Split;
  let modes = crate::diff_tools::mode_toggle(split, |s, m| s.file_view.diff.set_mode(m));
  let bar = row()
    .w_full()
    .h(style::STRIP_H)
    .pl(GUTTER)
    .pr(EDGE)
    .gap(ICON_GAP)
    .items_center()
    .fill(style::panel())
    .child(
      col().grow(1.0).min_w(0.0).child(
        text(summary)
          .font(style::BODY)
          .color(t.text_secondary)
          .truncate()
      )
    );
  // The same tools as the commit's diff bar.
  let bar = match s.file_view.diff.selection() {
    Some(_) => bar.child(
      rune_kit::Button::new("Copy")
        .icon(&icons::COPY)
        .variant(rune_kit::ButtonVariant::Ghost)
        .on_press_tx(|s: &mut State, tx: &mut Tx| s.copy_selected_lines(tx))
        .build(k)
        .key("copy-lines")
    ),
    None => bar
  };
  let bar = bar
    .child(crate::diff_tools::controls(s, k, layer))
    .child(el().w(1.0).h(14.0).mx(2.0).fill(style::line()))
    .child(modes);
  let view = crate::diff_tools::view(s, k, crate::diff_tools::Which::File);
  col()
    .key("file-diff")
    .grow(1.0)
    .w_full()
    .min_h(0.0)
    .child(bar)
    .child(style::hline())
    .child(col().grow(1.0).min_h(0.0).w_full().child(view))
}

fn history_tab(s: &State, k: &Kit, t: &tok::Theme, layer: &mut Vec<El>) -> El {
  let fv = &s.file_view;
  let top = match &fv.history_error {
    Some(e) => message("file-history", e),
    None if fv.revisions.is_empty() => message("file-history", "No commits touched this file yet"),
    None => revision_list(s, &fv.revisions, t)
  };
  // The revision's diff under the list, as tall as the history's commit
  // details; the gap between them drags it.
  col()
    .key("file-history-split")
    .grow(1.0)
    .w_full()
    .min_h(0.0)
    .child(island(top).grow(1.0).w_full().min_h(80.0))
    .child(crate::layout::grip(crate::layout::Pane::Detail))
    .child(
      island(revision_diff(s, k, t, layer))
        .h(s.widths.get(crate::layout::Pane::Detail))
        .shrink()
        .w_full()
        .min_h(0.0)
    )
}

/// Each commit's heat by the rank of its time among the file's commits, so the
/// scale spreads evenly however the ages bunch up: 0 for the oldest, 1 for the
/// newest.
fn heat(lines: &[BlameLine]) -> std::collections::HashMap<String, f32> {
  let mut commits: Vec<(i64, &str)> = lines
    .iter()
    .filter(|l| !l.uncommitted())
    .map(|l| (l.time, l.id.as_str()))
    .collect();
  commits.sort_unstable();
  commits.dedup_by(|a, b| a.1 == b.1);
  let last = commits.len().saturating_sub(1).max(1) as f32;
  commits
    .iter()
    .enumerate()
    .map(|(i, (_, id))| {
      (
        id.to_string(),
        if commits.len() == 1 {
          1.0
        } else {
          i as f32 / last
        }
      )
    })
    .collect()
}

/// The heatmap's colour at `h`: a dark, dull orange for old code up to a bright
/// one for new.
pub(crate) fn heat_color(h: f32) -> rune::Color {
  let h = h.clamp(0.0, 1.0);
  rune::oklch(0.40 + 0.42 * h, 0.07 + 0.11 * h, 42.0 + 30.0 * h)
}

/// Older → newer, as a strip of the heatmap's colours.
fn heat_legend() -> El {
  let mut swatches = row().h(8.0).radius(2.0).clip_rounded(2.0);
  for i in 0..8 {
    swatches = swatches.child(el().w(10.0).h(8.0).fill(heat_color(i as f32 / 7.0)));
  }
  row()
    .key("blame-legend")
    .gap(6.0)
    .items_center()
    .child(text("Older").font(style::SMALL).color(style::faint()))
    .child(swatches)
    .child(text("Newer").font(style::SMALL).color(style::faint()))
}

/// Run `g` of the blame: the commit beside its lines.
fn blame_group(s: &State, g: usize) -> El {
  let fv = &s.file_view;
  let (Some(Ok(lines)), Some(range)) = (&fv.blame, fv.groups.get(g)) else {
    return el();
  };
  let first = &lines[range.start];
  let digits = lines.len().to_string().len();
  let numbers: Vec<String> = lines[range.clone()]
    .iter()
    .map(|l| format!("{:>digits$}", l.line_no))
    .collect();
  let code: Vec<&str> = lines[range.clone()]
    .iter()
    .map(|l| l.text.as_str())
    .collect();
  let code_font = rune::TextStyle { line_height: LINE_H, ..style::MONO };
  let now = jiff::Timestamp::now().as_second();

  // Uncommitted lines are the newest of all: the hottest colour.
  let heat = heat_color(if first.uncommitted() {
    1.0
  } else {
    fv.heat.get(&first.id).copied().unwrap_or(0.0)
  });
  let gutter = if first.uncommitted() {
    row().child(
      text("Not committed yet")
        .font(style::SMALL)
        .color(heat)
        .truncate()
    )
  } else {
    row()
      .child(
        text(first.id[..7.min(first.id.len())].to_owned())
          .font(style::MONO_SMALL)
          .color(heat)
      )
      .child(
        col().grow(1.0).min_w(0.0).child(
          text(first.author.clone())
            .font(style::SMALL)
            .color(style::dim())
            .truncate()
        )
      )
      .child(
        text(relative_time(first.time, now))
          .font(style::SMALL)
          .color(style::faint())
      )
  };
  let gutter = gutter
    .w(GUTTER_W)
    .h(LINE_H)
    .pl(GUTTER)
    .pr(GUTTER)
    .gap(ICON_GAP)
    .items_center()
    .help(format!("{}\n{}", first.summary, first.author));
  let picked = fv.picked.as_deref() == Some(first.id.as_str());
  let hovered = fv.hover.as_deref() == Some(first.id.as_str());
  let mut group = row()
    .w_full()
    .h(range.len() as f32 * LINE_H)
    .items_start()
    .child(el().w(3.0).self_stretch().fill(heat))
    // The tint runs the group's full height; the commit sits on its first line.
    .child(col().self_stretch().fill(heat.alpha(0.12)).child(gutter))
    .child(el().w(1.0).self_stretch().fill(style::line()))
    .child(
      text(numbers.join("\n"))
        .font(code_font)
        .color(style::faint())
        .nowrap()
        .pl(GUTTER)
        .pr(GUTTER)
    )
    .child(
      col()
        .grow(1.0)
        .min_w(0.0)
        .child(
          text(code.join("\n"))
            .font(code_font)
            .color(style::text())
            .nowrap()
        )
        .clip_rounded(0.0)
    );
  group = if picked {
    style::selected(group)
  } else if hovered {
    group.fill(style::accent().alpha(0.08))
  } else if g % 2 == 1 {
    group.fill(style::theme().hover)
  } else {
    group
  };
  if first.uncommitted() {
    return group;
  }
  let (id, hover) = (first.id.clone(), first.id.clone());
  group
    .on_press(move |s: &mut State| s.pick_blame(&id))
    .on_hover_change(move |s: &mut State, inside, _: &mut Tx| {
      if inside {
        s.file_view.hover = Some(hover.clone());
      } else if s.file_view.hover.as_deref() == Some(hover.as_str()) {
        s.file_view.hover = None;
      }
    })
}

fn blame_tab(s: &State, cx: &mut Cx<State>, t: &tok::Theme, layer: &mut Vec<El>) -> El {
  let fv = &s.file_view;
  let pane = match &fv.blame {
    None => message("blame", "Reading the blame…"),
    Some(Err(e)) => message("blame", e),
    Some(Ok(lines)) if lines.is_empty() => message("blame", "The file is empty"),
    Some(Ok(lines)) => {
      let commits = {
        let mut ids: Vec<&str> = lines.iter().map(|l| l.id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        ids.len()
      };
      let count = format!(
        "{} {} from {} {}",
        lines.len(),
        if lines.len() == 1 { "line" } else { "lines" },
        commits,
        if commits == 1 { "commit" } else { "commits" }
      );
      let strip = row()
        .w_full()
        .h(style::STRIP_H)
        .px(GUTTER)
        .gap(ICON_GAP)
        .items_center()
        .fill(style::panel())
        .child(style::label(&count))
        .child(el().grow(1.0))
        .child(heat_legend());
      let rows = col()
        .key("blame-rows")
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
          fv.groups.len(),
          LINE_H,
          |s: &State, i| {
            let start = s.file_view.groups.get(i).map_or(i, |g| g.start);
            format!("blame:{start}").into()
          },
          blame_group
        )
        .virtual_row_heights(|s: &State, i| {
          s.file_view
            .groups
            .get(i)
            .map_or(LINE_H, |g| g.len() as f32 * LINE_H)
        });
      col()
        .key("blame")
        .grow(1.0)
        .w_full()
        .min_h(0.0)
        .child(strip)
        .child(style::hline())
        .child(style::scrolls(
          col()
            .key("blame-scroll")
            .grow(1.0)
            .min_h(0.0)
            .w_full()
            .scroll(ScrollSpec { stick_bottom: false })
            .child(rows)
        ))
    }
  };
  let mut c = col()
    .key("blame-split")
    .grow(1.0)
    .w_full()
    .min_h(0.0)
    .child(island(pane).grow(1.0).w_full().min_h(80.0));
  // The picked commit's details, as the history shows them.
  let shown = match &s.detail {
    Some(Ok(d)) => fv.picked.as_deref() == Some(d.id.as_str()),
    Some(Err(_)) => fv.picked.is_some(),
    None => false
  };
  if shown {
    c = detail::panel(c, s, cx, t, layer);
  }
  c
}

/// The file view, in place of the main column.
pub fn view(s: &State, cx: &mut Cx<State>, t: &tok::Theme, layer: &mut Vec<El>) -> El {
  let k = style::kit(cx.system_dark());
  let path = s.file_view.path.clone().unwrap_or_default();
  let body = match s.file_view.tab {
    FileTab::History => history_tab(s, &k, t, layer),
    FileTab::Blame => blame_tab(s, cx, t, layer)
  };
  col()
    .key("file-view")
    .grow(1.0)
    .w_full()
    .min_h(0.0)
    .gap(GAP)
    .child(island(header(s, &path, &k, t)))
    .child(body)
}

/// The `blame` and `file-history` scenes: the newest commit's first modified
/// file, opened at `tab`; in Blame, its newest line's commit is picked and its
/// oldest one's hovered.
pub(crate) fn scene(s: &mut State, tab: FileTab) {
  s.select(0);
  let path = match &s.detail {
    Some(Ok(d)) => d
      .files
      .iter()
      .find(|f| f.kind == gitux_git::ChangeKind::Modified)
      .or(d.files.first())
      .map(|f| f.path.clone()),
    _ => None
  };
  // GITUX_SCENE_FILE picks the file, for looking at one with a long history.
  let Some(path) = std::env::var("GITUX_SCENE_FILE").ok().or(path) else {
    return;
  };
  s.open_file_view(&path, tab);
  if tab != FileTab::Blame {
    return;
  }
  let Some(Ok(lines)) = &s.file_view.blame else {
    return;
  };
  let newest = lines
    .iter()
    .filter(|l| !l.uncommitted())
    .max_by_key(|l| l.time)
    .map(|l| l.id.clone());
  let oldest = lines
    .iter()
    .filter(|l| !l.uncommitted())
    .min_by_key(|l| l.time)
    .map(|l| l.id.clone());
  if let Some(id) = newest {
    s.pick_blame(&id);
  }
  s.file_view.hover = oldest;
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
  use std::path::PathBuf;

  use rune::{Env, Runtime};

  use super::*;
  use crate::view;

  /// A repository where a.txt is added by Alice, edited by Bob, then renamed to
  /// b.txt with one more line by Carol; b.txt also has an uncommitted edit.
  /// Removed on drop.
  struct Scratch(PathBuf);

  impl Scratch {
    fn new(name: &str) -> Self {
      let dir = std::env::temp_dir().join(format!("gitux-fileview-{name}-{}", std::process::id()));
      std::fs::remove_dir_all(&dir).ok();
      std::fs::create_dir_all(&dir).unwrap();
      let s = Scratch(dir);
      s.git(&["init", "-q", "-b", "main"]);
      s.git(&["config", "commit.gpgsign", "false"]);
      s.git(&["config", "user.email", "t@example.com"]);
      s.commit(
        "Alice",
        "a.txt",
        "one\ntwo\nthree\nfour\nfive\nsix\n",
        "Add a"
      );
      s.commit(
        "Bob",
        "a.txt",
        "one\nTWO\nthree\nfour\nfive\nsix\n",
        "Shout two"
      );
      s.git(&["mv", "a.txt", "b.txt"]);
      s.commit(
        "Carol",
        "b.txt",
        "one\nTWO\nthree\nfour\nfive\nsix\nseven\n",
        "Move to b and add seven"
      );
      std::fs::write(
        s.0.join("b.txt"),
        "one\nTWO\nthree\nfour\nfive\nsix\nseven\neight\n"
      )
      .unwrap();
      s
    }

    fn git(&self, args: &[&str]) {
      let ok = std::process::Command::new("git")
        .args(args)
        .current_dir(&self.0)
        .status()
        .unwrap()
        .success();
      assert!(ok, "git {args:?}");
    }

    fn commit(&self, who: &str, path: &str, contents: &str, msg: &str) {
      std::fs::write(self.0.join(path), contents).unwrap();
      self.git(&["add", "-A"]);
      self.git(&["-c", &format!("user.name={who}"), "commit", "-q", "-m", msg]);
    }
  }

  impl Drop for Scratch {
    fn drop(&mut self) {
      std::fs::remove_dir_all(&self.0).ok();
    }
  }

  fn runtime(repo: &Scratch) -> Runtime<State> {
    let env = Env { system_dark: true, scale: 2.0 };
    let mut rt = Runtime::new(State::load(repo.0.clone()), view, (1100.0, 700.0), env);
    rt.on_key = Some(crate::on_key);
    rt.frame(0.0);
    rt
  }

  fn settle(rt: &mut Runtime<State>) {
    for _ in 0..30 {
      rt.frame(1.0 / 60.0);
    }
  }

  fn press(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is on screen"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
  }

  fn right_click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is on screen"));
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    settle(rt);
  }

  #[test]
  fn file_history_from_a_commits_file_follows_the_rename_and_esc_closes_it() {
    let repo = Scratch::new("history");
    let mut rt = runtime(&repo);
    rt.update(|s, _| s.select(0));
    settle(&mut rt);

    right_click(&mut rt, "file:b.txt");
    assert!(rt.state.file_view.menu.is_some());
    press(&mut rt, "menu:file-history");
    let fv = &rt.state.file_view;
    assert_eq!(fv.path.as_deref(), Some("b.txt"));
    assert_eq!(fv.tab, FileTab::History);
    assert!(fv.menu.is_none());
    let paths: Vec<_> = fv
      .revisions
      .iter()
      .map(|r| r.change.path.as_str())
      .collect();
    assert_eq!(
      paths,
      ["b.txt", "a.txt", "a.txt"],
      "followed back through the rename"
    );
    assert_eq!(fv.selected, Some(0), "the newest commit's diff shows");
    assert_eq!(fv.diff.files().len(), 1);
    assert!(
      rt.find("file-view").is_some() && rt.find("history").is_none(),
      "in place of the history"
    );

    let oldest = rt.state.file_view.revisions[2].commit.id.clone();
    press(&mut rt, &revision_key(&oldest));
    assert_eq!(rt.state.file_view.selected, Some(2));
    let f = &rt.state.file_view.diff.files()[0];
    assert_eq!(
      (f.old_path.as_deref(), f.new_path.as_deref()),
      (None, Some("a.txt")),
      "added under its old name"
    );

    rt.key(KeyEvent::from(Key::Up));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.file_view.selected, Some(1));

    rt.key(KeyEvent::from(Key::Escape));
    settle(&mut rt);
    assert!(!rt.state.file_view.is_open());
    assert!(rt.find("file-view").is_none() && rt.find("history").is_some());
  }

  #[test]
  fn blame_groups_lines_by_commit_and_a_click_shows_that_commit() {
    let repo = Scratch::new("blame");
    let mut rt = runtime(&repo);
    rt.update(|s, _| s.open_file_view("b.txt", FileTab::Blame));
    settle(&mut rt);

    let Some(Ok(lines)) = &rt.state.file_view.blame else {
      panic!("blame read")
    };
    let who: Vec<_> = lines.iter().map(|l| l.author.as_str()).collect();
    assert_eq!(
      who,
      [
        "Alice",
        "Bob",
        "Alice",
        "Alice",
        "Alice",
        "Alice",
        "Carol",
        "Not Committed Yet"
      ]
    );
    assert_eq!(rt.state.file_view.groups, [0..1, 1..2, 2..6, 6..7, 7..8]);
    let alice = lines[0].id.clone();
    for start in [0, 1, 2, 6, 7] {
      assert!(
        rt.find(&format!("blame:{start}")).is_some(),
        "group at line {start}"
      );
    }

    let (x, y) = rt.find("blame:2").unwrap();
    rt.pointer_move(x, y);
    settle(&mut rt);
    assert_eq!(
      rt.state.file_view.hover.as_deref(),
      Some(alice.as_str()),
      "hovering marks Alice's commit"
    );

    assert!(rt.find("detail").is_none());
    press(&mut rt, "blame:2");
    assert_eq!(rt.state.file_view.picked.as_deref(), Some(alice.as_str()));
    let Some(Ok(d)) = &rt.state.detail else {
      panic!("details read")
    };
    assert_eq!(d.id, alice);
    assert!(
      rt.find("detail").is_some(),
      "its details show under the blame"
    );

    // The gap above the details drags them taller.
    let before = rt.state.widths.get(crate::layout::Pane::Detail);
    let (x, y0) = rt.find("grip:detail").expect("the details have a grip");
    rt.pointer_move(x, y0);
    settle(&mut rt);
    rt.pointer_down(x, y0);
    settle(&mut rt);
    rt.pointer_move(x, y0 - 40.0);
    settle(&mut rt);
    rt.pointer_move(x, y0 - 80.0);
    settle(&mut rt);
    rt.pointer_up(x, y0 - 80.0);
    settle(&mut rt);
    assert_eq!(
      rt.state.widths.get(crate::layout::Pane::Detail),
      before + 80.0
    );

    // The corner button, Escape and clicking the commit again all close it.
    press(&mut rt, "commit-close");
    assert_eq!(rt.state.file_view.picked, None);
    assert!(rt.find("detail").is_none());
    press(&mut rt, "blame:2");
    assert!(rt.find("detail").is_some());
    rt.key(KeyEvent::from(Key::Escape));
    settle(&mut rt);
    assert_eq!(rt.state.file_view.picked, None);
    assert!(
      rt.state.file_view.is_open(),
      "Escape closes the commit before the file view"
    );
    press(&mut rt, "blame:2");
    press(&mut rt, "blame:2");
    assert_eq!(rt.state.file_view.picked, None);
    press(&mut rt, "blame:2");

    press(&mut rt, "file-view-close");
    assert!(!rt.state.file_view.is_open());
    let selected = rt.state.selected.map(|i| rt.state.commits[i].id.clone());
    assert_eq!(
      selected.as_deref(),
      Some(alice.as_str()),
      "and it stays selected in the history"
    );
  }

  #[test]
  fn local_changes_files_offer_history_and_blame() {
    let repo = Scratch::new("changes");
    std::fs::write(repo.0.join("staged.txt"), "x\n").unwrap();
    repo.git(&["add", "staged.txt"]);
    let mut rt = runtime(&repo);
    press(&mut rt, "nav:changes");

    right_click(&mut rt, "unstaged:b.txt");
    press(&mut rt, "menu:blame");
    assert_eq!(rt.state.file_view.path.as_deref(), Some("b.txt"));
    assert_eq!(rt.state.file_view.tab, FileTab::Blame);
    assert!(rt.state.file_view.menu.is_none());
    assert!(rt.find("blame").is_some());

    press(&mut rt, "file-view-close");
    right_click(&mut rt, "staged:staged.txt");
    press(&mut rt, "menu:file-history");
    assert_eq!(rt.state.file_view.path.as_deref(), Some("staged.txt"));
    assert!(rt.state.file_view.revisions.is_empty());
    assert!(
      rt.find("file-history").is_some(),
      "says no commits touched it"
    );
  }

  #[test]
  fn ages_read_in_the_largest_whole_unit() {
    let now = 1_800_000_000;
    assert_eq!(relative_time(now - 5, now), "just now");
    assert_eq!(relative_time(now - 60, now), "1 minute ago");
    assert_eq!(relative_time(now - 3 * 3_600, now), "3 hours ago");
    assert_eq!(relative_time(now - 2 * 86_400, now), "2 days ago");
    assert_eq!(relative_time(now - 15 * 86_400, now), "2 weeks ago");
    assert_eq!(relative_time(now - 100 * 86_400, now), "3 months ago");
    assert_eq!(relative_time(now - 800 * 86_400, now), "2 years ago");
    assert_eq!(
      relative_time(now + 50, now),
      "just now",
      "clock skew reads as now"
    );
  }

  #[test]
  fn heat_ranks_commits_from_oldest_to_newest() {
    let line = |id: &str, time: i64| BlameLine {
      id: id.into(),
      author: String::new(),
      time,
      summary: String::new(),
      line_no: 1,
      text: String::new()
    };
    // Ranked, not scaled: the ancient commit doesn't squash the three recent
    // ones together.
    let lines = [
      line("c", 3_000),
      line("a", 10),
      line("b", 2_999),
      line("c", 3_000),
      line("d", 3_001)
    ];
    let h = heat(&lines);
    assert_eq!(h.len(), 4);
    assert_eq!(h["a"], 0.0);
    assert!((h["b"] - 1.0 / 3.0).abs() < 1e-6);
    assert!((h["c"] - 2.0 / 3.0).abs() < 1e-6);
    assert_eq!(h["d"], 1.0);
    assert_eq!(
      heat(&[line("x", 5)])["x"],
      1.0,
      "a lone commit is the newest"
    );
  }
}
