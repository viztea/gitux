//! gitux: a native Git client. `cargo run -p gitux [path]` opens the repository containing
//! `path` (default: the current directory); `-- --snap gitux.png` renders it headless, and
//! `--scene selected` shows the newest commit selected, `--scene diff` the diff of its first modified file.

#![forbid(unsafe_code)]

mod detail;
mod history;
mod sidebar;

use std::path::PathBuf;

use gitux_git::graph::{self, GraphRow};
use gitux_git::{Branch, ChangeKind, CommitDetail, CommitSummary, Repo};
use rune_kit::diff::{DiffState, FileDiff};
use rune::tok;
use rune::{AppSpec, Cx, El, col, el, row};

/// How many commits the history list loads.
const LOG_LIMIT: usize = 500;

/// What the window shows: a snapshot read from the repository when it opens, and the commit
/// the user has selected.
#[derive(Default)]
struct State {
    repo: Option<Repo>,
    name: String,
    branches: Vec<Branch>,
    head: Option<String>,
    commits: Vec<CommitSummary>,
    /// The branch graph's slice for each of `commits`, and how many lanes it is wide.
    graph: Vec<GraphRow>,
    graph_width: usize,
    error: Option<String>,
    /// Index into `commits`.
    selected: Option<usize>,
    /// The selected commit's details, or why they couldn't be read.
    detail: Option<Result<CommitDetail, String>>,
    /// Index into the selected commit's files; its diff replaces the commit info.
    selected_file: Option<usize>,
    /// The selected file's diff, or why it couldn't be read.
    diff: DiffState,
    diff_error: Option<String>,
}

impl State {
    fn load(path: PathBuf) -> Self {
        match Self::try_load(&path) {
            Ok(s) => s,
            Err(e) => State { name: "No repository".into(), error: Some(e.to_string()), ..State::default() },
        }
    }

    fn try_load(path: &std::path::Path) -> Result<Self, gitux_git::Error> {
        let repo = Repo::discover(path)?;
        let commits = repo.log(LOG_LIMIT)?;
        let graph = graph::layout(&commits);
        Ok(State {
            name: repo.name(),
            branches: repo.branches()?,
            head: repo.head_branch()?,
            graph_width: graph.iter().map(GraphRow::width).max().unwrap_or(0),
            graph,
            commits,
            repo: Some(repo),
            ..State::default()
        })
    }

    /// Selects commit `i` and reads its details. Out-of-range indexes are ignored.
    fn select(&mut self, i: usize) {
        let (Some(repo), Some(c)) = (&self.repo, self.commits.get(i)) else { return };
        if self.selected == Some(i) {
            return;
        }
        self.selected = Some(i);
        self.detail = Some(repo.commit(&c.id).map_err(|e| e.to_string()));
        self.selected_file = None;
        self.diff.set_files(Vec::new());
        self.diff_error = None;
    }

    /// Shows the diff of file `i` of the selected commit, or goes back to the commit info when
    /// it is already shown.
    fn toggle_file(&mut self, i: usize) {
        if self.selected_file == Some(i) {
            self.selected_file = None;
            self.diff.set_files(Vec::new());
            self.diff_error = None;
            return;
        }
        let (Some(repo), Some(Ok(d))) = (&self.repo, &self.detail) else { return };
        let Some(f) = d.files.get(i) else { return };
        self.selected_file = Some(i);
        match repo.file_versions(&d.id, f) {
            Ok(v) => {
                fn text(b: &Option<Vec<u8>>) -> String {
                    b.as_deref().map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default()
                }
                let (old_path, new_path) = match f.kind {
                    ChangeKind::Added => (None, Some(f.path.clone())),
                    ChangeKind::Deleted => (Some(f.path.clone()), None),
                    _ => (Some(f.from.clone().unwrap_or_else(|| f.path.clone())), Some(f.path.clone())),
                };
                self.diff.set_files(vec![FileDiff::between(old_path, new_path, &text(&v.old), &text(&v.new))]);
                self.diff_error = None;
            }
            Err(e) => {
                self.diff.set_files(Vec::new());
                self.diff_error = Some(e.to_string());
            }
        }
    }

