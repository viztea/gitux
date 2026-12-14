//! The commit panel's File Tree: every file in the commit's tree, folded by
//! folder, and the picked file's contents as they were in that commit.

use std::cell::RefCell;
use std::rc::Rc;

use rune::{El, ScrollSpec, col, el, row, text};
use rune_kit::Kit;

use crate::State;
use crate::filetree::{Row, STEP};
use crate::style::{self, GUTTER, ICON_GAP, ROW_H};

/// The fold scope of the tree's folders. Unlike the other trees, a folder here
/// starts shut: a fold key in `State::folded` marks it open.
const SCOPE: &str = "tree";

/// What the tab last read, kept until the commit or the picked file changes.
#[derive(Default)]
pub(crate) struct TreeCache {
  /// The commit, its files, and its rows under the folders open when they were
  /// laid out.
  paths: Option<(String, Rc<Vec<String>>)>,
  rows: Option<(u64, Rc<Vec<Row>>)>,
  /// The commit and file read, and its lines (or why there are none to show).
  file: Option<((String, String), Lines)>
}

pub(crate) type Cache = RefCell<TreeCache>;

/// A file's lines, or why it has none to show.
type Lines = Rc<Result<Vec<String>, String>>;

/// The largest file shown; past it the tab says how big it is instead.
const MAX_BYTES: usize = 4 << 20;

fn paths(s: &State, id: &str) -> Rc<Vec<String>> {
  let mut c = s.tree_cache.borrow_mut();
  if let Some((at, p)) = &c.paths &&
    at == id
  {
    return p.clone();
  }
  if s.repository_job_running() {
    return Rc::new(Vec::new());
  }
  let p = Rc::new(
    s.repo
      .as_ref()
      .and_then(|r| r.tree_paths(id).ok())
      .unwrap_or_default()
  );
  c.paths = Some((id.to_string(), p.clone()));
  c.rows = None;
  p
}

fn rows(s: &State, id: &str) -> Rc<Vec<Row>> {
  use std::hash::{Hash, Hasher};
  let paths = paths(s, id);
  let prefix = crate::filetree::fold_key(SCOPE, "");
  let mut open: Vec<&String> = s.folded.iter().filter(|f| f.starts_with(&prefix)).collect();
  open.sort();
  let mut h = std::collections::hash_map::DefaultHasher::new();
  (id, &open).hash(&mut h);
  let print = h.finish();
  let mut c = s.tree_cache.borrow_mut();
  if let Some((p, r)) = &c.rows &&
    *p == print
  {
    return r.clone();
  }
  let r = Rc::new(crate::filetree::rows(
    paths.iter().map(String::as_str),
    |p| !s.folded.contains(&crate::filetree::fold_key(SCOPE, p))
  ));
  c.rows = Some((print, r.clone()));
  r
}

fn contents(s: &State, id: &str, path: &str) -> Lines {
  let key = (id.to_string(), path.to_string());
  let mut c = s.tree_cache.borrow_mut();
  if let Some((k, f)) = &c.file &&
    *k == key
  {
    return f.clone();
  }
  if s.repository_job_running() {
    return Rc::new(Err("Waiting for Git…".into()));
  }
  let read = match s.repo.as_ref().map(|r| r.file_at(id, path)) {
    None => Err("No repository".to_string()),
    Some(Err(e)) => Err(e.to_string()),
    Some(Ok(b)) if b.len() > MAX_BYTES => Err(format!(
      "{} is too large to show",
      crate::diff_tools::human_size(b.len())
    )),
    Some(Ok(b)) if b[..b.len().min(8000)].contains(&0) => Err(format!(
      "Binary file, {}",
      crate::diff_tools::human_size(b.len())
    )),
    Some(Ok(b)) => Ok(
      String::from_utf8_lossy(&b)
        .lines()
        .map(|l| l.replace('\t', "    "))
        .collect()
    )
  };
  let f = Rc::new(read);
  c.file = Some((key, f.clone()));
  f
}

fn file_row(s: &State, path: &str, depth: usize) -> El {
  let name = path.rsplit_once('/').map_or(path, |(_, n)| n).to_string();
  let picked = s.tree_pick.as_deref() == Some(path);
  let p = path.to_string();
  let r = row()
    .w_full()
    .h(ROW_H)
    .gap(ICON_GAP)
    .pl(GUTTER + depth as f32 * STEP + 16.0)
    .pr(GUTTER)
    .items_center()
    .on_press(move |s: &mut State| s.tree_pick = Some(p.clone()))
    .child(style::glyph(&rune_kit::glyphs::FILE, style::faint()))
    .child(
      text(name)
        .font(style::BODY)
        .color(style::text())
        .truncate()
        .min_w(0.0)
    );
  if picked {
    style::selected(r)
  } else {
    r.hover(style::raised())
  }
}

