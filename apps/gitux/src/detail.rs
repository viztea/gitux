//! The pane under the history: the files the selected commit changed on the
//! left; on the right the commit's message and metadata, or the diff of the
//! file picked on the left.

use gitux_git::{ChangeKind, CommitDetail, Side, Signature};
use rune::{Color, Cx, El, ScrollSpec, Tx, col, el, oklch, row, text, tok};
use rune_kit::diff::DiffMode;
use rune_kit::{Button, ButtonVariant, Kit};

use crate::lines::LineAction;
use crate::{State, icons, style};

/// The letter and colour a change shows with, as Fork marks them.
pub(crate) fn badge(kind: ChangeKind) -> (&'static str, Color) {
  match kind {
    ChangeKind::Added => ("A", oklch(0.72, 0.16, 150.0)),
    ChangeKind::Modified => ("M", oklch(0.78, 0.15, 75.0)),
    ChangeKind::Deleted => ("D", oklch(0.66, 0.19, 25.0)),
    ChangeKind::Renamed => ("R", oklch(0.70, 0.14, 300.0)),
    ChangeKind::Copied => ("C", oklch(0.70, 0.14, 340.0)),
    ChangeKind::Conflicted => ("!", oklch(0.66, 0.22, 15.0))
  }
}

/// A change's letter, coloured, in a fixed-width monospace cell.
pub(crate) fn badge_el(letter: &'static str, color: Color) -> El {
  el().size(style::ICON, style::ROW_H).center().child(
    el()
      .size(15.0, 15.0)
      .radius(3.0)
      .fill(color.alpha(0.16))
      .center()
      .child(text(letter).font(style::MONO_SMALL).color(color))
  )
}

/// One metadata row: a dimmed label in a fixed column, then its value.
fn field(label: &str, value: El) -> El {
  row()
    .w_full()
    .h(style::ROW_H)
    .gap(style::GUTTER)
    .items_center()
    .child(col().w(72.0).child(style::label(label)))
    .child(
      row()
        .grow(1.0)
        .min_w(0.0)
        .gap(style::ICON_GAP)
        .items_center()
        .child(value)
    )
}

fn long_time(seconds: i64) -> String {
  jiff::Timestamp::from_second(seconds)
    .map(|t| {
      t.to_zoned(jiff::tz::TimeZone::system())
        .strftime("%a %-d %b %Y, %H:%M")
        .to_string()
    })
    .unwrap_or_default()
}

/// The avatar, name, email and date of a commit's author.
fn byline(sig: &Signature, t: &tok::Theme) -> El {
  row()
    .w_full()
    .gap(10.0)
    .items_center()
    .child(crate::history::avatar(&sig.name, 32.0))
    .child(
      col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(
          row()
            .gap(style::ICON_GAP)
            .items_center()
            .child(
              text(sig.name.clone())
                .font(style::STRONG)
                .color(t.text)
                .truncate()
            )
            .child(
              text(sig.email.clone())
                .font(style::BODY)
                .color(style::faint())
                .truncate()
                .min_w(0.0)
                .shrink()
            )
        )
        .child(
          text(long_time(sig.time))
            .font(style::BODY)
            .color(style::dim())
        )
    )
}

/// A commit id as a link: clicking selects that commit in the history when it
/// is loaded.
fn commit_link(s: &State, id: &str) -> El {
  let short: String = id.chars().take(7).collect();
  let at = s.commits.iter().position(|c| c.id == id);
  let summary = at.map(|i| s.commits[i].summary.clone()).unwrap_or_default();
  let mut link = row()
    .key(format!("parent:{id}"))
    .gap(style::ICON_GAP)
    .items_center()
    .min_w(0.0)
    .child(text(short).font(style::MONO).color(if at.is_some() {
      style::accent()
    } else {
      style::dim()
    }))
    .child(
      text(summary)
        .font(style::BODY)
        .color(style::dim())
        .truncate()
        .min_w(0.0)
        .shrink()
    );
  if let Some(i) = at {
    let id = id.to_owned();
    link = link.on_press(move |s: &mut State| {
      // Under a blame, the linked commit shows in the same panel.
      if s.file_view.is_open() {
        s.pick_blame(&id);
      } else {
        s.select(i);
      }
    });
  }
  link
}