    /// Moves the selection by `delta` rows, clamped to the list; with nothing selected, selects
    /// the first commit.
    fn step(&mut self, delta: isize) {
        let Some(last) = self.commits.len().checked_sub(1) else { return };
        let i = match self.selected {
            Some(i) => i.saturating_add_signed(delta).min(last),
            None => 0,
        };
        self.select(i);
    }
}

fn startup() -> State {
    let path = rune::extra_args()
        .first()
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    State::load(path)
}

/// A date and time in the local zone, as the history and detail panes show them.
fn format_time(seconds: i64) -> String {
    jiff::Timestamp::from_second(seconds)
        .map(|t| t.to_zoned(jiff::tz::TimeZone::system()).strftime("%b %-d, %Y %H:%M").to_string())
        .unwrap_or_default()
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let t = tok::theme(true);
    let mut main = col().key("main").grow(1.0).min_w(0.0).h_full().min_h(0.0).child(history::view(s, &t));
    if s.detail.is_some() {
        main = main.child(el().w_full().h(1.0).fill(t.separator)).child(detail::view(s, cx, &t));
    }
    row()
        .w_full()
        .h_full()
        .fill(t.bg)
        .child(sidebar::view(s, &t))
        .child(el().w(1.0).h_full().fill(t.separator))
        .child(main)
}

fn main() {
    rune::run(AppSpec::<State> {
        scenes: &[
            ("selected", |s| s.select(0)),
            ("diff", |s| {
                s.select(0);
                let modified = match &s.detail {
                    Some(Ok(d)) => d.files.iter().position(|f| f.kind == ChangeKind::Modified),
                    _ => None,
                };
                s.toggle_file(modified.unwrap_or(0));
            }),
        ],
        ..AppSpec::new("gitux", (1100.0, 700.0), startup, view)
    });
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use rune::{Env, Key, KeyEvent, Runtime};

    fn here() -> State {
        State::load(PathBuf::from(env!("CARGO_MANIFEST_DIR")))
    }

    fn press(rt: &mut Runtime<State>, key: &str) {
        let (x, y) = rt.find(key).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    }

    #[test]
    fn clicking_a_commit_opens_its_details_and_arrows_move_the_selection() {
        let s = here();
        assert!(s.commits.len() >= 2, "this checkout has history");
        let first = s.commits[0].id.clone();
        let second = s.commits[1].id.clone();

        let env = Env { system_dark: true, scale: 2.0 };
        let mut rt = Runtime::new(s, view, (1100.0, 700.0), env);
        rt.frame(0.0);
        assert!(rt.find("detail").is_none(), "no pane until a commit is selected");

        press(&mut rt, &format!("commit:{first}"));
        assert_eq!(rt.state.selected, Some(0));
        let Some(Ok(d)) = &rt.state.detail else { panic!("details read") };
        assert_eq!(d.id, first);
        assert!(rt.find("detail").is_some());

        rt.key(KeyEvent::from(Key::Down));
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.selected, Some(1));
        let Some(Ok(d)) = &rt.state.detail else { panic!("details read") };
        assert_eq!(d.id, second);

        rt.key(KeyEvent::from(Key::Up));
        rt.key(KeyEvent::from(Key::Up));
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.selected, Some(0), "clamped at the top");
    }

    #[test]
    fn clicking_a_changed_file_shows_its_diff_and_clicking_again_hides_it() {
        let mut s = here();
        s.select(0);
        let Some(Ok(d)) = &s.detail else { panic!("details read") };
        let path = d.files[0].path.clone();

        let env = Env { system_dark: true, scale: 2.0 };
        let mut rt = Runtime::new(s, view, (1100.0, 700.0), env);
        rt.frame(0.0);
        assert!(rt.find("detail-info").is_some());

        press(&mut rt, &format!("file:{path}"));
        assert_eq!(rt.state.selected_file, Some(0));
        assert_eq!(rt.state.diff.files().len(), 1);
        assert!(rt.state.diff_error.is_none());
        assert!(rt.find("detail-info").is_none(), "the diff takes the info's place");

        press(&mut rt, &format!("file:{path}"));
        assert_eq!(rt.state.selected_file, None);
        assert!(rt.find("detail-info").is_some());
    }
}
