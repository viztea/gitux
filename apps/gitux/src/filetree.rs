//! The tree mode of the file lists: files under their folders, folders first, a folder with
//! only one folder inside shown as one row (`apps/site/src`), each folder foldable.

use std::collections::BTreeMap;

use rune::{El, row, text};

use crate::State;
use crate::style::{self, GUTTER, ICON, ICON_GAP, ROW_H};

/// How far each level steps in.
pub(crate) const STEP: f32 = ICON + ICON_GAP - 4.0;

/// One row of a tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Row {
    /// A folder: its full path, the name shown (several parts when compacted), its depth and
    /// how many files are under it.
    Folder { path: String, name: String, depth: usize, files: usize },
    /// The file at this index of the list, at this depth.
    File { index: usize, depth: usize },
}

#[derive(Default)]
struct Node {
    dirs: BTreeMap<String, Node>,
    files: Vec<(String, usize)>,
}

impl Node {
    fn count(&self) -> usize {
        self.files.len() + self.dirs.values().map(Node::count).sum::<usize>()
    }
}

/// The rows for `paths`, skipping what is inside a folder `folded` says is shut.
pub(crate) fn rows<'a>(paths: impl IntoIterator<Item = &'a str>, folded: impl Fn(&str) -> bool) -> Vec<Row> {
    let mut root = Node::default();
    for (i, p) in paths.into_iter().enumerate() {
        let mut node = &mut root;
        let mut parts: Vec<&str> = p.split('/').collect();
        let name = parts.pop().unwrap_or_default();
        for part in parts {
            node = node.dirs.entry(part.to_string()).or_default();
        }
        node.files.push((name.to_string(), i));
    }
    let mut out = Vec::new();
    walk(&root, "", 0, &folded, &mut out);
    out
}

fn walk(node: &Node, prefix: &str, depth: usize, folded: &impl Fn(&str) -> bool, out: &mut Vec<Row>) {
    for (name, child) in &node.dirs {
        // Fold a chain of lone folders into one row.
        let (mut name, mut child) = (name.clone(), child);
        while child.files.is_empty() && child.dirs.len() == 1 {
            let Some((next, inner)) = child.dirs.iter().next() else { break };
            name = format!("{name}/{next}");
            child = inner;
        }
        let path = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
        out.push(Row::Folder { path: path.clone(), name, depth, files: child.count() });
        if !folded(&path) {
            walk(child, &path, depth + 1, folded, out);
        }
    }
    let mut files: Vec<_> = node.files.iter().collect();
    files.sort();
    out.extend(files.into_iter().map(|(_, i)| Row::File { index: *i, depth }));
}

/// The fold key of folder `path` in list `scope`.
pub(crate) fn fold_key(scope: &str, path: &str) -> String {
    format!("tree:{scope}:{path}")
}

/// A folder's row: chevron, folder icon, name and file count; a click folds it. `trailing`
/// (a stage button, say) ends the row and shows on hover.
pub(crate) fn folder_row(s: &State, scope: &str, path: &str, name: &str, depth: usize, files: usize, trailing: Option<El>) -> El {
    let key = fold_key(scope, path);
    // The commit's File Tree starts shut, so there a fold key marks a folder open.
    let open = s.folded.contains(&key) == (scope == "tree");
    let chevron = if open { &rune_kit::glyphs::CHEVRON_DOWN } else { &rune_kit::glyphs::CHEVRON_RIGHT };
    let k2 = key.clone();
    let mut r = row()
        .key(format!("folder-row:{scope}:{path}"))
        .w_full()
        .h(ROW_H)
        .pl(GUTTER - 4.0 - style::LIST_INSET + depth as f32 * STEP)
        .radius(style::ROW_R)
        .pr(if trailing.is_some() { style::EDGE } else { GUTTER })
        .gap(4.0)
        .items_center()
        .hover_group()
        .hover(style::raised())
        .on_press(move |s: &mut State| s.toggle_fold(&k2))
        .child(rune::icon(chevron, 12.0).color(style::faint()))
        .child(style::glyph(if open { &rune_kit::glyphs::FOLDER_OPEN } else { &rune_kit::glyphs::FOLDER }, style::faint()))
        .child(text(name.to_string()).font(style::BODY).color(style::dim()).truncate().ml(2.0).shrink().min_w(0.0))
        .child(rune::el().grow(1.0))
        .child(style::count(files));
    if let Some(t) = trailing {
        r = r.child(t.group_opacity(0.0, 1.0));
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn show(rows: &[Row], paths: &[&str]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                Row::Folder { name, depth, files, .. } => format!("{}{name}/ ({files})", "  ".repeat(*depth)),
                Row::File { index, depth } => format!("{}{}", "  ".repeat(*depth), paths[*index].rsplit('/').next().unwrap_or_default()),
            })
            .collect()
    }

    #[test]
    fn folders_come_first_and_lone_chains_compact() {
        let paths = [
            "README.md",
            "apps/site/src/components/filters/FilterField.tsx",
            "apps/site/src/components/filters/ListSearch.tsx",
            "apps/site/src/components/data-table/types.ts",
            "apps/site/package.json",
            "Cargo.toml",
        ];
        let rows = rows(paths.iter().copied(), |_| false);
        assert_eq!(
            show(&rows, &paths),
            [
                "apps/site/ (4)",
                "  src/components/ (3)",
                "    data-table/ (1)",
                "      types.ts",
                "    filters/ (2)",
                "      FilterField.tsx",
                "      ListSearch.tsx",
                "  package.json",
                "Cargo.toml",
                "README.md",
            ]
        );
    }

    #[test]
    fn a_folded_folder_hides_what_is_inside() {
        let paths = ["a/b/one.txt", "a/c/two.txt", "top.txt"];
        let rows = rows(paths.iter().copied(), |p| p == "a");
        assert_eq!(show(&rows, &paths), ["a/ (2)", "top.txt"]);
    }
}