fn info(s: &State, d: &CommitDetail, t: &tok::Theme, k: &Kit) -> El {
  let (subject, body) = match d.message.split_once('\n') {
    Some((s, b)) => (s, b.trim()),
    None => (d.message.as_str(), "")
  };
  let id = d.id.clone();
  let copy = style::icon_button(&rune_kit::glyphs::COPY, "Copy SHA")
    .control_size(rune_kit::ControlSize::Small)
    .on_press_tx(move |_: &mut State, tx: &mut Tx| tx.copy(id.clone()))
    .build(k)
    .key("copy-sha");
  let mut meta = col().w_full().child(
    field(
      "SHA",
      text(d.id.clone())
        .font(style::MONO)
        .color(t.text)
        .truncate()
        .min_w(0.0)
        .shrink()
    )
    .child(copy)
  );
  for (i, p) in d.parents.iter().enumerate() {
    let label = match (i, d.parents.len()) {
      (0, 1) => "Parent",
      (0, _) => "Parents",
      _ => ""
    };
    meta = meta.child(field(label, commit_link(s, p)));
  }
  if d.committer.name != d.author.name || d.committer.email != d.author.email {
    meta = meta.child(field(
      "Committer",
      text(format!(
        "{} · {}",
        d.committer.name,
        long_time(d.committer.time)
      ))
      .font(style::BODY)
      .color(t.text)
      .truncate()
    ));
  }
  if let Some(badge) = crate::signature::badge(s, &d.id) {
    meta = meta.child(field("Signature", badge));
  }
  let summary = s.commits.iter().position(|c| c.id == d.id);
  if let Some(i) = summary.filter(|&i| !s.commits[i].labels.is_empty()) {
    let lane = s
      .graph
      .get(i)
      .map_or(style::accent(), |g| crate::history::lane_color(g.color));
    let mut refs = row().gap(4.0).items_center();
    for chip in crate::history::chips(&s.commits[i].labels) {
      refs = refs.child(crate::history::label_chip(&chip, lane));
    }
    meta = meta.child(field("Refs", refs));
  }

  let mut c = col()
    .key("detail-info")
    .w_full()
    .min_w(0.0)
    .padding(style::GUTTER)
    .gap(style::GUTTER)
    .child(byline(&d.author, t))
    .child(meta);
  if let Some(ci) = crate::ci::section(s, &d.id) {
    c = c.child(style::hline()).child(ci);
  }
  c = c.child(style::hline()).child(
    text(subject.to_string())
      .font(rune::TextStyle::new(14.0, 600.0).lh(20.0))
      .color(t.text)
      .w_full()
      .wrap()
  );
  if !body.is_empty() {
    c = c.child(
      text(body.to_string())
        .font(rune::TextStyle { line_height: 18.0, ..style::BODY })
        .color(style::dim())
        .w_full()
        .wrap()
    );
  }
  col()
    .grow(1.0)
    .min_w(0.0)
    .self_stretch()
    .min_h(0.0)
    .child(style::scrolls(
      col()
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .scroll(ScrollSpec { stick_bottom: false })
        .child(c)
    ))
}

/// `+adds −dels` in the diff's colours; either side is left out at zero.
fn line_counts(adds: u32, dels: u32) -> El {
  let mut r = row().gap(4.0).items_center();
  if adds > 0 {
    r = r.child(
      text(format!("+{adds}"))
        .font(style::MONO_SMALL)
        .color(oklch(0.72, 0.16, 150.0))
    );
  }
  if dels > 0 {
    r = r.child(
      text(format!("−{dels}"))
        .font(style::MONO_SMALL)
        .color(oklch(0.66, 0.19, 25.0))
    );
  }
  r
}

