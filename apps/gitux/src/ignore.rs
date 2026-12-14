//! Manage Git Ignore: a dialog that turns a file or folder into an ignore
//! pattern. It offers the usual patterns for the path (just it, its extension,
//! its folder, its name anywhere), lets the pattern be edited, shows which
//! files it would hide, and adds it to `.gitignore` or to this clone's
//! `.git/info/exclude`. The patterns already in the picked file are listed
//! below, to preview or remove.

use rune::{El, TextEdit, col, el, row, text, text_input};
use rune_kit::Kit;

use crate::modal::{Modal, Tone, button, disabled, field};
use crate::{State, style};

/// How many matching files the preview lists.
const PREVIEW: usize = 200;

/// A pattern previewed, and what it hides and matches.
type Preview = crate::git_requests::ViewRead<String, (Vec<String>, Vec<String>)>;

#[derive(Default)]
pub(crate) struct IgnoreDialog {
  /// The patterns offered, each with what it means.
  pub options: Vec<(String, String)>,
  /// The offered pattern picked; `None` once the pattern is edited by hand.
  pub choice: Option<usize>,
  pub pattern: TextEdit,
  /// Add to `.git/info/exclude` rather than `.gitignore`.
  pub local: bool,
  /// The pattern last previewed, with the untracked files it hides and the
  /// tracked ones it matches: read again only when the pattern changes.
  pub preview: std::cell::RefCell<Preview>,
  /// The patterns already in `.gitignore` and in `info/exclude`.
  pub entries: [Vec<String>; 2]
}

impl IgnoreDialog {
  /// The patterns already in the file the pattern would go to.
  pub(crate) fn current(&self) -> &[String] {
    &self.entries[usize::from(self.local)]
  }
}

/// The patterns worth offering for `path` (a folder when `dir`), most specific
/// first.
pub(crate) fn options(path: &str, dir: bool) -> Vec<(String, String)> {
  let path = path.trim_matches('/');
  let mut out = Vec::new();
  if path.is_empty() {
    return out;
  }
  let (parent, name) = match path.rsplit_once('/') {
    Some((p, n)) => (Some(p), n),
    None => (None, path)
  };
  if dir {
    out.push((format!("/{path}/"), "This folder".into()));
    out.push((format!("{name}/"), format!("Every folder named {name}")));
  } else {
    out.push((format!("/{path}"), "Only this file".into()));
    if let Some((_, ext)) = name.rsplit_once('.').filter(|(stem, _)| !stem.is_empty()) {
      out.push((format!("*.{ext}"), format!("Every .{ext} file")));
    }
    out.push((name.to_string(), format!("Every file named {name}")));
  }
  // Each folder above it, nearest first.
  let mut at = parent;
  while let Some(p) = at {
    out.push((format!("/{p}/"), format!("Everything in {p}/")));
    at = p.rsplit_once('/').map(|(up, _)| up);
  }
  out
}

impl State {
  /// Opens Manage Git Ignore for `path` (a folder when `dir`), or with an empty
  /// pattern.
  pub(crate) fn open_ignore(&mut self, path: Option<(&str, bool)>) {
    self.file_view.menu = None;
    self.actions_menu = false;
    let options = path.map(|(p, d)| options(p, d)).unwrap_or_default();
    let mut pattern = TextEdit::default();
    pattern.focused = true;
    if let Some((p, _)) = options.first() {
      pattern.replace_text(p.clone());
    }
    let choice = (!options.is_empty()).then_some(0);
    self.ignore = Some(IgnoreDialog {
      options,
      choice,
      pattern,
      local: false,
      preview: Default::default(),
      entries: Default::default()
    });
    self.read_ignore_entries();
  }

  /// Reads the patterns already in `.gitignore` and `info/exclude`.
  fn read_ignore_entries(&mut self) {
    self.request_git(
      Some(crate::git_requests::ReadKind::IgnoreEntries),
      |repo| Ok([false, true].map(|local| repo.ignore_entries(local).unwrap_or_default())),
      |s, result| {
        if let (Some(d), Ok(entries)) = (&mut s.ignore, result) {
          d.entries = entries;
        }
      }
    );
  }

  /// Puts an existing pattern in the field, to see what it hides.
  pub(crate) fn show_ignore_entry(&mut self, pattern: &str) {
    if let Some(d) = &mut self.ignore {
      d.pattern.replace_text(pattern.to_string());
      d.choice = None;
    }
  }

