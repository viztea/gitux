//! GitLab's pieces of the window: the Merge Requests and Issues sidebar
//! sections, the current branch's merge request in the toolbar, a merge
//! request's details in place of the commit panel, pipeline marks in the
//! history, "Open on GitLab" menu items and the Create Merge Request dialog.
//! The state and actions are in `gitlab`.

use gitux_forge_gitlab::{Job, MergeRequest, MergeRequestDetail, MrState, Status};
use rune::{Color, Cx, El, ScrollSpec, TextStyle, col, el, oklch, row, text, text_input, tok};
use rune_kit::{Button, ButtonVariant, Checkbox, Kit, MenuItem};

use crate::gitlab::Phase;
use crate::sidebar::{self, INSET};
use crate::style::{self, GUTTER, ICON_GAP, MenuGlyph, ROW_H};
use crate::{State, icons};

/// The forge's glyphs, drawn to `icons`' rules: 16 units, stroke 1, lines on
/// half units.
pub(crate) mod glyphs {
  use rune::Icon;

  macro_rules! glyph {
        ($name:ident, $id:literal, $body:literal) => {
            pub static $name: Icon = Icon {
                name: concat!("gitux-", $id),
                view: 16.0,
                body: concat!(
                    r#"<g fill="none" stroke="currentColor" stroke-width="1" stroke-linecap="round" stroke-linejoin="round">"#,
                    $body,
                    "</g>"
                ),
            };
        };
    }

  glyph!(
    MERGE_REQUEST,
    "merge-request",
    r#"<circle cx="4.5" cy="3.5" r="2"/><circle cx="4.5" cy="12.5" r="2"/><circle cx="12.5" cy="12.5" r="2"/><path d="M4.5 5.5v5"/><path d="M12.5 10.5v-4a2 2 0 0 0-2-2h-3"/><path d="M9 3l-1.5 1.5L9 6"/>"#
  );
  glyph!(
    ISSUE,
    "issue",
    r#"<circle cx="8.5" cy="8.5" r="6"/><circle cx="8.5" cy="8.5" r="1.5"/>"#
  );
  glyph!(
    PASSED,
    "status-passed",
    r#"<circle cx="8.5" cy="8.5" r="6"/><path d="M5.5 8.5l2 2 3.5-4"/>"#
  );
  glyph!(
    FAILED,
    "status-failed",
    r#"<circle cx="8.5" cy="8.5" r="6"/><path d="M6.5 6.5l4 4M10.5 6.5l-4 4"/>"#
  );
  glyph!(
    RUNNING,
    "status-running",
    r#"<circle cx="8.5" cy="8.5" r="6"/><path d="M8.5 5.5a3 3 0 0 1 0 6z"/>"#
  );
  glyph!(
    PENDING,
    "status-pending",
    r#"<circle cx="8.5" cy="8.5" r="6"/><path d="M8.5 5.5v3h2.5"/>"#
  );
  glyph!(
    CANCELED,
    "status-canceled",
    r#"<circle cx="8.5" cy="8.5" r="6"/><path d="M4.5 12.5l8-8"/>"#
  );
  glyph!(
    SKIPPED,
    "status-skipped",
    r#"<circle cx="8.5" cy="8.5" r="6"/><path d="M6.5 6l2.5 2.5-2.5 2.5"/><path d="M9.5 6l2.5 2.5-2.5 2.5"/>"#
  );
  glyph!(
    MANUAL,
    "status-manual",
    r#"<circle cx="8.5" cy="8.5" r="6"/><path d="M7.5 6v5l4-2.5z"/>"#
  );
}

/// A status's glyph and colour: green passed, red failed, amber running, greys
/// for the rest.
pub(crate) fn status_look(st: Status) -> (&'static rune::Icon, Color) {
  match st {
    Status::Success => (&glyphs::PASSED, oklch(0.72, 0.16, 150.0)),
    Status::Failed => (&glyphs::FAILED, style::danger()),
    Status::Running => (&glyphs::RUNNING, oklch(0.78, 0.15, 75.0)),
    Status::Pending => (&glyphs::PENDING, style::dim()),
    Status::Canceled => (&glyphs::CANCELED, style::faint()),
    Status::Skipped => (&glyphs::SKIPPED, style::faint()),
    Status::Manual => (&glyphs::MANUAL, style::dim())
  }
}