/// File `i` of commit `d`; in a tree, `depth` places it and its folder isn't
/// repeated.
fn file_row(
  s: &State, d: &CommitDetail, i: usize, depth: Option<usize>, t: &tok::Theme, k: &Kit,
  layer: &mut Vec<El>
) -> El {
  let f = &d.files[i];
  let (letter, color) = badge(f.kind);
  // The name reads first; its folder follows, dimmed, and gives way when space
  // runs out.
  let (dir, name) = match f.path.rsplit_once('/') {
    Some((dir, name)) => (dir.to_owned(), name.to_owned()),
    None => (String::new(), f.path.clone())
  };
  let dir = match (&f.from, depth) {
    (Some(from), _) => format!("from {from}"),
    (None, Some(_)) => String::new(),
    (None, None) => dir
  };
  let indent = depth.map_or(0.0, |d| d as f32 * crate::filetree::STEP + 16.0);
  let (a, r) = d.stats.get(&f.path).copied().unwrap_or_default();
  let mut item = row()
    .key(format!("file:{}", f.path))
    .w_full()
    .h(style::ROW_H)
    .gap(style::ICON_GAP)
    .pl(style::GUTTER + indent)
    .pr(style::GUTTER)
    .items_center()
    .on_press(move |s: &mut State| s.toggle_file(i))
    .child(badge_el(letter, color))
    .child(text(name).font(style::BODY).color(t.text).truncate())
    .child(
      text(dir)
        .font(style::BODY)
        .color(style::faint())
        .truncate_head()
        .min_w(0.0)
        .shrink()
        .grow(1.0)
    )
    .child(line_counts(a, r));
  if s.selected_file == Some(i) {
    item = style::selected(item);
  } else {
    item = item.hover(style::raised());
  }
  crate::file_view::with_menu(
    s,
    item,
    &format!("file:{}", f.path),
    &f.path,
    None,
    k,
    layer
  )
}