  /// Takes `pattern` out of the file the dialog points at.
  pub(crate) fn remove_ignore_entry(&mut self, pattern: &str) {
    let Some(local) = self.ignore.as_ref().map(|d| d.local) else {
      return;
    };
    let pattern = pattern.to_string();
    self.run(move |r| r.remove_ignore(&pattern, local));
    self.read_ignore_entries();
    // What the field previews may have changed too.
    if let Some(d) = &self.ignore {
      *d.preview.borrow_mut() = Preview::default();
    }
  }

  pub(crate) fn pick_ignore(&mut self, i: usize) {
    let Some(d) = &mut self.ignore else { return };
    let Some((p, _)) = d.options.get(i) else {
      return;
    };
    let p = p.clone();
    d.pattern.replace_text(p);
    d.choice = Some(i);
  }

  /// Adds the pattern and closes the dialog.
  pub(crate) fn apply_ignore(&mut self) {
    let Some(d) = &self.ignore else { return };
    let (pattern, local) = (d.pattern.text.trim().to_string(), d.local);
    if pattern.is_empty() {
      return;
    }
    let draft = pattern.clone();
    self.run_then(
      move |r| r.add_ignore(&pattern, local),
      move |s, ok| {
        if ok &&
          s.ignore
            .as_ref()
            .is_some_and(|d| d.local == local && d.pattern.text.trim() == draft)
        {
          s.ignore = None;
        }
      }
    );
  }
}

pub(crate) fn poll(s: &State) -> bool {
  s.ignore
    .as_ref()
    .is_some_and(|d| d.preview.borrow_mut().poll())
}

/// A round mark for a one-of-many choice.
fn radio(on: bool) -> El {
  let ring = el()
    .size(14.0, 14.0)
    .radius(7.0)
    .border(1.0, if on { style::text() } else { style::faint() })
    .center();
  if on {
    ring.child(el().size(6.0, 6.0).radius(3.0).fill(style::text()))
  } else {
    ring
  }
}