pub(crate) fn status_glyph(st: Status, size: f32) -> El {
  let (icon, color) = status_look(st);
  rune::icon(icon, size).color(color)
}

/// The pipeline mark before a commit's id in the history, when GitLab ran one
/// for it.
pub(crate) fn commit_status(s: &State, id: &str) -> Option<El> {
  let st = s.gitlab.commit_status(id)?;
  Some(
    status_glyph(st, 12.0)
      .key(format!("pipeline:{id}"))
      .help(crate::ci::tooltip(
        s,
        id,
        &format!("Pipeline {}", st.label().to_lowercase())
      ))
  )
}

/// "Open on GitLab" for a menu, when the repository is on GitLab: `close`
/// closes the menu.
pub(crate) fn open_item(url: Option<String>, close: fn(&mut State)) -> Option<MenuItem> {
  let url = url?;
  Some(
    MenuItem::new("Open on GitLab")
      .key("menu:gitlab-open")
      .glyph(&icons::OPEN)
      .on_select(move |s: &mut State| {
        close(s);
        s.open_gitlab_url(&url);
      })
  )
}

impl State {
  pub(crate) fn gitlab_commit_url(&self, id: &str) -> Option<String> {
    self.gitlab.project.as_ref().map(|p| p.commit_url(id))
  }

  pub(crate) fn gitlab_branch_url(&self, branch: &str) -> Option<String> {
    self.gitlab.project.as_ref().map(|p| p.branch_url(branch))
  }
}

/// A one-line note in a section: signing in, loading, an error, nothing open.
fn note(key: &str, label: String, help: Option<String>) -> El {
  let mut r = row()
    .key(key.to_string())
    .w_full()
    .h(ROW_H)
    .pl(INSET)
    .pr(GUTTER)
    .items_center()
    .child(
      text(label)
        .font(style::BODY)
        .color(style::faint())
        .truncate()
    );
  if let Some(h) = help {
    r = r.help(h);
  }
  r
}

fn mr_row(s: &State, mr: &MergeRequest) -> El {
  let iid = mr.iid;
  let on = s.gitlab.shown == Some(iid);
  let mut r = sidebar::line(
    format!("mr:{iid}"),
    0,
    None,
    Some(style::glyph(&glyphs::MERGE_REQUEST, style::faint()))
  )
  .help(format!(
    "!{iid} {}\n{} → {} · {}",
    mr.title, mr.source, mr.target, mr.author.name
  ))
  .on_press(move |s: &mut State| s.show_mr(iid))
  .on_double_press(move |s: &mut State| s.checkout_mr(iid))
  .child(sidebar::name(mr.title.clone(), on));
  if let Some(p) = &mr.pipeline {
    r = r.child(status_glyph(p.status, 12.0));
  }
  r = r.child(
    text(format!("!{iid}"))
      .font(style::MONO_SMALL)
      .color(style::faint())
  );
  if on { style::selected(r) } else { r }
}

