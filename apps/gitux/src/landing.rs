//! The landing screen, shown in place of the sidebar and history while no
//! repository is open: the logo, Open, Clone and New Repository, and the
//! repositories opened recently. A folder that was asked for but isn't a
//! repository gets a one-line note, not an error page.

use std::path::{Path, PathBuf};

use rune::{El, TextStyle, Tx, col, el, row, text};

use crate::style::{self, ICON_GAP};
use crate::{State, icons};

const W: f32 = 380.0;
const TITLE: TextStyle = TextStyle::new(20.0, 500.0);

/// `path` with the home folder written `~`.
fn tilde(path: &Path) -> String {
  match std::env::var_os("HOME").map(PathBuf::from) {
    Some(home) if path.starts_with(&home) => format!(
      "~/{}",
      path
        .strip_prefix(&home)
        .map(|p| p.display().to_string())
        .unwrap_or_default()
    ),
    _ => path.display().to_string()
  }
}

/// One of the three actions: an icon, a label and its shortcut, as a wide quiet
/// button.
fn action(key: &str, icon: &'static rune::Icon, label: &str, keys: &str) -> El {
  row()
    .key(key.to_string())
    .w_full()
    .h(32.0)
    .px(12.0)
    .gap(ICON_GAP + 2.0)
    .radius(4.0)
    .items_center()
    .fill(style::panel())
    .hover(style::raised())
    .child(style::glyph(icon, style::dim()))
    .child(
      text(label.to_string())
        .font(style::BODY)
        .color(style::text())
        .grow(1.0)
    )
    .child(
      text(keys.to_string())
        .font(style::BODY)
        .color(style::faint())
    )
}

fn recent_row(path: &Path) -> El {
  let name = path
    .file_name()
    .map(|n| n.to_string_lossy().into_owned())
    .unwrap_or_else(|| path.display().to_string());
  let target = path.to_path_buf();
  row()
    .key(format!("landing-recent:{}", path.display()))
    .w_full()
    .h(36.0)
    .px(12.0)
    .gap(ICON_GAP + 2.0)
    .radius(4.0)
    .items_center()
    .hover(style::panel())
    .help(path.display().to_string())
    .on_press(move |s: &mut State| s.open_repo(&target))
    .child(style::glyph(&icons::FOLDER, style::faint()))
    .child(
      col()
        .grow(1.0)
        .min_w(0.0)
        .child(text(name).font(style::BODY).color(style::text()).truncate())
        .child(
          text(tilde(path))
            .font(style::MONO_SMALL)
            .color(style::faint())
            .truncate_middle()
        )
    )
}

pub fn view(s: &State) -> El {
  let mut card = col().key("landing-card").w(W).gap(6.0).items_center();
  card = card
    .child(rune::icon(&icons::LOGO, 56.0).color(style::text()))
    .child(el().h(4.0))
    .child(text("gitux").font(TITLE).color(style::text()))
    .child(
      text("Open a repository to start.")
        .font(style::BODY)
        .color(style::dim())
    );
  if let Some(why) = &s.error {
    // gix explains at length; the folder's name says enough.
    let why = match why.split_once(" is not inside a git repository") {
      Some((folder, _)) => format!("{} isn't a git repository.", tilde(Path::new(folder))),
      None => why.clone()
    };
    card = card.child(
      text(why)
        .font(style::BODY)
        .color(style::faint())
        .wrap()
        .w_full()
        .align(rune::Align::Center)
        .key("landing-note")
    );
  }
  let actions = col()
    .w_full()
    .gap(4.0)
    .pt(14.0)
    .child(
      action(
        "landing-open",
        &rune_kit::glyphs::FOLDER_OPEN,
        "Open Repository…",
        "Ctrl+O"
      )
      .on_press_tx(crate::palette::pick_repo)
    )
    .child(
      action("landing-clone", &icons::PULL, "Clone Repository…", "")
        .on_press(|s: &mut State| s.open_clone())
    )
    .child(
      action("landing-new", &icons::FOLDER, "New Repository…", "")
        .on_press_tx(|s: &mut State, tx: &mut Tx| s.pick_new_repo(tx))
    );
  card = card.child(actions);
  // Only the recent repositories still on disk: a moved or deleted one would
  // just fail.
  let recent: Vec<&PathBuf> = s
    .recent
    .iter()
    .filter(|p| p.join(".git").exists())
    .take(8)
    .collect();
  if !recent.is_empty() {
    let mut list = col().key("landing-recent").w_full().gap(1.0);
    for p in recent {
      list = list.child(recent_row(p));
    }
    card = card
      .child(
        row()
          .w_full()
          .pt(16.0)
          .pb(2.0)
          .px(12.0)
          .child(style::label("Recent"))
      )
      .child(list);
  }
  style::scrolls(
    col()
      .key("landing")
      .w_full()
      .grow(1.0)
      .min_h(0.0)
      .scroll(rune::ScrollSpec::default())
      .child(col().w_full().min_h(560.0).center().py(32.0).child(card))
  )
}
