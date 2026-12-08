//! gitux: a native Git client. `cargo run -p gitux [path]` opens the repository containing
//! `path` (default: the current directory); `-- --snap gitux.png` renders it headless.

#![forbid(unsafe_code)]

use std::path::PathBuf;

use gitux_git::{Branch, CommitSummary, Repo};
use rune::tok::{self, type_};
use rune::{AppSpec, Cx, El, ScrollSpec, col, el, row, text};

/// How many commits the history list loads.
const LOG_LIMIT: usize = 500;

/// What the window shows: a snapshot read from the repository when it opens.
#[derive(Default)]
struct State {
    name: String,
    branches: Vec<Branch>,
    head: Option<String>,
    commits: Vec<CommitSummary>,
    error: Option<String>,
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
        Ok(State {
            name: repo.name(),
            branches: repo.branches()?,
            head: repo.head_branch()?,
            commits: repo.log(LOG_LIMIT)?,
            error: None,
        })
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

fn format_time(seconds: i64) -> String {
    jiff::Timestamp::from_second(seconds)
        .map(|t| t.to_zoned(jiff::tz::TimeZone::system()).strftime("%b %-d, %Y %H:%M").to_string())
        .unwrap_or_default()
}

fn sidebar(s: &State, t: &tok::Theme) -> El {
    let shell = col().key("sidebar").w(240.0).h_full().min_h(0.0).gap(4.0).padding(12.0).fill(t.card)
        .child(text(s.name.clone()).font(type_::TITLE).color(t.text).truncate());
    if s.error.is_some() {
        return shell;
    }
    let head_line = match &s.head {
        Some(b) => b.clone(),
        None => "detached HEAD".into(),
    };
    let mut branches = col().key("branches").gap(2.0);
    for b in &s.branches {
        let label = text(b.name.clone())
            .font(if b.is_head { type_::TITLE } else { type_::BODY })
            .color(if b.is_head { t.text } else { t.text_secondary })
            .truncate();
        let mut item = row().key(format!("branch:{}", b.name)).w_full().px(8.0).py(4.0).radius(5.0).child(label);
        if b.is_head {
            item = item.fill(t.hover);
        }
        branches = branches.child(item);
    }

    shell
        .child(text(head_line).font(type_::LABEL).color(t.text_secondary).truncate())
        .child(el().h(12.0))
        .child(text("BRANCHES").font(type_::SECTION).color(t.text_secondary).truncate())
        .child(col().grow(1.0).min_h(0.0).w_full().scroll(ScrollSpec { stick_bottom: false }).child(branches))
}

/// Column widths of the history list, after the description column takes the rest.
const AUTHOR_W: f32 = 160.0;
const DATE_W: f32 = 150.0;
const ID_W: f32 = 80.0;

fn history_row(cells: [El; 4]) -> El {
    let [desc, author, date, id] = cells;
    row()
        .w_full()
        .px(12.0)
        .py(5.0)
        .gap(12.0)
        .items_center()
        .child(col().grow(1.0).min_w(0.0).child(desc))
        .child(col().w(AUTHOR_W).child(author))
        .child(col().w(DATE_W).child(date))
        .child(col().w(ID_W).child(id))
}

fn history(s: &State, t: &tok::Theme) -> El {
    if let Some(err) = &s.error {
        return col().key("main").grow(1.0).h_full().center().padding(24.0)
            .child(text(err.clone()).font(type_::BODY).color(t.text_secondary));
    }
    if s.commits.is_empty() {
        return col().key("main").grow(1.0).h_full().center()
            .child(text("No commits yet").font(type_::BODY).color(t.text_secondary));
    }

    let head = |label: &str| text(label.to_string()).font(type_::SECTION).color(t.text_secondary).truncate();
    let header = history_row([head("DESCRIPTION"), head("AUTHOR"), head("DATE"), head("COMMIT")]).key("history-header");

    let mut list = col().key("history-rows").w_full();
    for (i, c) in s.commits.iter().enumerate() {
        let r = history_row([
            text(c.summary.clone()).font(type_::BODY).color(t.text).truncate(),
            text(c.author.clone()).font(type_::BODY).color(t.text_secondary).truncate(),
            text(format_time(c.time)).font(type_::BODY).color(t.text_secondary).truncate(),
            text(c.short_id().to_string()).font(type_::BODY.mono()).color(t.text_secondary).truncate(),
        ])
        .key(format!("commit:{}", c.id));
        list = list.child(if i % 2 == 1 { r.fill(t.hover) } else { r });
    }

    col()
        .key("main")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .child(header)
        .child(el().w_full().h(1.0).fill(t.separator))
        .child(col().grow(1.0).min_h(0.0).w_full().scroll(ScrollSpec { stick_bottom: false }).child(list))
}

fn view(s: &State, _: &mut Cx<State>) -> El {
    let t = tok::theme(true);
    row()
        .w_full()
        .h_full()
        .fill(t.bg)
        .child(sidebar(s, &t))
        .child(el().w(1.0).h_full().fill(t.separator))
        .child(history(s, &t))
}

fn main() {
    rune::run(AppSpec::new("gitux", (1100.0, 700.0), startup, view));
}