/// The tab's body: the tree on the left, the picked file on the right.
pub(crate) fn view(s: &State, id: &str, k: &Kit, layer: &mut Vec<El>) -> El {
  let _ = (k, layer);
  let rows = rows(s, id);
  let count = paths(s, id).len();
  let keyed = rows.clone();
  let list = col()
    .key("tree-rows")
    .w_full()
    .growth(rune::GrowthSpec::default())
    .virtual_rows(
      rows.len(),
      ROW_H,
      move |s: &State, i| {
        std::borrow::Cow::Owned(match &keyed[i] {
          Row::Folder { path, .. } => format!("folder-row:{SCOPE}:{path}"),
          Row::File { index, .. } => match s
            .tree_cache
            .borrow()
            .paths
            .as_ref()
            .and_then(|(_, p)| p.get(*index))
          {
            Some(p) => format!("tree-file:{p}"),
            None => format!("tree-file:#{index}")
          }
        })
      },
      move |s: &State, i| match &rows[i] {
        Row::Folder { path, name, depth, files } => {
          crate::filetree::folder_row(s, SCOPE, path, name, *depth, *files, None)
        }
        Row::File { index, depth } => match s
          .tree_cache
          .borrow()
          .paths
          .as_ref()
          .and_then(|(_, p)| p.get(*index).cloned())
        {
          Some(p) => file_row(s, &p, *depth),
          None => el()
        }
      }
    );
  let header = row()
    .w_full()
    .h(style::STRIP_H)
    .pl(GUTTER)
    .pr(GUTTER)
    .gap(ICON_GAP)
    .items_center()
    .fill(style::panel())
    .child(style::label("Files"))
    .child(style::count(count));
  let left = col()
    .w(s.widths.get(crate::layout::Pane::Files))
    .self_stretch()
    .min_h(0.0)
    .child(header)
    .child(style::hline())
    .child(style::scrolls(
      col()
        .key("tree-scroll")
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .py(2.0)
        .scroll(ScrollSpec { stick_bottom: false })
        .child(list)
    ));
  row()
    .key("commit-tree")
    .w_full()
    .grow(1.0)
    .min_h(0.0)
    .child(style::island(left))
    .child(crate::layout::grip(crate::layout::Pane::Files))
    .child(style::island(file(s, id).self_stretch()))
}

/// The picked file's lines, numbered.
fn file(s: &State, id: &str) -> El {
  let pane = col().key("tree-file").grow(1.0).min_w(0.0).min_h(0.0);
  let Some(path) = &s.tree_pick else {
    return pane.center().child(
      text("Select a file to see it as it was in this commit")
        .font(style::BODY)
        .color(style::faint())
    );
  };
  let (dir, name) = match path.rsplit_once('/') {
    Some((d, n)) => (format!("{d}/"), n.to_string()),
    None => (String::new(), path.clone())
  };
  let header = row()
    .w_full()
    .h(style::STRIP_H)
    .pl(GUTTER)
    .pr(GUTTER)
    .items_center()
    .fill(style::panel())
    .child(
      text(dir)
        .font(style::BODY)
        .color(style::faint())
        .truncate_head()
        .min_w(0.0)
        .shrink()
    )
    .child(text(name).font(style::BODY).color(style::text()));
  let body = match &*contents(s, id, path) {
    Err(why) => col()
      .grow(1.0)
      .w_full()
      .center()
      .child(text(why.clone()).font(style::BODY).color(style::faint())),
    Ok(lines) => {
      let digits = lines.len().max(1).to_string().len() as f32;
      let gutter = digits * 7.5 + 16.0;
      let lines = Rc::new(lines.clone());
      let n = lines.len();
      style::scrolls(
        col()
          .key("tree-file-scroll")
          .grow(1.0)
          .min_h(0.0)
          .w_full()
          .py(4.0)
          .scroll(ScrollSpec { stick_bottom: false })
          .child(
            col()
              .key("tree-lines")
              .w_full()
              .growth(rune::GrowthSpec::default())
              .virtual_rows(
                n,
                18.0,
                |_: &State, i| std::borrow::Cow::Owned(format!("line:{i}")),
                move |_: &State, i| {
                  row()
                    .w_full()
                    .h(18.0)
                    .items_center()
                    .child(
                      text((i + 1).to_string())
                        .font(style::MONO_SMALL)
                        .color(style::faint())
                        .w(gutter)
                        .pr(12.0)
                        .align(rune::Align::End)
                    )
                    .child(
                      text(lines[i].clone())
                        .font(style::MONO)
                        .color(style::text())
                        .truncate()
                        .min_w(0.0)
                    )
                }
              )
          )
      )
    }
  };
  pane.child(header).child(style::hline()).child(body)
}