/// The Merge Requests section, then Issues, while the repository is on GitLab.
pub(crate) fn section(s: &State, k: &Kit) -> El {
  let mut out = col().key("gitlab").w_full();
  let Some(project) = &s.gitlab.project else {
    return out;
  };
  let filtering = sidebar::filter(s).is_some();
  let o = &s.gitlab.overview;
  let mrs: Vec<&MergeRequest> = o
    .merge_requests
    .iter()
    .filter(|m| {
      sidebar::shows(s, &m.title) ||
        sidebar::shows(s, &m.source) ||
        sidebar::shows(s, &format!("!{}", m.iid))
    })
    .collect();
  if filtering && mrs.is_empty() {
    return out;
  }
  let mut trailing = row().gap(2.0).items_center().child(
    style::icon_button(&icons::FETCH, "Refresh from GitLab")
      .on_press(|s: &mut State| s.refresh_gitlab())
      .build(k)
      .key("gitlab-refresh")
  );
  if s.gitlab.ready() && s.head.is_some() {
    trailing = trailing.child(
      style::icon_button(
        &rune_kit::glyphs::PLUS,
        "New merge request from the current branch…"
      )
      .on_press(|s: &mut State| s.open_create_mr())
      .build(k)
      .key("mr-create")
    );
  }
  let (head, open) = sidebar::heading(s, "Merge Requests", mrs.len(), Some(trailing));
  out = out.child(head);
  if !(open || filtering) {
    return issues(s, out, k);
  }
  match &s.gitlab.phase {
    Phase::Off | Phase::Loading => out = out.child(note("gitlab-loading", "Loading…".into(), None)),
    Phase::SignedOut => {
      let help = format!(
        "gitux uses the sign-in glab keeps for {}, or GITLAB_TOKEN. Run glab auth login in a \
         terminal, then click here or press F5.",
        project.hostname()
      );
      out = out.child(
        note(
          "gitlab-signin",
          "Sign in with glab auth login".into(),
          Some(help)
        )
        .hover(style::raised())
        .on_press(|s: &mut State| s.retry_gitlab())
      );
    }
    Phase::Failed(e) => {
      out = out.child(
        note(
          "gitlab-error",
          "Couldn't reach GitLab".into(),
          Some(format!("{e}\nClick to try again."))
        )
        .hover(style::raised())
        .on_press(|s: &mut State| s.refresh_gitlab())
      )
    }
    Phase::Ready if mrs.is_empty() => {
      out = out.child(note("mr-none", "No open merge requests".into(), None))
    }
    Phase::Ready => {
      for mr in mrs {
        out = out.child(mr_row(s, mr));
      }
    }
  }
  issues(s, out, k)
}

/// The open issues, each opening on GitLab.
fn issues(s: &State, mut out: El, _k: &Kit) -> El {
  if !s.gitlab.ready() || s.gitlab.overview.issues.is_empty() {
    return out;
  }
  let filtering = sidebar::filter(s).is_some();
  let list: Vec<_> = s
    .gitlab
    .overview
    .issues
    .iter()
    .filter(|i| sidebar::shows(s, &i.title) || sidebar::shows(s, &format!("#{}", i.iid)))
    .collect();
  if filtering && list.is_empty() {
    return out;
  }
  let (head, open) = sidebar::heading(s, "Issues", list.len(), None);
  out = out.child(head);
  for issue in list.into_iter().filter(|_| open || filtering) {
    let url = issue.web_url.clone();
    let mut r = sidebar::line(
      format!("issue:{}", issue.iid),
      0,
      None,
      Some(style::glyph(&glyphs::ISSUE, style::faint()))
    )
    .help(format!(
      "#{} {} · {}\nClick to open on GitLab",
      issue.iid, issue.title, issue.author.name
    ))
    .on_press(move |s: &mut State| s.open_gitlab_url(&url))
    .child(sidebar::name(issue.title.clone(), false));
    if let Some(l) = issue.labels.first() {
      r = r.child(
        text(l.clone())
          .font(style::SMALL)
          .color(style::faint())
          .truncate()
          .max_w(70.0)
      );
    }
    out = out.child(
      r.child(
        text(format!("#{}", issue.iid))
          .font(style::MONO_SMALL)
          .color(style::faint())
      )
    );
  }
  out
}

/// The current branch's merge request and pipeline in the toolbar, or a button
/// to open one.
pub(crate) fn toolbar(s: &State) -> Option<El> {
  if !s.gitlab.ready() {
    return None;
  }
  let head = s.head.as_deref()?;
  let chip = || {
    row()
      .h(26.0)
      .px(8.0)
      .gap(6.0)
      .items_center()
      .radius(4.0)
      .hover(style::raised())
      .press(style::line())
      .paint_contained_self()
  };
  if let Some(mr) = s.current_mr() {
    let iid = mr.iid;
    let mut help = format!("!{iid} {}", mr.title);
    let mut c = chip()
      .key("toolbar-mr")
      .child(style::glyph(
        &glyphs::MERGE_REQUEST,
        if s.gitlab.shown == Some(iid) {
          style::text()
        } else {
          style::dim()
        }
      ))
      .child(
        text(format!("!{iid}"))
          .font(style::BODY)
          .color(style::dim())
      );
    if let Some(p) = &mr.pipeline {
      help.push_str(&format!("\nPipeline {}", p.status.label().to_lowercase()));
      c = c.child(status_glyph(p.status, 14.0).key("toolbar-mr-status"));
    }
    if s.gitlab.shown == Some(iid) {
      c = c.fill(style::raised());
    }
    return Some(c.help(help).on_press(move |s: &mut State| s.show_mr(iid)));
  }
  let mut out = row().gap(2.0).items_center();
  if let Some(p) = s.gitlab.overview.pipeline_for_branch(head) {
    let url = p.web_url.clone();
    out = out.child(
      chip()
        .key("toolbar-pipeline")
        .px(5.0)
        .help(format!(
          "Pipeline on {head}: {}",
          p.status.label().to_lowercase()
        ))
        .on_press(move |s: &mut State| s.open_gitlab_url(&url))
        .child(status_glyph(p.status, style::ICON))
    );
  }
  if head != s.gitlab.overview.project.default_branch {
    out = out.child(
      chip()
        .key("toolbar-mr-create")
        .help(format!("Open a merge request from {head}…"))
        .on_press(|s: &mut State| s.open_create_mr())
        .child(style::glyph(&glyphs::MERGE_REQUEST, style::dim()))
        .child(text("Merge Request").font(style::BODY).color(style::dim()))
    );
  }
  Some(out)
}

