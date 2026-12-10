//! The pull request panel under the history, in the commit panel's place: a
//! strip with its number, title and actions (Check Out, Open on GitHub); the
//! description on the left; its checks, reviews and commits on the right.

use gitux_forge_github::{PrCommit, PullRequestDetail, Review, ReviewState};
use rune::{El, ScrollSpec, col, el, oklch, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

use crate::forge::{NAME, check_icon};
use crate::style::{self, GUTTER, ICON_GAP, ROW_H};
use crate::{State, icons};

/// The panel, added under `split` with a grip that drags its height, as the
/// commit panel is.
pub(crate) fn panel(split: El, s: &State, k: &Kit) -> El {
  split
    .child(crate::layout::grip(crate::layout::Pane::Detail))
    .child(
      col()
        .key("pr-panel")
        .w_full()
        .h(s.widths.get(crate::layout::Pane::Detail))
        .shrink()
        .child(view(s, k).grow(1.0).min_h(0.0))
    )
}

fn strip(s: &State, n: u64, k: &Kit) -> El {
  let close = row()
    .key("pr-close")
    .size(22.0, 22.0)
    .center()
    .radius(4.0)
    .help("Close pull request (Esc)")
    .hover(style::raised())
    .paint_contained_self()
    .child(rune::icon(&icons::CLOSE, style::ICON).color(style::dim()))
    .on_press(|s: &mut State| s.close_pull_request());
  let pr = s.forge.find(n).or_else(|| {
    s.forge
      .detail
      .as_ref()
      .and_then(|(_, d)| d.as_ref().ok())
      .map(|d| &d.pr)
  });
  let mut r = row()
    .key("pr-strip")
    .w_full()
    .h(30.0)
    .pl(4.0)
    .pr(style::EDGE)
    .gap(ICON_GAP)
    .items_center()
    .child(close)
    .child(style::glyph(&icons::PULL_REQUEST, style::dim()))
    .child(
      text(format!("#{n}"))
        .font(style::MONO)
        .color(style::faint())
    );
  let Some(pr) = pr else {
    return r.child(el().grow(1.0));
  };
  r = r.child(
    text(pr.title.clone())
      .font(style::BODY)
      .color(style::text())
      .truncate()
      .min_w(0.0)
      .shrink()
  );
  if pr.draft {
    r = r.child(chip("Draft"));
  }
  if let Some(rs) = pr.review_state {
    r = r.child(chip(rs.label()));
  }
  r = r
    .child(
      text(format!("{} → {}", pr.head, pr.base))
        .font(style::MONO_SMALL)
        .color(style::faint())
        .truncate()
        .min_w(0.0)
        .shrink()
    )
    .child(el().grow(1.0));
  let busy = s.forge.checking_out == Some(n);
  let checkout = Button::new(if busy { "Checking Out…" } else { "Check Out" })
    .icon(&icons::CHECKOUT)
    .variant(ButtonVariant::Ghost)
    .on_press(move |s: &mut State| s.checkout_pull_request(n))
    .build(k)
    .key("pr-checkout")
    .help(format!("Fetch {} and check it out", pr.head));
  let url = pr.url.clone();
  let web = Button::new(format!("Open on {NAME}"))
    .icon(&icons::OPEN)
    .variant(ButtonVariant::Ghost)
    .on_press(move |s: &mut State| s.open_url(&url))
    .build(k)
    .key("pr-open-web");
  r.child(checkout.opacity(if busy { 0.45 } else { 1.0 }))
    .child(web)
}

/// A small outlined label.
fn chip(label: &str) -> El {
  row()
    .h(16.0)
    .px(5.0)
    .radius(3.0)
    .items_center()
    .fill(style::raised())
    .child(
      text(label.to_string())
        .font(style::SMALL)
        .color(style::dim())
    )
}

fn heading(label: &str, n: usize) -> El {
  row()
    .w_full()
    .h(style::STRIP_H)
    .px(GUTTER)
    .gap(ICON_GAP)
    .items_center()
    .fill(style::panel())
    .child(style::label(label))
    .child(style::count(n))
}

fn item(key: String, icon: El, label: String, trailing: String) -> El {
  row()
    .key(key)
    .w_full()
    .h(ROW_H)
    .px(GUTTER)
    .gap(ICON_GAP)
    .items_center()
    .child(el().w(style::ICON).h(ROW_H).center().child(icon))
    .child(
      text(label)
        .font(style::BODY)
        .color(style::text())
        .truncate()
        .min_w(0.0)
        .shrink()
        .grow(1.0)
    )
    .child(text(trailing).font(style::SMALL).color(style::faint()))
}

fn review_icon(r: &Review) -> El {
  let (icon, ink) = match r.state {
    ReviewState::Approved => (&icons::CI_PASS, oklch(0.72, 0.16, 150.0)),
    ReviewState::ChangesRequested => (&icons::CI_FAIL, style::danger()),
    ReviewState::ReviewRequired | ReviewState::Commented => (&icons::REVIEW, style::faint())
  };
  rune::icon(icon, 14.0).color(ink)
}

fn commit_row(s: &State, c: &PrCommit) -> El {
  let short: String = c.sha.chars().take(7).collect();
  let at = s.commits.iter().position(|x| x.id == c.sha);
  let mut r = row()
    .key(format!("pr-commit:{short}"))
    .w_full()
    .h(ROW_H)
    .px(GUTTER)
    .gap(ICON_GAP)
    .items_center()
    .child(text(short).font(style::MONO).color(if at.is_some() {
      style::accent()
    } else {
      style::faint()
    }))
    .child(
      text(c.summary.clone())
        .font(style::BODY)
        .color(style::text())
        .truncate()
        .min_w(0.0)
        .shrink()
        .grow(1.0)
    )
    .child(
      text(c.author.clone())
        .font(style::SMALL)
        .color(style::faint())
        .truncate()
        .max_w(120.0)
    );
  // A commit the history has loaded selects there.
  if let Some(i) = at {
    r = r
      .hover(style::raised())
      .on_press(move |s: &mut State| s.select(i));
  }
  r
}

/// The checks, reviews and commits column's width.
const LISTS_W: f32 = 340.0;

fn sidebar_lists(s: &State, d: &PullRequestDetail) -> El {
  let mut list = col().w_full();
  list = list.child(heading("Checks", d.checks.len()));
  if d.checks.is_empty() {
    list = list.child(item(
      "pr-checks-none".into(),
      el(),
      "No checks".into(),
      String::new()
    ));
  }
  for c in &d.checks {
    let mut r = item(
      format!("pr-check:{}", c.name),
      check_icon(c.state, 14.0),
      c.name.clone(),
      c.detail.clone()
    );
    if let Some(url) = c.url.clone() {
      r = r
        .hover(style::raised())
        .help(format!("Open {url}"))
        .on_press(move |s: &mut State| s.open_url(&url));
    }
    list = list.child(r);
  }
  list = list.child(heading("Reviews", d.reviews.len()));
  if d.reviews.is_empty() {
    list = list.child(item(
      "pr-reviews-none".into(),
      el(),
      "No reviews yet".into(),
      String::new()
    ));
  }
  for r in &d.reviews {
    list = list.child(item(
      format!("pr-review:{}", r.author),
      review_icon(r),
      r.author.clone(),
      r.state.label().into()
    ));
  }
  list = list.child(heading("Commits", d.commits.len()));
  for c in &d.commits {
    list = list.child(commit_row(s, c));
  }
  col()
    .w(LISTS_W)
    .self_stretch()
    .min_h(0.0)
    .child(style::scrolls(
      col()
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .scroll(ScrollSpec { stick_bottom: false })
        .child(list)
    ))
}

fn description(d: &PullRequestDetail) -> El {
  let body = d.body.trim();
  let content = if body.is_empty() {
    text("No description")
      .font(style::BODY)
      .color(style::faint())
  } else {
    text(body.to_string())
      .font(rune::TextStyle { line_height: 18.0, ..style::BODY })
      .color(style::dim())
      .w_full()
      .wrap()
  };
  let c = col()
    .key("pr-body")
    .w_full()
    .min_w(0.0)
    .padding(GUTTER)
    .gap(GUTTER)
    .child(
      row()
        .gap(ICON_GAP)
        .items_center()
        .child(crate::history::avatar(&d.pr.author, 16.0))
        .child(
          text(d.pr.author.clone())
            .font(style::BODY)
            .color(style::text())
        )
    )
    .child(content);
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

pub(crate) fn view(s: &State, k: &Kit) -> El {
  let pane = col().key("pr-detail").w_full().min_h(0.0);
  let Some(n) = s.forge.open else { return pane };
  let pane = pane.child(strip(s, n, k));
  let message = |m: String| {
    style::island(
      col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .center()
        .child(text(m).font(style::BODY).color(style::faint()))
    )
  };
  match &s.forge.detail {
    Some((m, Ok(d))) if *m == n => pane.child(
      row()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(style::GAP)
        .child(style::island(description(d)))
        .child(style::island(sidebar_lists(s, d)))
    ),
    Some((m, Err(e))) if *m == n => pane.child(message(e.clone())),
    _ => pane.child(message(format!("Loading #{n}…")))
  }
}