pub(crate) fn view(s: &State, k: &Kit, layer: &mut Vec<El>) {
  let Some(d) = &s.ignore else { return };
  let mut choices = col().key("ignore-options").w_full().gap(2.0);
  for (i, (pattern, meaning)) in d.options.iter().enumerate() {
    let on = d.choice == Some(i);
    let mut r = row()
      .key(format!("ignore-option:{i}"))
      .w_full()
      .h(28.0)
      .px(8.0)
      .gap(10.0)
      .radius(5.0)
      .items_center()
      .hover(style::raised())
      .on_press(move |s: &mut State| s.pick_ignore(i))
      .child(radio(on))
      .child(
        text(meaning.clone())
          .font(style::BODY)
          .color(if on { style::text() } else { style::dim() })
          .truncate()
          .shrink()
          .min_w(0.0)
      )
      .child(el().grow(1.0))
      .child(
        text(pattern.clone())
          .font(style::MONO_SMALL)
          .color(style::faint())
          .truncate()
          .shrink()
          .min_w(0.0)
      );
    if on {
      r = r.fill(style::raised());
    }
    choices = choices.child(r);
  }
  let input = text_input(&d.pattern, style::MONO)
    .key("ignore-pattern")
    .label("Pattern")
    .placeholder("*.log, build/, /secrets.env", style::faint())
    .color(style::text())
    .on_edit(|s: &mut State| {
      // Editing by hand leaves the offered patterns; the preview follows the
      // new text.
      let d = s.ignore.get_or_insert_with(IgnoreDialog::default);
      d.choice = None;
      &mut d.pattern
    })
    .on_submit(|s: &mut State, _| s.apply_ignore());

  // Where it goes: the shared .gitignore, or this clone's exclude file.
  let target = |key: &str, label: &str, hint: &str, local: bool| {
    let on = d.local == local;
    let mut r = row()
      .key(key.to_string())
      .grow(1.0)
      .w(0.0)
      .h(44.0)
      .px(10.0)
      .gap(10.0)
      .radius(5.0)
      .border(1.0, if on { style::dim() } else { style::edge() })
      .items_center()
      .hover(style::raised())
      .on_press(move |s: &mut State| {
        if let Some(d) = &mut s.ignore {
          d.local = local;
        }
      })
      .child(radio(on))
      .child(
        col()
          .gap(2.0)
          .min_w(0.0)
          .child(
            text(label.to_string())
              .font(style::MONO_SMALL)
              .color(style::text())
          )
          .child(
            text(hint.to_string())
              .font(style::SMALL)
              .color(style::faint())
              .truncate()
          )
      );
    if on {
      r = r.fill(style::raised());
    }
    r
  };
  let targets = row()
    .w_full()
    .gap(8.0)
    .child(target(
      "ignore-target:gitignore",
      ".gitignore",
      "Shared with the repository",
      false
    ))
    .child(target(
      "ignore-target:exclude",
      ".git/info/exclude",
      "Only in this clone",
      true
    ));

  // What the picked file already ignores.
  let file = if d.local {
    ".git/info/exclude"
  } else {
    ".gitignore"
  };
  let current = d.current();
  let heading = match current.len() {
    0 => format!("Nothing in {file} yet"),
    1 => format!("1 pattern in {file}"),
    n => format!("{n} patterns in {file}")
  };
  let mut rows = col().key("ignore-entries-list").w_full().py(4.0);
  for (i, p) in current.iter().enumerate() {
    let (show, drop) = (p.clone(), p.clone());
    let editing = d.pattern.text.trim() == p.as_str();
    let mut r = row()
      .key(format!("ignore-entry:{i}"))
      .w_full()
      .h(28.0)
      .pl(10.0)
      // Clear of the scroll bar drawn over the list's right edge.
      .pr(14.0)
      .gap(8.0)
      .items_center()
      .hover(style::raised())
      .help("Preview what it hides")
      .on_press(move |s: &mut State| s.show_ignore_entry(&show))
      .child(
        text(p.clone())
          .font(style::MONO_SMALL)
          .color(if editing { style::text() } else { style::dim() })
          .truncate()
          .shrink()
          .min_w(0.0)
          .grow(1.0)
      )
      .child(
        row()
          .key(format!("ignore-remove:{i}"))
          .w(24.0)
          .h(24.0)
          .justify_center()
          .items_center()
          .radius(4.0)
          .hover(style::menu_hover())
          .help(format!("Remove from {file}"))
          .on_press(move |s: &mut State| s.remove_ignore_entry(&drop))
          .child(rune::icon(&crate::icons::TRASH, 14.0).color(style::dim()))
      );
    if editing {
      r = r.fill(style::raised());
    }
    rows = rows.child(r);
  }
  let existing = col()
    .w_full()
    .gap(6.0)
    .child(style::label(&heading))
    .child(style::scrolls(
      col()
        .key("ignore-entries")
        .w_full()
        .h((current.len().max(1) as f32 * 28.0 + 8.0).min(126.0))
        .radius(5.0)
        .fill(style::bg())
        .border(1.0, style::edge())
        .scroll(rune::ScrollSpec { stick_bottom: false })
        .child(rows)
    ));

  let pattern = d.pattern.text.clone();
  let (hidden, tracked) = d
    .preview
    .borrow_mut()
    .get(s, pattern.clone(), move |r| {
      r.ignore_preview(&pattern, PREVIEW)
    })
    .and_then(|result| result.as_ref().ok())
    .cloned()
    .unwrap_or_default();
  let (hidden, tracked) = (&hidden, &tracked);
  let count = |n: usize| {
    if n >= PREVIEW {
      format!("{n}+")
    } else {
      n.to_string()
    }
  };
  let summary = match (hidden.len(), tracked.len()) {
    (0, 0) => "Matches nothing in the working tree yet".to_string(),
    (h, 0) => format!(
      "Hides {} untracked {}",
      count(h),
      if h == 1 { "path" } else { "paths" }
    ),
    (h, t) => format!("Hides {} untracked, matches {} tracked", count(h), count(t))
  };
  let mut list = col().key("ignore-preview-list").w_full().py(4.0);
  for p in hidden {
    list = list.child(
      row().w_full().h(22.0).px(10.0).items_center().child(
        text(p.clone())
          .font(style::MONO_SMALL)
          .color(style::dim())
          .truncate()
      )
    );
  }
  for p in tracked {
    list = list.child(
      row()
        .w_full()
        .h(22.0)
        .px(10.0)
        .gap(8.0)
        .items_center()
        .child(
          text(p.clone())
            .font(style::MONO_SMALL)
            .color(style::dim())
            .truncate()
            .shrink()
            .min_w(0.0)
        )
        .child(el().grow(1.0))
        .child(text("tracked").font(style::SMALL).color(style::faint()))
    );
  }
  let preview = col()
    .w_full()
    .gap(6.0)
    .child(style::label(&summary))
    .child(style::scrolls(
      col()
        .key("ignore-preview")
        .w_full()
        .h(132.0)
        .radius(5.0)
        .fill(style::bg())
        .border(1.0, style::edge())
        .scroll(rune::ScrollSpec { stick_bottom: false })
        .child(list)
    ));
  let note = (!tracked.is_empty()).then(|| {
    text("Tracked files stay tracked until they're removed from the index.")
      .font(style::SMALL)
      .color(style::faint())
  });

  let mut m = Modal::new("ignore", "Manage Git Ignore", &crate::icons::IGNORE, |s| {
    s.ignore = None
  })
  .width(520.0);
  if !d.options.is_empty() {
    m = m.child(choices);
  }
  m = m
    .child(field("Pattern", input))
    .child(targets)
    .child(existing)
    .child(preview);
  if let Some(n) = note {
    m = m.child(n);
  }
  let ready = !d.pattern.text.trim().is_empty();
  let add_label = if d.local {
    "Add to Exclude"
  } else {
    "Add to .gitignore"
  };
  m.action(
    button("ignore-cancel", "Cancel", Tone::Plain).on_press(|s: &mut State| s.ignore = None)
  )
  .action(if ready {
    button("ignore-add", add_label, Tone::Primary).on_press(|s: &mut State| s.apply_ignore())
  } else {
    disabled("ignore-add", add_label, Tone::Primary)
  })
  .build(k, layer);
}