/// The merge request panel under the history, in place of the commit panel.
pub(crate) fn panel(split: El, s: &State, cx: &mut Cx<State>, t: &tok::Theme) -> El {
  split
    .child(crate::layout::grip(crate::layout::Pane::Detail))
    .child(
      col()
        .key("mr-panel")
        .w_full()
        .h(s.widths.get(crate::layout::Pane::Detail))
        .shrink()
        .child(view(s, cx, t).grow(1.0).min_h(0.0))
    )
}

fn strip(s: &State, iid: u64, mr: Option<&MergeRequest>, k: &Kit) -> El {
  let close = row()
    .key("mr-close")
    .size(22.0, 22.0)
    .center()
    .radius(4.0)
    .help("Close merge request")
    .hover(style::raised())
    .paint_contained_self()
    .child(rune::icon(&icons::CLOSE, style::ICON).color(style::dim()))
    .on_press(|s: &mut State| s.close_mr());
  let mut r = row()
    .key("mr-strip")
    .w_full()
    .h(30.0)
    .px(4.0)
    .gap(6.0)
    .items_center()
    .child(close)
    .child(style::glyph(&glyphs::MERGE_REQUEST, style::dim()))
    .child(
      text(format!("!{iid}"))
        .font(style::MONO)
        .color(style::faint())
    );
  let Some(mr) = mr else {
    return r.child(el().grow(1.0));
  };
  let state = if mr.draft && mr.state == MrState::Open {
    "Draft"
  } else {
    mr.state.label()
  };
  r = r
    .child(
      text(mr.title.clone())
        .font(style::BODY)
        .color(style::text())
        .truncate()
        .min_w(0.0)
        .shrink()
    )
    .child(
      row()
        .h(18.0)
        .px(6.0)
        .radius(3.0)
        .items_center()
        .fill(style::raised())
        .child(text(state).font(style::SMALL).color(style::dim()))
    )
    .child(el().grow(1.0));
  let on_branch = s.head.as_deref() == Some(mr.source.as_str()) && !mr.from_fork;
  let checkout = Button::new(if s.gitlab.checking_out {
    "Checking Out…"
  } else {
    "Check Out"
  })
  .icon(&icons::CHECKOUT)
  .variant(ButtonVariant::Ghost)
  .on_press(move |s: &mut State| s.checkout_mr(iid))
  .build(k)
  .key("mr-checkout")
  .help(if mr.from_fork {
    format!("Fetch the fork's branch into mr/{iid} and check it out")
  } else {
    format!("Fetch {} and check it out", mr.source)
  });
  if !on_branch {
    r = r.child(checkout);
  }
  let url = mr.web_url.clone();
  r.child(
    Button::new("Open on GitLab")
      .icon(&icons::OPEN)
      .variant(ButtonVariant::Ghost)
      .on_press(move |s: &mut State| s.open_gitlab_url(&url))
      .build(k)
      .key("mr-open")
  )
}

fn heading(label: &str) -> El {
  row()
    .w_full()
    .h(ROW_H)
    .mt(4.0)
    .items_center()
    .child(style::label(label))
}