fn files(s: &State, d: &CommitDetail, t: &tok::Theme, k: &Kit, layer: &mut Vec<El>) -> El {
  let count = match d.files.len() {
    1 => "1 file".to_string(),
    n => format!("{n} files")
  };
  let (adds, dels) = d
    .stats
    .values()
    .fold((0, 0), |(a, r), (x, y)| (a + x, r + y));
  let mut list = col().key("detail-files").w_full();
  if s.widths.tree {
    let rows = crate::filetree::rows(d.files.iter().map(|f| f.path.as_str()), |p| {
      s.folded.contains(&crate::filetree::fold_key("commit", p))
    });
    for r in rows {
      list = list.child(match r {
        crate::filetree::Row::Folder { path, name, depth, files } => {
          crate::filetree::folder_row(s, "commit", &path, &name, depth, files, None)
        }
        crate::filetree::Row::File { index, depth } => {
          file_row(s, d, index, Some(depth), t, k, layer)
        }
      });
    }
  } else {
    for i in 0..d.files.len() {
      list = list.child(file_row(s, d, i, None, t, k, layer));
    }
  }
  let header = row()
    .w_full()
    .h(style::STRIP_H)
    .pl(style::GUTTER)
    .pr(style::GUTTER)
    .gap(4.0)
    .items_center()
    .fill(style::panel())
    .child(style::label(&count))
    .child(el().grow(1.0))
    .child(line_counts(adds, dels))
    .child(crate::layout::mode_button(s, k, "commit-file-mode"));
  col()
    .w(s.widths.get(crate::layout::Pane::Files))
    .self_stretch()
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

/// The selected file's diff under a bar with the unified/split switch. The diff
/// draws its own header with the path and line counts.
pub(crate) fn diff(s: &State, k: &Kit, t: &tok::Theme, layer: &mut Vec<El>) -> El {
  if let Some(e) = &s.diff_error {
    return col()
      .key("detail-diff")
      .grow(1.0)
      .self_stretch()
      .center()
      .padding(24.0)
      .child(text(e.clone()).font(style::BODY).color(t.text_secondary));
  }
  let split = s.diff.mode() == DiffMode::Split;
  let modes = crate::diff_tools::mode_toggle(split, |s, m| s.diff.set_mode(m));
  let mut bar = row()
    .key("diff-bar")
    .w_full()
    .h(style::STRIP_H)
    .pl(style::GUTTER)
    .pr(style::EDGE)
    .fill(style::panel())
    .gap(style::ICON_GAP)
    .items_center();
  // On the Local Changes page, lines picked on the line numbers can be staged,
  // unstaged or discarded on their own.
  let picked = if s.page == crate::Page::Changes {
    s.selected_changes()
  } else {
    0
  };
  let side = s.selected_change.as_ref().map(|(side, _)| *side);
  if picked > 0 && s.settings.diff.ignore_whitespace {
    bar = bar.child(
      text("Turn off Ignore whitespace to stage lines")
        .font(style::SMALL)
        .color(style::faint())
        .truncate()
        .min_w(0.0)
        .shrink()
    );
  } else if picked > 0 {
    let lines = if picked == 1 {
      "1 line".to_string()
    } else {
      format!("{picked} lines")
    };
    bar = bar.child(text(lines).font(style::MONO_SMALL).color(style::dim()));
    let action = |label: &str,
                  icon: &'static rune::Icon,
                  act: LineAction,
                  key: &str,
                  variant: ButtonVariant| {
      Button::new(label.to_string())
        .icon(icon)
        .variant(variant)
        .on_press(move |s: &mut State| s.line_action(act))
        .build(k)
        .key(key.to_string())
    };
    match side {
      Some(Side::Unstaged) => {
        bar = bar
          .child(action(
            "Stage Lines",
            &icons::STAGE,
            LineAction::Stage,
            "stage-lines",
            ButtonVariant::Submit
          ))
          .child(action(
            "Discard Lines…",
            &icons::DISCARD,
            LineAction::Discard,
            "discard-lines",
            ButtonVariant::Ghost
          ));
      }
      Some(Side::Staged) => {
        bar = bar.child(action(
          "Unstage Lines",
          &icons::UNSTAGE,
          LineAction::Unstage,
          "unstage-lines",
          ButtonVariant::Submit
        ));
      }
      None => {}
    }
  } else if s.page == crate::Page::Changes {
    bar = bar.child(
      text("Click line numbers to stage lines")
        .font(style::SMALL)
        .color(style::faint())
        .truncate()
        .min_w(0.0)
        .shrink()
    );
  }
  if s.diff.selection().is_some() {
    bar = bar.child(
      Button::new("Copy")
        .icon(&icons::COPY)
        .variant(ButtonVariant::Ghost)
        .on_press_tx(|s: &mut State, tx: &mut Tx| s.copy_selected_lines(tx))
        .build(k)
        .key("copy-lines")
    );
  }
  let bar = bar
    .child(el().grow(1.0))
    .child(crate::diff_tools::controls(s, k, layer))
    .child(el().w(1.0).h(14.0).mx(2.0).fill(style::line()))
    .child(modes);
  let view = crate::diff_tools::view(s, k, crate::diff_tools::Which::Commit);
  col()
    .key("detail-diff")
    .grow(1.0)
    .min_w(0.0)
    .self_stretch()
    .min_h(0.0)
    .child(bar)
    .child(style::hline())
    .child(col().grow(1.0).min_h(0.0).w_full().child(view))
}

/// The commit panel under a list of commits (the history, a blame), added to
/// `split`: a grip that drags its height, the commit's details, and a × in the
/// corner that closes it. Escape and clicking the commit again close it too;
/// see [`State::close_commit`].
pub fn panel(split: El, s: &State, cx: &mut Cx<State>, t: &tok::Theme, layer: &mut Vec<El>) -> El {
  split
    .child(crate::layout::grip(crate::layout::Pane::Detail))
    .child(
      col()
        .key("commit-panel")
        .w_full()
        .h(s.widths.get(crate::layout::Pane::Detail))
        .shrink()
        .child(view(s, cx, t, layer).grow(1.0).min_h(0.0))
    )
}

impl State {
  /// Whether a commit panel is showing: the history's selected commit, or the
  /// commit picked in a blame.
  pub(crate) fn commit_shown(&self) -> bool {
    if self.file_view.is_open() {
      self.file_view.tab == crate::file_view::FileTab::Blame && self.file_view.picked.is_some()
    } else {
      self.page == crate::Page::History && self.detail.is_some()
    }
  }

  /// Closes the commit panel, giving the list above it the whole column.
  pub(crate) fn close_commit(&mut self) {
    if self.file_view.is_open() {
      // The commit stays selected in the history, so closing the file view
      // lands on it.
      self.file_view.picked = None;
      return;
    }
    self.selected = None;
    self.shown_stash = None;
    self.detail = None;
    self.selected_file = None;
    self.clear_diff();
  }
}

/// The commit panel's tabs, as Fork has them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum CommitTab {
  /// The message and metadata.
  Commit,
  /// The files it changed beside the picked file's diff.
  #[default]
  Changes,
  /// Every file in its tree, and the picked one's contents.
  Tree
}

