//! gitux: a native Git client. `cargo run -p gitux [path]` opens the repository at `path`
//! (default: the current directory); `-- --snap gitux.png` renders it headless.

#![forbid(unsafe_code)]

use gitux_git::Repo;
use rune::tok::{self, type_};
use rune::{AppSpec, Cx, El, col, el, row, text};

#[derive(Default)]
struct State {
    repo: Option<Repo>,
}

impl State {
    fn open_cwd() -> Self {
        let repo = std::env::current_dir().ok().and_then(|cwd| Repo::discover(&cwd).ok());
        State { repo }
    }
}

fn view(s: &State, _: &mut Cx<State>) -> El {
    let t = tok::theme(true);
    let title = s.repo.as_ref().map(Repo::name).unwrap_or_else(|| "No repository".into());

    let sidebar = col()
        .key("sidebar")
        .w(220.0)
        .h_full()
        .gap(8.0)
        .padding(12.0)
        .fill(t.card)
        .child(text(title).font(type_::TITLE).color(t.text));

    let main = col()
        .key("main")
        .grow(1.0)
        .h_full()
        .center()
        .child(text("Commit history goes here").font(type_::BODY).color(t.text_secondary));

    row().w_full().h_full().fill(t.bg).child(sidebar).child(el().w(1.0).h_full().fill(t.separator)).child(main)
}

fn main() {
    rune::run(AppSpec::new("gitux", (1100.0, 700.0), State::open_cwd, view));
}