/// Who opened it, from where into where, and its description.
fn about(mr: &MergeRequest, t: &tok::Theme) -> El {
  let now = jiff::Timestamp::now().as_second();
  let branch = |b: &str| {
    row()
      .h(18.0)
      .px(5.0)
      .radius(3.0)
      .items_center()
      .fill(style::raised())
      .child(
        text(b.to_string())
          .font(style::MONO_SMALL)
          .color(style::text())
      )
  };
  let mut c = col()
    .key("mr-about")
    .w_full()
    .padding(GUTTER)
    .gap(10.0)
    .child(
      row()
        .w_full()
        .gap(8.0)
        .items_center()
        .child(crate::history::avatar(&mr.author.name, 20.0))
        .child(
          text(mr.author.name.clone())
            .font(style::STRONG)
            .color(t.text)
        )
        .child(
          text(format!("@{}", mr.author.username))
            .font(style::BODY)
            .color(style::faint())
        )
        .child(el().grow(1.0))
        .child(
          text(format!(
            "updated {}",
            crate::file_view::relative_time(mr.updated, now)
          ))
          .font(style::BODY)
          .color(style::faint())
        )
    )
    .child(
      row()
        .w_full()
        .gap(ICON_GAP)
        .items_center()
        .child(text("Merges").font(style::BODY).color(style::dim()))
        .child(branch(&mr.source))
        .child(text("into").font(style::BODY).color(style::dim()))
        .child(branch(&mr.target))
        .child(if mr.from_fork {
          text("from a fork").font(style::BODY).color(style::faint())
        } else {
          el()
        })
    )
    .child(style::hline())
    .child(
      text(mr.title.clone())
        .font(TextStyle::new(14.0, 600.0).lh(20.0))
        .color(t.text)
        .w_full()
        .wrap()
    );
  c = if mr.description.trim().is_empty() {
    c.child(
      text("No description")
        .font(style::BODY)
        .color(style::faint())
    )
  } else {
    c.child(
      text(mr.description.trim().to_string())
        .font(TextStyle { line_height: 18.0, ..style::BODY })
        .color(style::dim())
        .w_full()
        .wrap()
    )
  };
  c
}

fn job_row(j: &Job) -> El {
  let url = j.web_url.clone();
  let mut r = row()
    .key(format!("job:{}", j.id))
    .w_full()
    .h(ROW_H)
    .px(GUTTER)
    .gap(ICON_GAP)
    .items_center()
    .hover(style::raised())
    .help(format!(
      "{}: {}{}\nClick to open on GitLab",
      j.name,
      j.status.label().to_lowercase(),
      if j.allow_failure {
        " (allowed to fail)"
      } else {
        ""
      }
    ))
    .on_press(move |s: &mut State| s.open_gitlab_url(&url))
    .child(status_glyph(j.status, style::ICON))
    .child(
      text(j.name.clone())
        .font(style::BODY)
        .color(style::text())
        .truncate()
        .min_w(0.0)
        .shrink()
        .grow(1.0)
    );
  if let Some(d) = j.duration {
    let d = d.round() as u64;
    let label = if d >= 60 {
      format!("{}m {}s", d / 60, d % 60)
    } else {
      format!("{d}s")
    };
    r = r.child(text(label).font(style::MONO_SMALL).color(style::faint()));
  }
  r
}