/// A Local Changes folder row with its right-click menu: stage or unstage
/// everything in it, or ignore it.
/// `item` is the row with its right click already bound
/// (`file_view::menu_trigger`), or an empty stand-in when a virtual list builds
/// the row.
pub(crate) fn folder_menu(
  s: &State, item: El, key: &str, path: &str, side: gitux_git::Side, k: &Kit, layer: &mut Vec<El>
) -> El {
  use rune_kit::MenuItem;

  use crate::style::MenuGlyph;
  let point = s
    .file_view
    .menu
    .as_ref()
    .filter(|(r, ..)| r == key)
    .map(|(_, _, at)| *at);
  if point.is_none() {
    return item;
  }
  let (a, b) = (path.to_owned(), path.to_owned());
  let (label, icon) = match side {
    gitux_git::Side::Unstaged => ("Stage Folder", &crate::icons::STAGE),
    gitux_git::Side::Staged => ("Unstage Folder", &crate::icons::UNSTAGE)
  };
  let mut menu = rune_kit::context_menu(format!("folder-menu:{key}"), item, point).item(
    MenuItem::new(label)
      .key("menu:stage-folder")
      .glyph(icon)
      .on_select(move |s: &mut State| {
        s.file_view.menu = None;
        s.stage_under(side, &a);
      })
  );
  if side == gitux_git::Side::Unstaged {
    menu = menu.separator().item(
      MenuItem::new("Ignore Folder…")
        .key("menu:ignore")
        .glyph(&crate::icons::IGNORE)
        .on_select(move |s: &mut State| s.open_ignore(Some((&b, true))))
    );
  }
  menu
    .on_close(|s: &mut State| s.file_view.menu = None)
    .build(k, layer)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn offered_patterns_go_from_the_path_outward() {
    let files: Vec<_> = options("src/app/main.rs", false)
      .into_iter()
      .map(|(p, _)| p)
      .collect();
    assert_eq!(
      files,
      ["/src/app/main.rs", "*.rs", "main.rs", "/src/app/", "/src/"]
    );
    let dirs: Vec<_> = options("build/out", true)
      .into_iter()
      .map(|(p, _)| p)
      .collect();
    assert_eq!(dirs, ["/build/out/", "out/", "/build/"]);
    let dotfile: Vec<_> = options(".env", false).into_iter().map(|(p, _)| p).collect();
    assert_eq!(
      dotfile,
      ["/.env", ".env"],
      "a dotfile has no extension to offer"
    );
  }
}
