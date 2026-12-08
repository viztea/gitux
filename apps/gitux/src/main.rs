//! gitux: a native Git client. `cargo run -p gitux [path]` opens the repository containing
//! `path` (default: the current directory); `-- --snap gitux.png` renders it headless, and
//! `--scene selected` shows the newest commit selected, `--scene diff` the diff of its first
//! modified file, `--scene changes` the Local Changes page.

#![forbid(unsafe_code)]

mod changes;
mod detail;
mod history;
mod sidebar;

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use gitux_git::graph::{self, GraphRow};
use gitux_git::{Branch, ChangeKind, CommitDetail, CommitSummary, FileChange, FileVersions, Repo, Side, Status};
use rune::tok::{self, type_};
use rune::{AppSpec, Cx, El, Latest, TextEdit, Tx, Waker, col, el, row, text};
use rune_kit::diff::{DiffState, FileDiff};

/// How many commits the history list loads.
const LOG_LIMIT: usize = 500;

/// The main area's two pages, as Fork's sidebar switches between them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Page {
    /// The working copy: unstaged and staged files and the commit box.
    Changes,
    /// The commit history with the detail pane.
    #[default]
    History,
}

/// Everything the window shows that comes from the repository, read in one go: on the UI
/// thread after gitux changes something, on a worker when the file watcher sees a change.
struct Snapshot {
    repo: Repo,
    name: String,
    branches: Vec<Branch>,
    head: Option<String>,
    status: Status,
    commits: Vec<CommitSummary>,
    graph: Vec<GraphRow>,
}

impl Snapshot {
    fn read(root: &Path) -> Result<Snapshot, gitux_git::Error> {
        let repo = Repo::discover(root)?;
        let commits = repo.log(LOG_LIMIT)?;
        Ok(Snapshot {
            name: repo.name(),
            branches: repo.branches()?,
            head: repo.head_branch()?,
            status: repo.status()?,
            graph: graph::layout(&commits),
            commits,
            repo,
        })
    }
}

/// How long the watcher waits for a burst of file events to end before rereading.
const WATCH_DEBOUNCE: Duration = Duration::from_millis(300);

/// What the window shows: a snapshot read from the repository, reread after every change gitux
/// makes or the file watcher sees, and what the user has selected.
#[derive(Default)]
struct State {
    repo: Option<Repo>,
    page: Page,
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
    /// The working copy's changes.
    status: Status,
    /// The change shown on the Local Changes page.
    selected_change: Option<(Side, String)>,
    commit_message: TextEdit,
    /// The last git command's failure, shown in a bar until dismissed.
    notice: Option<String>,
    /// Watches the working tree and git directory; dropping it stops the events.
    watcher: Option<notify::RecommendedWatcher>,
    /// Paths the watcher reported changed, for `poll` to look at.
    events: Option<mpsc::Receiver<Vec<PathBuf>>>,
    /// Background rereads started by the watcher; the newest one wins.
    loader: Latest<Result<Snapshot, String>>,
}

impl State {
    fn load(path: PathBuf) -> Self {
        match Self::try_load(&path) {
            Ok(s) => s,
            Err(e) => State { name: "No repository".into(), error: Some(e.to_string()), ..State::default() },
        }
    }

    fn try_load(path: &Path) -> Result<Self, gitux_git::Error> {
        let mut s = State { loader: Latest::default().debounce(WATCH_DEBOUNCE), ..State::default() };
        s.apply(Snapshot::read(path)?);
        Ok(s)
    }

    /// Rereads the repository now, after gitux changed it.
    fn refresh(&mut self) {
        let Some(root) = self.repo.as_ref().map(|r| r.root().to_path_buf()) else { return };
        match Snapshot::read(&root) {
            Ok(snap) => self.apply(snap),
            Err(e) => self.notice = Some(e.to_string()),
        }
    }