/// The pipeline and its jobs by stage, the approvals, then the commits.
fn checks(s: &State, d: &MergeRequestDetail) -> El {
  let mut c = col().key("mr-checks").w_full().pb(GUTTER);
  let pad = |e: El| col().w_full().px(GUTTER).child(e);
  c = c.child(pad(heading("Pipeline")));
  match &d.mr.pipeline {
    None => {
      c = c.child(pad(
        text("No pipeline").font(style::BODY).color(style::faint())
      ))
    }
    Some(p) => {
      let url = p.web_url.clone();
      c = c.child(
        row()
          .key("mr-pipeline")
          .w_full()
          .h(ROW_H)
          .px(GUTTER)
          .gap(ICON_GAP)
          .items_center()
          .hover(style::raised())
          .on_press(move |s: &mut State| s.open_gitlab_url(&url))
          .child(status_glyph(p.status, style::ICON))
          .child(
            text(p.status.label())
              .font(style::BODY)
              .color(style::text())
          )
          .child(
            text(format!("#{}", p.id))
              .font(style::MONO_SMALL)
              .color(style::faint())
          )
      );
      let mut stage = "";
      for j in &p.jobs {
        if j.stage != stage {
          stage = &j.stage;
          c = c.child(
            row()
              .w_full()
              .h(18.0)
              .pl(GUTTER + style::ICON + ICON_GAP)
              .items_end()
              .child(
                text(stage.to_string())
                  .font(style::SMALL)
                  .color(style::faint())
              )
          );
        }
        c = c.child(job_row(j));
      }
    }
  }
  c = c.child(pad(heading("Approvals")));
  let approvals = match &d.mr.approvals {
    None => text("Not available")
      .font(style::BODY)
      .color(style::faint()),
    Some(a) => {
      let who: Vec<&str> = a.by.iter().map(|u| u.name.as_str()).collect();
      let given = a.by.len();
      let mut line = if a.required > 0 {
        format!("{given} of {}", a.required)
      } else {
        format!("{given} given")
      };
      if a.approved && a.left == 0 {
        line.push_str(" · approved");
      } else if a.left > 0 {
        line.push_str(&format!(" · {} more needed", a.left));
      }
      if !who.is_empty() {
        line.push_str(&format!(" · {}", who.join(", ")));
      }
      text(line)
        .font(style::BODY)
        .color(style::dim())
        .w_full()
        .wrap()
    }
  };
  c = c.child(pad(approvals.key("mr-approvals")));
  c = c.child(pad(heading(&format!("Commits · {}", d.commits.len()))));
  for commit in &d.commits {
    let at = s.commits.iter().position(|x| x.id == commit.id);
    let mut r = row()
      .key(format!("mr-commit:{}", commit.id))
      .w_full()
      .h(ROW_H)
      .px(GUTTER)
      .gap(ICON_GAP)
      .items_center()
      .child(
        text(commit.id.chars().take(8).collect::<String>())
          .font(style::MONO)
          .color(if at.is_some() {
            style::accent()
          } else {
            style::faint()
          })
      )
      .child(
        text(commit.title.clone())
          .font(style::BODY)
          .color(style::dim())
          .truncate()
          .min_w(0.0)
          .shrink()
          .grow(1.0)
      );
    if let Some(i) = at {
      r = r
        .hover(style::raised())
        .help("Show in History")
        .on_press(move |s: &mut State| {
          s.close_mr();
          s.select(i);
        });
    }
    c = c.child(r);
  }
  c
}

fn scroller(e: El) -> El {
  style::scrolls(
    col()
      .grow(1.0)
      .min_h(0.0)
      .w_full()
      .scroll(ScrollSpec { stick_bottom: false })
      .child(e)
  )
}

pub(crate) fn view(s: &State, cx: &mut Cx<State>, t: &tok::Theme) -> El {
  let k = style::kit(cx.system_dark());
  let pane = col().key("mr-detail").w_full().min_h(0.0);
  let Some(iid) = s.gitlab.shown else {
    return pane;
  };
  let listed = s.gitlab.merge_request(iid);
  let (mr, detail) = match &s.gitlab.detail {
    Some(Ok(d)) => (Some(&d.mr), Some(d)),
    _ => (listed, None)
  };
  let pane = pane.child(strip(s, iid, mr, &k));
  let body = match (&s.gitlab.detail, mr) {
    (Some(Err(e)), _) => col()
      .grow(1.0)
      .w_full()
      .center()
      .padding(24.0)
      .child(text(e.clone()).font(style::BODY).color(t.text_secondary)),
    (_, Some(mr)) => {
      let right = match detail {
        Some(d) => scroller(checks(s, d)),
        None => col().grow(1.0).w_full().center().child(
          text("Loading pipeline and commits…")
            .font(style::BODY)
            .color(style::faint())
        )
      };
      row()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(style::island(
          col()
            .grow(1.0)
            .min_w(0.0)
            .self_stretch()
            .min_h(0.0)
            .child(scroller(about(mr, t)))
        ))
        .child(el().w(style::GAP))
        .child(style::island(
          col()
            .w(s.widths.get(crate::layout::Pane::Files))
            .self_stretch()
            .min_h(0.0)
            .child(right)
        ))
    }
    (_, None) => col().grow(1.0).w_full().center().child(
      text("Loading merge request…")
        .font(style::BODY)
        .color(style::faint())
    )
  };
  pane.child(body.grow(1.0).min_h(0.0))
}

