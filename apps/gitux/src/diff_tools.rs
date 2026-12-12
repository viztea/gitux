//! What the diff view offers around the code: its colours, the bar's controls
//! (stepping from change to change, wrapping, ignoring whitespace, how much
//! context to keep), the actions on a file's header, and the cards that stand
//! in for a binary file or an image.

use gitux_git::{FileChange, FileVersions};
use rune::{El, Tx, col, el, oklch, row, text};
use rune_kit::diff::{
  DiffLabel, DiffLook, DiffOptions, DiffState, FileDiff, FoldRow, LineKind, LineRef,
  Side as DiffSide
};
use rune_kit::{Kit, Popover};

use crate::{State, icons, style};

/// Which of the app's two diffs: the commit's (or the local change's), or the
/// file history's.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Which {
  Commit,
  File
}

/// An image diff's two sides, decoding or decoded.
pub(crate) type Images = (Option<rune::image::Image>, Option<rune::image::Image>);

/// The choices for how many unchanged lines to keep around each change.
pub(crate) const CONTEXTS: [u32; 4] = [3, 5, 10, 25];

/// Extensions shown as pictures side by side rather than as a binary note.
const IMAGES: [&str; 8] = ["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "avif"];

pub(crate) fn is_image(path: &str) -> bool {
  let ext = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
  ext.is_some_and(|e| IMAGES.contains(&e.as_str()))
}

/// SVG: a picture by default, its text diff on request.
pub(crate) fn is_svg(path: &str) -> bool {
  path.to_ascii_lowercase().ends_with(".svg")
}

/// The diff's colours: the kit's, with the changed words inside a changed line
/// in a clearly stronger tint of the line's own, so a small edit in a long line
/// stands out. Without `words` (Diff › Changed words off) the words take the
/// line's own tint.
pub(crate) fn look(k: &Kit, words: bool) -> DiffLook {
  let (add, del) = (oklch(0.22, 0.045, 150.0), oklch(0.215, 0.045, 25.0));
  let add_word = if words { oklch(0.36, 0.10, 150.0) } else { add };
  let del_word = if words { oklch(0.35, 0.11, 25.0) } else { del };
  DiffLook::from_kit(k)
    .added(add, oklch(0.26, 0.06, 150.0), add_word)
    .removed(del, oklch(0.255, 0.06, 25.0), del_word)
}

/// The byte ranges of `line` to mark when showing whitespace: each tab, and the
/// run of spaces and tabs it ends in.
pub(crate) fn whitespace_marks(line: &str) -> Vec<std::ops::Range<usize>> {
  let trimmed = line.trim_end_matches([' ', '\t', '\n', '\r']).len();
  let body = line.trim_end_matches(['\n', '\r']).len();
  let mut out: Vec<_> = line[..trimmed]
    .match_indices('\t')
    .map(|(i, _)| i..i + 1)
    .collect();
  if trimmed < body {
    out.push(trimmed..body);
  }
  out
}

/// Families named in the settings, kept for the app's life as a font family
/// must be.
fn family_named(name: &str) -> rune::Family {
  use std::collections::HashMap;
  use std::sync::{Mutex, OnceLock};
  static NAMES: OnceLock<Mutex<HashMap<String, &'static str>>> = OnceLock::new();
  let mut names = NAMES
    .get_or_init(Default::default)
    .lock()
    .unwrap_or_else(|e| e.into_inner());
  let leaked = *names
    .entry(name.to_string())
    .or_insert_with(|| Box::leak(format!("{name}, ui-monospace").into_boxed_str()));
  rune::Family::Named(leaked)
}

/// Folded unchanged lines draw as a quiet separator with buttons that open
/// twenty lines toward either hunk, rather than a row repeating the hunk's raw
/// `@@` header.
pub(crate) const FOLD: FoldRow = FoldRow::LineInfo;

/// Sizes as people read them: `812 B`, `14.2 KB`, `3.1 MB`.
pub(crate) fn human_size(n: usize) -> String {
  match n {
    0..1024 => format!("{n} B"),
    1024..1_048_576 => format!("{:.1} KB", n as f64 / 1024.0),
    _ => format!("{:.1} MB", n as f64 / 1_048_576.0)
  }
}

/// The diff's own wording: "unchanged" lines, and a binary file's sizes before
/// and after.
pub(crate) fn labels(s: &State, w: Which) -> impl Fn(DiffLabel<'_>) -> Option<String> + 'static {
  let sizes = s
    .source_of(w)
    .map(|(_, v)| (v.old.as_ref().map(Vec::len), v.new.as_ref().map(Vec::len)));
  let binary = match sizes {
    Some((Some(a), Some(b))) => format!("Binary file · {} → {}", human_size(a), human_size(b)),
    Some((None, Some(b))) => format!("Binary file added · {}", human_size(b)),
    Some((Some(a), None)) => format!("Binary file deleted · {}", human_size(a)),
    _ => "Binary file".to_string()
  };
  move |l| match l {
    DiffLabel::BinaryFile => Some(binary.clone()),
    DiffLabel::UnmodifiedLines(1) => Some("1 unchanged line".into()),
    DiffLabel::UnmodifiedLines(n) => Some(format!("{n} unchanged lines")),
    _ => None
  }
}

/// Where each run of changed lines in `d` starts: its first added line, or its
/// first removed line when it only removes.
pub(crate) fn change_starts(d: &FileDiff) -> Vec<LineRef> {
  let mut out = Vec::new();
  for h in &d.hunks {
    let mut run: Option<LineRef> = None;
    let mut first_add = None;
    for l in &h.lines {
      if l.kind == LineKind::Context {
        if let Some(start) = first_add.or(run) {
          out.push(start);
        }
        run = None;
        first_add = None;
        continue;
      }
      if run.is_none() {
        run = l
          .old
          .map(|n| LineRef::new(DiffSide::Old, n))
          .or(l.new.map(|n| LineRef::new(DiffSide::New, n)));
      }
      if first_add.is_none() && l.kind == LineKind::Added {
        first_add = l.new.map(|n| LineRef::new(DiffSide::New, n));
      }
    }
    if let Some(start) = first_add.or(run) {
      out.push(start);
    }
  }
  out
}

impl State {
  /// The diffs' code face: the family and size from Appearance › Code.
  pub(crate) fn code_font(&self) -> rune::TextStyle {
    let a = &self.settings.appearance;
    let name = a.code_font.trim();
    let family = if name.is_empty() {
      style::MONO.family
    } else {
      family_named(name)
    };
    rune::TextStyle {
      size: a.code_size,
      line_height: (a.code_size * 1.565).round(),
      family,
      ..style::MONO
    }
  }

  pub(crate) fn diff_options(&self) -> DiffOptions {
    DiffOptions::new()
      .context(self.settings.diff.context)
      .ignore_edge_whitespace(self.settings.diff.ignore_whitespace)
  }

  /// Builds the diff again from the file versions it was read from, with the
  /// current options.
  pub(crate) fn rebuild_diff(&mut self) {
    let opts = self.diff_options();
    for w in [Which::Commit, Which::File] {
      let files: Vec<_> = self
        .source_of(w)
        .map(|(c, v)| crate::lines::file_diff(c, v, opts))
        .into_iter()
        .collect();
      let wrap = self.settings.diff.wrap;
      let d = self.diff_of_mut(w);
      d.set_files(files);
      d.set_wrap(wrap);
    }
    self.diff_nav = None;
  }

  /// The diff the bar's controls and keys act on: the file history's while that
  /// tab shows, else the commit's (or the local change's).
  pub(crate) fn active_diff(&self) -> Which {
    if self.file_view.is_open() && self.file_view.tab == crate::file_view::FileTab::History {
      Which::File
    } else {
      Which::Commit
    }
  }

  pub(crate) fn diff_of(&self, w: Which) -> &DiffState {
    match w {
      Which::Commit => &self.diff,
      Which::File => &self.file_view.diff
    }
  }

  pub(crate) fn diff_of_mut(&mut self, w: Which) -> &mut DiffState {
    match w {
      Which::Commit => &mut self.diff,
      Which::File => &mut self.file_view.diff
    }
  }

  pub(crate) fn source_of(&self, w: Which) -> Option<&(FileChange, FileVersions)> {
    match w {
      Which::Commit => self.diff_source.as_ref(),
      Which::File => self.file_view.diff_source.as_ref()
    }
  }

  fn images_of(&self, w: Which) -> Option<&Images> {
    match w {
      Which::Commit => self.diff_images.as_ref(),
      Which::File => self.file_view.diff_images.as_ref()
    }
  }

  /// Starts decoding the two sides of an image file, when diff `w` is of one.
  pub(crate) fn load_diff_images(&mut self, w: Which) {
    let images = (|| {
      let (cache, (c, v)) = (self.images.as_ref()?, self.source_of(w)?);
      let svg = is_svg(&c.path) && !self.svg_as_text;
      if !is_image(&c.path) && !svg {
        return None;
      }
      let load = |b: &Option<Vec<u8>>| {
        b.as_ref()
          .filter(|b| !b.is_empty())
          .map(|b| cache.load(b.clone()))
      };
      Some((load(&v.old), load(&v.new)))
    })();
    match w {
      Which::Commit => self.diff_images = images,
      Which::File => self.file_view.diff_images = images
    }
    self.load_diff_sounds(w);
  }

  /// Shows SVG files as pictures or as text.
  pub(crate) fn toggle_svg_text(&mut self) {
    self.svg_as_text = !self.svg_as_text;
    self.load_diff_images(Which::Commit);
    self.load_diff_images(Which::File);
  }

  pub(crate) fn toggle_wrap(&mut self) {
    self.change_settings(|st| st.diff.wrap = !st.diff.wrap);
  }

  pub(crate) fn toggle_ignore_ws(&mut self) {
    self.change_settings(|st| st.diff.ignore_whitespace = !st.diff.ignore_whitespace);
  }

  pub(crate) fn set_context(&mut self, n: u32) {
    self.diff_context_menu = false;
    self.change_settings(|st| st.diff.context = n);
  }

  /// Scrolls to the next (`step` 1) or previous (-1) run of changes, wrapping
  /// round.
  pub(crate) fn jump_change(&mut self, step: i32, tx: &mut Tx) {
    let w = self.active_diff();
    let Some(d) = self.diff_of(w).files().first() else {
      return;
    };
    let starts = change_starts(d);
    if starts.is_empty() {
      return;
    }
    let n = starts.len() as i32;
    let at = match self.diff_nav {
      Some(i) => (i as i32 + step).rem_euclid(n),
      None if step > 0 => 0,
      None => n - 1
    } as usize;
    self.diff_nav = Some(at);
    self.diff_of_mut(w).scroll_to_line(0, starts[at], tx);
  }

  /// Copies the selected lines' code, without numbers or +/- markers.
  pub(crate) fn copy_selected_lines(&mut self, tx: &mut Tx) {
    if let Some(t) = self.diff_of(self.active_diff()).selected_text() {
      tx.copy(t);
    }
  }
}

/// Unified or split, as two icon toggles side by side; `set` applies the pick.
pub(crate) fn mode_toggle(split: bool, set: fn(&mut State, rune_kit::diff::DiffMode)) -> El {
  use rune_kit::diff::DiffMode;
  row()
    .key("diff-modes")
    .gap(2.0)
    .items_center()
    .child(
      toggle("diff-unified", &icons::UNIFIED, "Unified", !split)
        .on_press(move |s: &mut State| set(s, DiffMode::Unified))
    )
    .child(
      toggle("diff-split", &icons::SPLIT, "Side by side", split)
        .on_press(move |s: &mut State| set(s, DiffMode::Split))
    )
}

/// A square toggle in the diff bar, filled while `on`.
pub(crate) fn toggle(key: &str, icon: &'static rune::Icon, help: &str, on: bool) -> El {
  let mut b = row()
    .key(key.to_string())
    .size(24.0, 24.0)
    .center()
    .radius(4.0)
    .help(help.to_string())
    .hover(style::raised())
    .press(style::line())
    .paint_contained_self()
    .child(rune::icon(icon, style::ICON).color(if on { style::text() } else { style::dim() }));
  if on {
    b = b.fill(style::raised());
  }
  b
}

fn divider() -> El {
  el().w(1.0).h(14.0).mx(2.0).fill(style::line())
}

/// The bar's view controls: previous and next change, wrap, whitespace and
/// context.
pub(crate) fn controls(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
  let changes = s
    .diff_of(s.active_diff())
    .files()
    .first()
    .map_or(0, |d| change_starts(d).len());
  let mut r = row().key("diff-controls").gap(2.0).items_center();
  if changes > 0 {
    let at = match s.diff_nav {
      Some(i) => format!("{}/{changes}", i + 1),
      None if changes == 1 => "1 change".to_string(),
      None => format!("{changes} changes")
    };
    r = r
      .child(
        text(at)
          .key("diff-nav-count")
          .font(style::SMALL)
          .color(style::faint())
          .mr(4.0)
      )
      .child(
        toggle(
          "diff-prev",
          &icons::PREV_CHANGE,
          "Previous change (Shift+F7)",
          false
        )
        .on_press_tx(|s: &mut State, tx: &mut Tx| s.jump_change(-1, tx))
      )
      .child(
        toggle("diff-next", &icons::NEXT_CHANGE, "Next change (F7)", false)
          .on_press_tx(|s: &mut State, tx: &mut Tx| s.jump_change(1, tx))
      )
      .child(divider());
  }
  if s
    .source_of(s.active_diff())
    .is_some_and(|(c, _)| is_svg(&c.path))
  {
    r = r
      .child(
        toggle(
          "diff-svg",
          &icons::IMAGE,
          "Show SVG as a picture",
          !s.svg_as_text
        )
        .on_press(|s: &mut State| s.toggle_svg_text())
      )
      .child(divider());
  }
  let wrap = toggle(
    "diff-wrap",
    &icons::WRAP,
    "Wrap long lines",
    s.settings.diff.wrap
  )
  .on_press(|s: &mut State| s.toggle_wrap());
  let ws = toggle(
    "diff-ws",
    &icons::WHITESPACE,
    "Ignore whitespace at the start and end of lines",
    s.settings.diff.ignore_whitespace
  )
  .on_press(|s: &mut State| s.toggle_ignore_ws());
  let ctx_button = row()
    .key("diff-context")
    .h(24.0)
    .px(6.0)
    .gap(4.0)
    .center()
    .radius(4.0)
    .help("Unchanged lines around each change")
    .hover(style::raised())
    .paint_contained_self()
    .child(rune::icon(&icons::UNFOLD, style::ICON).color(style::dim()))
    .child(
      text(s.settings.diff.context.to_string())
        .font(style::MONO_SMALL)
        .color(style::dim())
    )
    .on_press(|s: &mut State| s.diff_context_menu = !s.diff_context_menu);
  let ctx_button = if s.diff_context_menu {
    ctx_button.fill(style::raised())
  } else {
    ctx_button
  };
  let mut pop = Popover::new("diff-context-popover")
    .trigger(ctx_button)
    .open(s.diff_context_menu)
    .width(200.0)
    .padding(0.0)
    .arrow(false)
    .surface_fill(style::surface())
    .on_close(|s: &mut State| s.diff_context_menu = false);
  if s.diff_context_menu {
    let mut list = col().w_full().padding(4.0);
    list = list.child(
      row()
        .h(style::ROW_H)
        .px(8.0)
        .items_center()
        .child(style::label("Context lines"))
    );
    for n in CONTEXTS {
      let on = s.settings.diff.context == n;
      let mark = if on {
        rune::icon(&rune_kit::glyphs::CHECK_SMALL, style::ICON).color(style::text())
      } else {
        el().w(style::ICON)
      };
      list = list.child(
        row()
          .key(format!("diff-context:{n}"))
          .w_full()
          .h(style::ROW_H + 2.0)
          .px(8.0)
          .gap(style::ICON_GAP)
          .radius(4.0)
          .items_center()
          .hover(style::raised())
          .child(mark)
          .child(text(format!("{n} lines")).font(style::BODY).color(if on {
            style::text()
          } else {
            style::dim()
          }))
          .on_press(move |s: &mut State| s.set_context(n))
      );
    }
    pop = pop.child(list);
  }
  r.child(wrap).child(ws).child(pop.build(k, layer))
}

/// The actions on the diffed file's header: stage, unstage or discard it from
/// Local Changes; blame or history; copy its path; open it.
pub(crate) fn header_actions(s: &State, w: Which, path: &str) -> El {
  let mut r = row().key("file-header-actions").gap(2.0).items_center();
  if w == Which::Commit &&
    !s.file_view.is_open() &&
    s.page == crate::Page::Changes &&
    let Some((side, _)) = &s.selected_change
  {
    let side = *side;
    let (p1, p2) = (path.to_string(), path.to_string());
    r = match side {
      gitux_git::Side::Unstaged => r
        .child(
          toggle("header-stage", &icons::STAGE, "Stage file", false)
            .on_press(move |s: &mut State| s.toggle_stage(side, &p1))
        )
        .child(
          toggle("header-discard", &icons::DISCARD, "Discard changes…", false)
            .on_press(move |s: &mut State| s.ask_discard(Some(&p2)))
        ),
      gitux_git::Side::Staged => r.child(
        toggle("header-unstage", &icons::UNSTAGE, "Unstage file", false)
          .on_press(move |s: &mut State| s.toggle_stage(side, &p1))
      )
    };
    r = r.child(divider());
  }
  let (b, h, c, o) = (
    path.to_string(),
    path.to_string(),
    path.to_string(),
    path.to_string()
  );
  r.child(
    toggle("header-blame", &icons::BLAME, "Blame", false)
      .on_press(move |s: &mut State| s.open_file_view(&b, crate::file_view::FileTab::Blame))
  )
  .child(
    toggle("header-history", &icons::HISTORY, "File history", false)
      .on_press(move |s: &mut State| s.open_file_view(&h, crate::file_view::FileTab::History))
  )
  .child(
    toggle("header-copy-path", &icons::COPY, "Copy path", false)
      .on_press_tx(move |_: &mut State, tx: &mut Tx| tx.copy(c.clone()))
  )
  .child(
    toggle("header-open", &icons::OPEN, "Open in default app", false)
      .on_press(move |s: &mut State| s.open_in_app(&o))
  )
}

/// A diff's file band: a chevron that folds the file, its path, the header
/// actions and its line counts. The same for the commit's diff and the file
/// history's.
pub(crate) fn file_header(s: &State, w: Which, i: usize, collapsed: bool) -> El {
  let Some(f) = s.diff_of(w).files().get(i) else {
    return el();
  };
  let path = f
    .new_path
    .as_deref()
    .or(f.old_path.as_deref())
    .unwrap_or_default();
  let actions = header_actions(s, w, path);
  let path = match (&f.old_path, &f.new_path) {
    (Some(a), Some(b)) if a != b => format!("{a} → {b}"),
    _ => path.to_owned()
  };
  let (mut adds, mut dels) = (0, 0);
  for l in f.hunks.iter().flat_map(|h| &h.lines) {
    match l.kind {
      LineKind::Added => adds += 1,
      LineKind::Removed => dels += 1,
      _ => {}
    }
  }
  let count = |n: String| if f.binary { String::new() } else { n };
  let chevron = if collapsed {
    &rune_kit::glyphs::CHEVRON_RIGHT
  } else {
    &rune_kit::glyphs::CHEVRON_DOWN
  };
  row()
    .key("file-header")
    .w_full()
    .h(style::STRIP_H)
    .pl(style::GUTTER)
    .pr(style::GUTTER)
    .gap(style::ICON_GAP)
    .center_y()
    .fill(style::panel())
    .border_sides([0.0, 0.0, 1.0, 0.0], style::line())
    .child(
      rune::icon(chevron, 12.0)
        .color(style::faint())
        .w(style::ICON)
    )
    .child(
      text(path)
        .font(style::STRONG)
        .color(style::text())
        .truncate_head()
        .min_w(0.0)
        .shrink()
    )
    .child(el().grow(1.0))
    .child(actions)
    .child(
      text(count(format!("+{adds}")))
        .font(style::MONO_SMALL)
        .color(oklch(0.72, 0.16, 150.0))
    )
    .child(
      text(count(format!("−{dels}")))
        .font(style::MONO_SMALL)
        .color(oklch(0.66, 0.19, 25.0))
    )
    .on_press(move |s: &mut State| s.diff_of_mut(w).set_collapsed(i, !collapsed))
}

/// The diff view for diff `w`, with the app's colours, fold rows, labels and
/// file band; or the image card when it is of an image.
pub(crate) fn view(s: &State, k: &Kit, w: Which) -> El {
  let v = diff_view(s, k, w);
  // Keyed by what it shows, so another file's diff starts fresh: its scroll
  // position and measured row heights don't carry over, which drew the new file
  // at the old one's row heights for a frame and then jumped.
  // The same file rereading (an edit on disk, a refresh) keeps its key and so
  // its place.
  let id = s.source_of(w).map_or(0, |(c, _)| {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (&c.path, &c.from).hash(&mut h);
    // How it draws, too: rows are memoised, so a new look starts fresh.
    let a = &s.settings.appearance;
    (
      s.settings.diff.word_diff,
      s.settings.diff.show_whitespace,
      &a.code_font,
      a.code_size.to_bits()
    )
      .hash(&mut h);
    match w {
      Which::Commit => {
        s.selected_change
          .as_ref()
          .map(|(side, _)| *side as u8)
          .hash(&mut h);
        if let Some(Ok(d)) = &s.detail {
          d.id.hash(&mut h);
        }
      }
      Which::File => s.file_view.selected.hash(&mut h)
    }
    h.finish()
  });
  col()
    .key(format!("diff-of:{id:x}"))
    .grow(1.0)
    .min_h(0.0)
    .w_full()
    .child(v)
}

fn diff_view(s: &State, k: &Kit, w: Which) -> El {
  if let Some(card) = image_card(s, w) {
    return card;
  }
  if let Some(card) = crate::media::sound_card(s, w) {
    return card;
  }
  let v = match w {
    Which::Commit => {
      rune_kit::diff::DiffView::new(|s: &State| &s.diff, |s: &mut State| &mut s.diff)
        .file_header(|s: &State, i, c| file_header(s, Which::Commit, i, c))
    }
    Which::File => rune_kit::diff::DiffView::new(
      |s: &State| &s.file_view.diff,
      |s: &mut State| &mut s.file_view.diff
    )
    .file_header(|s: &State, i, c| file_header(s, Which::File, i, c))
  };
  let v = if s.settings.diff.show_whitespace {
    let ink = style::faint().alpha(0.30);
    v.text_highlights(move |s: &State, file, at| {
      let line = s.diff_of(w).line_text(file, at).unwrap_or_default();
      whitespace_marks(line)
        .into_iter()
        .map(|r| rune::TextHighlight::new(r, ink))
        .collect()
    })
  } else {
    v
  };
  v.code_font(s.code_font())
    .header_height(style::STRIP_H)
    .look(look(k, s.settings.diff.word_diff))
    .fold_row(FOLD)
    .labels(labels(s, w))
    .scroll_bar_styled(style::scroll_bar_style())
    .build(s, k)
}

/// The two sides of an image, side by side, each with its pixel size and file
/// size; `None` until the diff is of an image whose sides have started
/// decoding.
pub(crate) fn image_card(s: &State, w: Which) -> Option<El> {
  let (old, new) = s.images_of(w)?;
  let (_, v) = s.source_of(w)?;
  let side = |label: &str, img: &Option<rune::image::Image>, bytes: &Option<Vec<u8>>| -> El {
    let mut info = label.to_string();
    let body = match img {
      Some(img) => {
        if let Some([w, h]) = img.size() {
          info.push_str(&format!(" · {w}×{h}"));
        }
        if let Some(b) = bytes {
          info.push_str(&format!(" · {}", human_size(b.len())));
        }
        if img.error().is_some() {
          col().grow(1.0).w_full().center().child(
            text("Can't read this image")
              .font(style::BODY)
              .color(style::faint())
          )
        } else {
          el()
            .grow(1.0)
            .w_full()
            .min_h(0.0)
            .pixels_fit(img.pixels(), rune::SurfaceFit::Fit)
        }
      }
      None => col()
        .grow(1.0)
        .w_full()
        .center()
        .child(text("None").font(style::BODY).color(style::faint()))
    };
    col()
      .key(format!("image-side:{label}"))
      .grow(1.0)
      .w(0.0)
      .min_w(0.0)
      .self_stretch()
      .gap(8.0)
      .child(text(info).font(style::SMALL).color(style::dim()))
      .child(
        col()
          .w_full()
          .grow(1.0)
          .min_h(120.0)
          .padding(8.0)
          .radius(style::CONTROL_R)
          .fill(style::field())
          .child(body)
      )
  };
  Some(
    row()
      .key("image-diff")
      .w_full()
      .grow(1.0)
      .min_h(0.0)
      .padding(16.0)
      .gap(16.0)
      .child(side("Before", old, &v.old))
      .child(side("After", new, &v.new))
  )
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn change_starts_pick_each_run_and_prefer_its_added_line() {
    let old = "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\n";
    let new = "a\nB\nc\nd\ne\nf\ng\nh\ni\nj\nk\n";
    let d = FileDiff::from_texts("x", old, new);
    let starts = change_starts(&d);
    assert_eq!(
      starts,
      [
        LineRef::new(DiffSide::New, 2),
        LineRef::new(DiffSide::New, 11)
      ]
    );
    let only_removed = FileDiff::from_texts("x", "a\nb\nc\n", "a\nc\n");
    assert_eq!(
      change_starts(&only_removed),
      [LineRef::new(DiffSide::Old, 2)]
    );
  }

  #[test]
  fn sizes_read_as_people_say_them() {
    assert_eq!(human_size(812), "812 B");
    assert_eq!(human_size(14_540), "14.2 KB");
    assert_eq!(human_size(3_250_000), "3.1 MB");
    assert!(is_image("assets/Logo.PNG") && !is_image("logo.svg") && !is_image("Makefile"));
  }
}