    /// Starts watching the repository: file events wake the window, and `poll` rereads it in
    /// the background when they matter.
    fn watch(&mut self, waker: Waker) {
        use notify::Watcher;

        self.loader.set_waker(waker.clone());
        let Some(root) = self.repo.as_ref().map(|r| r.root().to_path_buf()) else { return };
        let (send, recv) = mpsc::channel();
        let watcher = notify::recommended_watcher(move |ev: notify::Result<notify::Event>| {
            let Ok(ev) = ev else { return };
            if matches!(ev.kind, notify::EventKind::Access(_)) || ev.paths.is_empty() {
                return;
            }
            if send.send(ev.paths).is_ok() {
                waker();
            }
        });
        match watcher.and_then(|mut w| w.watch(&root, notify::RecursiveMode::Recursive).map(|()| w)) {
            Ok(w) => {
                self.watcher = Some(w);
                self.events = Some(recv);
            }
            Err(e) => self.notice = Some(format!("Not watching for changes: {e}")),
        }
    }

    /// Takes the watcher's events and any finished background reread. Returns whether the
    /// state changed.
    fn poll(&mut self) -> bool {
        let mut paths = Vec::new();
        if let Some(events) = &self.events {
            while let Ok(batch) = events.try_recv() {
                paths.extend(batch);
            }
        }
        if let Some(repo) = &self.repo
            && !paths.is_empty()
            && repo.affects_view(&paths)
        {
            let root = repo.root().to_path_buf();
            self.loader.request(root, |root| Snapshot::read(&root).map_err(|e| e.to_string()));
        }
        match self.loader.take() {
            Some(Ok(snap)) => {
                self.apply(snap);
                true
            }
            Some(Err(e)) => {
                self.notice = Some(e);
                true
            }
            None => false,
        }
    }

    /// Shows `snap`, keeping the selected commit, file and change where they still exist.
    fn apply(&mut self, snap: Snapshot) {
        let selected_id = self.selected.and_then(|i| self.commits.get(i)).map(|c| c.id.clone());
        let selected_file = self.selected_file;
        self.name = snap.name;
        self.branches = snap.branches;
        self.head = snap.head;
        self.status = snap.status;
        self.graph_width = snap.graph.iter().map(GraphRow::width).max().unwrap_or(0);
        self.graph = snap.graph;
        self.commits = snap.commits;
        self.repo = Some(snap.repo);

        self.selected = None;
        self.detail = None;
        self.selected_file = None;
        if let Some(i) = selected_id.and_then(|id| self.commits.iter().position(|c| c.id == id)) {
            self.select(i);
            if self.page == Page::History
                && let Some(f) = selected_file
            {
                self.toggle_file(f);
            }
        }
        if self.page == Page::Changes {
            match self.selected_change.take() {
                Some((side, path)) if self.status.side(side).iter().any(|f| f.path == path) => {
                    self.select_change(side, &path);
                }
                _ => self.clear_diff(),
            }
        }
    }

    /// Runs a git command against the repository, then rereads it; a failure goes to `notice`.
    fn run(&mut self, f: impl FnOnce(&Repo) -> Result<(), gitux_git::Error>) -> bool {
        let Some(repo) = &self.repo else { return false };
        let result = f(repo);
        let ok = result.is_ok();
        self.notice = result.err().map(|e| e.to_string());
        self.refresh();
        ok
    }

    fn set_page(&mut self, page: Page) {
        if self.page == page {
            return;
        }
        self.page = page;
        self.selected_file = None;
        self.selected_change = None;
        self.clear_diff();
    }

    fn clear_diff(&mut self) {
        self.diff.set_files(Vec::new());
        self.diff_error = None;
    }