/// The Create Merge Request dialog. It is the confirmation: nothing goes to
/// GitLab until its Create button is pressed.
pub(crate) fn create_dialog(s: &State, k: &Kit, layer: &mut Vec<El>) {
  let (Some(f), Some(project)) = (&s.gitlab.create, &s.gitlab.project) else {
    return;
  };
  use crate::modal::{Modal, Tone, button, disabled, field};
  let input = |i: usize, e: &rune::TextEdit, label: &str, placeholder: &str| {
    text_input(e, style::BODY)
      .key(format!("create-mr-field:{i}"))
      .label(label.to_string())
      .placeholder(placeholder.to_string(), style::faint())
      .color(style::text())
      .on_edit(move |s: &mut State| s.gitlab.form_field(i))
  };
  let description = text_input(&f.description, style::BODY)
    .key("create-mr-field:1")
    .label("Description")
    .placeholder("Description (Markdown)", style::faint())
    .color(style::text())
    .w_full()
    .on_edit(|s: &mut State| s.gitlab.form_field(1));
  let description = col()
    .w_full()
    .gap(6.0)
    .child(style::label("Description"))
    .child(
      col()
        .key("create-mr-description")
        .w_full()
        .h(120.0)
        .px(8.0)
        .py(6.0)
        .radius(5.0)
        .fill(style::bg())
        .border(1.0, style::edge())
        .on_press(|s: &mut State| {
          if let Some(f) = &mut s.gitlab.create {
            f.title.focused = false;
            f.target.focused = false;
            f.description.focused = true;
          }
        })
        .child(scroller(description))
    );
  let from = row()
    .w_full()
    .gap(ICON_GAP)
    .items_center()
    .child(text("From").font(style::BODY).color(style::dim()))
    .child(style::glyph(&icons::BRANCH, style::faint()))
    .child(
      text(f.source.clone())
        .font(style::MONO)
        .color(style::text())
        .truncate()
        .min_w(0.0)
        .shrink()
    );
  let draft = Checkbox::new(f.draft)
    .label("Mark as draft")
    .on_toggle(|s: &mut State| {
      if let Some(f) = &mut s.gitlab.create {
        f.draft = !f.draft;
      }
    })
    .build(k)
    .key("create-mr-draft");
  let remote = s
    .gitlab
    .remote
    .clone()
    .unwrap_or_else(|| "the remote".into());
  let problem = if !f.pushed {
    Some(format!(
      "{} isn't on {remote} yet. Push it first, then open the merge request.",
      f.source
    ))
  } else {
    f.error.clone()
  };
  let mut m = Modal::new(
    "create-mr",
    "New Merge Request",
    &glyphs::MERGE_REQUEST,
    |s| s.gitlab.create = None
  )
  .width(500.0)
  .description(format!(
    "This opens a merge request on {}/{}, where everyone with access to the project can see it. \
     Nothing is sent until you press Create.",
    project.host, project.path
  ))
  .child(from)
  .child(field(
    "Target branch",
    input(2, &f.target, "Target branch", "main")
  ))
  .child(field("Title", input(0, &f.title, "Title", "Title")))
  .child(description)
  .child(draft);
  if let Some(p) = problem {
    m = m.child(
      row()
        .key("create-mr-problem")
        .w_full()
        .gap(ICON_GAP)
        .items_start()
        .child(style::glyph(&icons::WARNING, style::danger()))
        .child(
          text(p)
            .font(style::BODY)
            .color(style::text())
            .w_full()
            .wrap()
            .grow(1.0)
            .min_w(0.0)
        )
    );
  }
  let go = if f.sending {
    disabled("create-mr-ok", "Creating…", Tone::Primary)
  } else if !f.pushed {
    disabled("create-mr-ok", "Create Merge Request", Tone::Primary)
  } else {
    button("create-mr-ok", "Create Merge Request", Tone::Primary)
      .on_press(|s: &mut State| s.submit_create_mr())
  };
  m.action(
    button("create-mr-cancel", "Cancel", Tone::Plain)
      .on_press(|s: &mut State| s.gitlab.create = None)
  )
  .action(go)
  .build(k, layer);
}