/// The strip over the panel: close, the tabs, and who made the commit and when.
fn strip(s: &State, d: &CommitDetail) -> El {
  let close = row()
    .key("commit-close")
    .size(22.0, 22.0)
    .center()
    .radius(4.0)
    .help("Close commit (Esc)")
    .hover(style::raised())
    .paint_contained_self()
    .child(rune::icon(&icons::CLOSE, style::ICON).color(style::dim()))
    .on_press(|s: &mut State| s.close_commit());
  let tab = |key: &str, label: &str, tab: CommitTab| {
    let on = s.commit_tab == tab;
    let r = row()
      .key(format!("commit-tab:{key}"))
      .h(22.0)
      .px(10.0)
      .radius(4.0)
      .center()
      .on_press(move |s: &mut State| {
        s.commit_tab = tab;
        if tab == CommitTab::Changes && s.selected_file.is_none() {
          s.open_first_change();
        }
      })
      .child(text(label.to_string()).font(style::BODY).color(if on {
        style::text()
      } else {
        style::dim()
      }));
    if on {
      r.fill(style::raised())
    } else {
      r.hover(style::raised())
    }
  };
  let subject = d.message.lines().next().unwrap_or_default().to_string();
  row()
    .key("commit-strip")
    .w_full()
    .h(30.0)
    .px(4.0)
    .gap(4.0)
    .items_center()
    .child(close)
    .child(tab("commit", "Commit", CommitTab::Commit))
    .child(tab("changes", "Changes", CommitTab::Changes))
    .child(tab("tree", "File Tree", CommitTab::Tree))
    .child(el().w(12.0))
    .child(crate::history::avatar(&d.author.name, 16.0))
    .child(
      text(d.author.name.clone())
        .font(style::BODY)
        .color(style::text())
        .truncate()
        .min_w(0.0)
        .shrink()
    )
    .child(
      text(d.id.chars().take(9).collect::<String>())
        .font(style::MONO)
        .color(style::faint())
    )
    .child(
      text(long_time(d.author.time))
        .font(style::BODY)
        .color(style::faint())
    )
    .child(
      text(subject)
        .font(style::BODY)
        .color(style::dim())
        .truncate()
        .min_w(0.0)
        .shrink()
        .grow(1.0)
    )
}

pub fn view(s: &State, cx: &mut Cx<State>, t: &tok::Theme, layer: &mut Vec<El>) -> El {
  let pane = col().key("detail").w_full().min_h(0.0);
  let d = match &s.detail {
    Some(Ok(d)) => d,
    Some(Err(e)) => {
      return style::island(
        pane
          .center()
          .child(text(e.clone()).font(style::BODY).color(t.text_secondary))
      );
    }
    None if s.selected.is_some() || s.shown_stash.is_some() => {
      return pane.center().child(
        text("Loading commit…")
          .font(style::BODY)
          .color(t.text_secondary)
      );
    }
    None => return pane
  };
  let k = style::kit(cx.system_dark());
  let body = match s.commit_tab {
    CommitTab::Commit => row()
      .w_full()
      .grow(1.0)
      .min_h(0.0)
      .child(style::island(info(s, d, t, &k).self_stretch())),
    CommitTab::Changes => {
      let right = match s.selected_file {
        Some(_) => diff(s, &k, t, layer),
        None => col()
          .key("detail-diff")
          .grow(1.0)
          .min_w(0.0)
          .center()
          .child(
            text("Select a file to see its changes")
              .font(style::BODY)
              .color(style::faint())
          )
      };
      row()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(style::island(files(s, d, t, &k, layer)))
        .child(crate::layout::grip(crate::layout::Pane::Files))
        .child(style::island(right.self_stretch()))
    }
    CommitTab::Tree => crate::commit_tree::view(s, &d.id, &k, layer)
  };
  pane.child(strip(s, d)).child(body)
}