    /// Shows the diff between the two sides of `change`, or why they couldn't be read.
    fn show_diff(&mut self, versions: Result<FileVersions, gitux_git::Error>, change: &FileChange) {
        match versions {
            Ok(v) => {
                fn text(b: &Option<Vec<u8>>) -> String {
                    b.as_deref().map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default()
                }
                let (old_path, new_path) = match change.kind {
                    ChangeKind::Added => (None, Some(change.path.clone())),
                    ChangeKind::Deleted => (Some(change.path.clone()), None),
                    _ => (Some(change.from.clone().unwrap_or_else(|| change.path.clone())), Some(change.path.clone())),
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

    /// Selects commit `i` and reads its details. Out-of-range indexes are ignored.
    fn select(&mut self, i: usize) {
        let (Some(repo), Some(c)) = (&self.repo, self.commits.get(i)) else { return };
        if self.selected == Some(i) {
            return;
        }
        self.selected = Some(i);
        self.detail = Some(repo.commit(&c.id).map_err(|e| e.to_string()));
        self.selected_file = None;
        self.clear_diff();
    }

    /// Shows the diff of file `i` of the selected commit, or goes back to the commit info when
    /// it is already shown.
    fn toggle_file(&mut self, i: usize) {
        if self.selected_file == Some(i) {
            self.selected_file = None;
            self.clear_diff();
            return;
        }
        let (Some(repo), Some(Ok(d))) = (&self.repo, &self.detail) else { return };
        let Some(f) = d.files.get(i).cloned() else { return };
        let versions = repo.file_versions(&d.id, &f);
        self.selected_file = Some(i);
        self.show_diff(versions, &f);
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

/// The last failure, in a bar across the bottom; a click dismisses it.
fn notice(msg: &str, t: &tok::Theme) -> El {
    row()
        .key("notice")
        .w_full()
        .px(16.0)
        .py(8.0)
        .gap(12.0)
        .items_center()
        .fill(rune::oklch(0.45, 0.14, 25.0).alpha(0.35))
        .on_press(|s: &mut State| s.notice = None)
        .child(col().grow(1.0).min_w(0.0).child(text(msg.to_string()).font(type_::BODY).color(t.text).w_full().wrap_anywhere()))
        .child(text("Dismiss").font(type_::LABEL).color(t.text_secondary))
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let t = tok::theme(true);
    let mut main = col().key("main").grow(1.0).min_w(0.0).h_full().min_h(0.0);
    match s.page {
        Page::History => {
            main = main.child(history::view(s, &t));
            if s.detail.is_some() {
                main = main.child(el().w_full().h(1.0).fill(t.separator)).child(detail::view(s, cx, &t));
            }
        }
        Page::Changes => main = main.child(changes::view(s, cx, &t)),
    }
    if let Some(msg) = &s.notice {
        main = main.child(notice(msg, &t));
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
        setup: Some(|s, waker| s.watch(waker)),
        poll: Some(|s: &mut State, _, _: &mut Tx| s.poll()),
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
            ("notice", |s| {
                s.set_page(Page::Changes);
                s.notice = Some("error: Your local changes to the following files would be overwritten by checkout".into());
            }),
            ("changes", |s| {
                s.set_page(Page::Changes);
                let first = s.status.unstaged.first().map(|f| (Side::Unstaged, f.path.clone()));
                let first = first.or_else(|| s.status.staged.first().map(|f| (Side::Staged, f.path.clone())));
                if let Some((side, path)) = first {
                    s.select_change(side, &path);
                }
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

    /// Clicks the element keyed `key`, then lets layout springs settle so later lookups see
    /// where things end up.
    fn press(rt: &mut Runtime<State>, key: &str) {
        let (x, y) = rt.find(key).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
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

    /// A throwaway repository with one commit on `main`, a branch `other`, an edited file and an
    /// untracked one; removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gitux-ui-{name}-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            std::fs::create_dir_all(&dir).unwrap();
            let s = Scratch(dir);
            s.git(&["init", "-q", "-b", "main"]);
            for (k, v) in [("user.name", "Tester"), ("user.email", "t@example.com"), ("commit.gpgsign", "false")] {
                s.git(&["config", k, v]);
            }
            std::fs::write(s.0.join("a.txt"), "one\n").unwrap();
            s.git(&["add", "-A"]);
            s.git(&["commit", "-q", "-m", "first"]);
            s.git(&["branch", "other"]);
            std::fs::write(s.0.join("a.txt"), "two\n").unwrap();
            std::fs::write(s.0.join("new.txt"), "hi\n").unwrap();
            s
        }

        fn git(&self, args: &[&str]) {
            let ok = std::process::Command::new("git").args(args).current_dir(&self.0).status().unwrap().success();
            assert!(ok, "git {args:?}");
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    #[test]
    fn stage_a_file_and_commit_it_from_the_local_changes_page() {
        let repo = Scratch::new("commit");
        let env = Env { system_dark: true, scale: 2.0 };
        let mut rt = Runtime::new(State::load(repo.0.clone()), view, (1100.0, 700.0), env);
        rt.frame(0.0);

        press(&mut rt, "nav:changes");
        assert_eq!(rt.state.page, Page::Changes);
        assert_eq!(rt.state.status.unstaged.len(), 2);

        press(&mut rt, "unstaged:a.txt");
        assert_eq!(rt.state.selected_change, Some((Side::Unstaged, "a.txt".into())));
        assert_eq!(rt.state.diff.files().len(), 1);

        press(&mut rt, "unstaged-action:a.txt");
        assert_eq!(rt.state.status.staged.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["a.txt"]);
        assert_eq!(rt.state.selected_change, Some((Side::Staged, "a.txt".into())), "the selection follows the file");

        press(&mut rt, "commit");
        assert!(rt.state.notice.is_some(), "an empty message is refused");
        assert_eq!(rt.state.commits.len(), 1);

        rt.update(|s, _| s.commit_message = TextEdit::new("second"));
        rt.frame(1.0 / 60.0);
        press(&mut rt, "commit");
        assert_eq!(rt.state.notice, None);
        assert_eq!(rt.state.commits.len(), 2);
        assert_eq!(rt.state.commits[0].summary, "second");
        assert!(rt.state.status.staged.is_empty());
        assert_eq!(rt.state.status.unstaged.len(), 1, "new.txt stays unstaged");
        assert!(rt.state.commit_message.text.is_empty());
    }

    #[test]
    fn double_clicking_a_branch_checks_it_out_and_failures_show_a_notice() {
        let repo = Scratch::new("checkout");
        std::fs::write(repo.0.join("a.txt"), "one\n").unwrap(); // clean apart from new.txt
        let env = Env { system_dark: true, scale: 2.0 };
        let mut rt = Runtime::new(State::load(repo.0.clone()), view, (1100.0, 700.0), env);
        rt.frame(0.0);

        let (x, y) = rt.find("branch:other").unwrap();
        for _ in 0..2 {
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
        }
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.head.as_deref(), Some("other"));
        assert_eq!(rt.state.notice, None);

        rt.update(|s, _| {
            s.run(|r| r.checkout("no-such-branch"));
        });
        rt.frame(1.0 / 60.0);
        assert!(rt.state.notice.is_some());
        assert!(rt.find("notice").is_some());
        press(&mut rt, "notice");
        assert_eq!(rt.state.notice, None, "a click dismisses it");
    }

    #[test]
    fn edits_made_outside_gitux_show_up_without_a_click() {
        let repo = Scratch::new("watch");
        let mut s = State::load(repo.0.clone());
        let waker: Waker = std::sync::Arc::new(|| {});
        s.watch(waker);
        assert!(s.notice.is_none(), "{:?}", s.notice);
        assert_eq!(s.status.unstaged.len(), 2);

        std::fs::write(repo.0.join("third.txt"), "x\n").unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while s.status.unstaged.len() != 3 {
            assert!(std::time::Instant::now() < deadline, "the watcher never reread the repository");
            s.poll();
            std::thread::sleep(Duration::from_millis(50));
        }

        // A commit from the command line moves HEAD; the history follows.
        repo.git(&["add", "-A"]);
        repo.git(&["commit", "-q", "-m", "from the terminal"]);
        while s.commits.first().map(|c| c.summary.as_str()) != Some("from the terminal") {
            assert!(std::time::Instant::now() < deadline, "the commit never showed up");
            s.poll();
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(s.status.is_clean());
    }
}
