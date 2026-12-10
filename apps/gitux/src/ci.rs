//! The selected commit's CI, run by run: GitHub's check runs and statuses, or
//! the jobs of GitLab's pipeline for it. Shown in the commit's info, and
//! summed up in the history's CI mark's tooltip.

use gitux_forge_github::{CheckRun, CheckState};
use gitux_forge_gitlab::{Job, Status};
use rune::{El, col, row, text};

use crate::{State, style};

/// One check or job, the same for either forge.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Run {
  pub name: String,
  /// A GitLab job's stage.
  pub stage: Option<String>,
  pub state: CheckState,
  /// How it ended or where it is: "success", "skipped", "in progress"…
  pub detail: String,
  /// Seconds it ran, or had been running when read.
  pub elapsed: Option<i64>,
  pub url: Option<String>
}

impl Run {
  pub(crate) fn from_check(c: CheckRun, now: i64) -> Run {
    Run {
      elapsed: c.elapsed(now),
      name: c.name,
      stage: None,
      state: c.state,
      detail: c.detail,
      url: c.url
    }
  }

  pub(crate) fn from_job(j: Job) -> Run {
    let state = match j.status {
      Status::Success | Status::Skipped | Status::Manual => CheckState::Success,
      Status::Failed if j.allow_failure => CheckState::Success,
      Status::Pending | Status::Running => CheckState::Pending,
      Status::Failed | Status::Canceled => CheckState::Failure
    };
    let mut detail = j.status.label().to_lowercase();
    if j.status == Status::Failed && j.allow_failure {
      detail.push_str(", allowed");
    }
    Run {
      name: j.name,
      stage: Some(j.stage).filter(|s| !s.is_empty()),
      state,
      detail,
      elapsed: j.duration.map(|d| d.round() as i64),
      url: Some(j.web_url).filter(|u| !u.is_empty())
    }
  }
}

/// Which forge a commit's CI came from: links open through it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
  GitHub,
  GitLab
}

/// The selected commit's runs, or why they couldn't be read; `None` while
/// loading.
pub(crate) struct CommitCi {
  pub id: String,
  pub source: Source,
  pub runs: Option<Result<Vec<Run>, String>>,
  /// When the runs were last asked for; a reload keeps the old ones on show
  /// until the answer comes.
  pub asked: std::time::Instant
}

/// How often running checks are read again.
pub(crate) const RECHECK: std::time::Duration = std::time::Duration::from_secs(25);

impl CommitCi {
  fn new(id: String, source: Source, old: Option<CommitCi>) -> CommitCi {
    // Reading the same commit again keeps what it showed.
    let runs = old.filter(|o| o.id == id).and_then(|o| o.runs);
    CommitCi { id, source, runs, asked: std::time::Instant::now() }
  }

  /// Whether anything is still queued or running.
  pub(crate) fn running(&self) -> bool {
    matches!(&self.runs, Some(Ok(runs)) if runs.iter().any(|r| r.state == CheckState::Pending))
  }
}

/// "3 passed, 1 failed, 2 running", worst first; empty with no runs.
pub(crate) fn tally(runs: &[Run]) -> String {
  let count = |st| runs.iter().filter(|r| r.state == st).count();
  [
    (CheckState::Failure, "failed"),
    (CheckState::Pending, "running"),
    (CheckState::Success, "passed")
  ]
  .into_iter()
  .filter_map(|(st, word)| {
    let n = count(st);
    (n > 0).then(|| format!("{n} {word}"))
  })
  .collect::<Vec<_>>()
  .join(", ")
}

/// `42s`, `3m 05s`, `1h 02m`.
pub(crate) fn duration(secs: i64) -> String {
  match secs {
    s if s < 60 => format!("{s}s"),
    s if s < 3600 => format!("{}m {:02}s", s / 60, s % 60),
    s => format!("{}h {:02}m", s / 3600, (s % 3600) / 60)
  }
}

fn now() -> i64 {
  jiff::Timestamp::now().as_second()
}

impl State {
  /// Reads the selected commit's runs when a forge reported CI for it.
  pub(crate) fn load_ci(&mut self) {
    let Some(id) = self
      .selected
      .and_then(|i| self.commits.get(i))
      .map(|c| c.id.clone())
    else {
      self.ci = None;
      return;
    };
    if self.ci.as_ref().is_some_and(|c| c.id == id) {
      return;
    }
    self.reload_ci(id);
  }

  /// Reads commit `id`'s runs again, from whichever forge has CI for it.
  pub(crate) fn reload_ci(&mut self, id: String) {
    if self.forge.checks.contains_key(&id) &&
      let Some(c) = self.forge.client().cloned()
    {
      self.ci = Some(CommitCi::new(id.clone(), Source::GitHub, self.ci.take()));
      self.forge_job(move || {
        let runs = c
          .commit_runs(&id)
          .map(|rs| rs.into_iter().map(|r| Run::from_check(r, now())).collect())
          .map_err(|e| e.to_string());
        crate::forge::Msg::Runs(id, runs)
      });
      return;
    }
    if let Some(pipeline) = self.gitlab_pipeline_for(&id) {
      self.ci = Some(CommitCi::new(id.clone(), Source::GitLab, self.ci.take()));
      self.gitlab_load_jobs(id, pipeline);
      return;
    }
    self.ci = None;
  }

  /// A forge's answer for commit `id`; dropped when another is selected now.
  pub(crate) fn ci_loaded(&mut self, id: &str, runs: Result<Vec<Run>, String>) {
    let Some(source) = self.ci.as_ref().filter(|c| c.id == id).map(|c| c.source) else {
      return;
    };
    // The history's mark follows what the runs say now.
    if let Ok(list) = &runs &&
      let Some(state) = CheckState::rollup(list.iter().map(|r| r.state))
    {
      match source {
        Source::GitHub => {
          if let Some(mark) = self.forge.checks.get_mut(id) {
            *mark = state;
          }
        }
        Source::GitLab => self.gitlab_set_commit_status(id, state)
      }
    }
    if let Some(ci) = self.ci.as_mut() {
      ci.runs = Some(runs);
    }
  }

  /// Reads the shown commit's runs again when some were still running a
  /// while ago; whether it did. Called on the window's half-minute tick.
  pub(crate) fn recheck_ci(&mut self) -> bool {
    let Some(ci) = self.ci.as_ref() else {
      return false;
    };
    if !ci.running() || ci.asked.elapsed() < RECHECK {
      return false;
    }
    let id = ci.id.clone();
    self.reload_ci(id);
    true
  }

  /// The selected commit's runs, when they are commit `id`'s and loaded.
  pub(crate) fn ci_runs(&self, id: &str) -> Option<&[Run]> {
    match self.ci.as_ref().filter(|c| c.id == id)?.runs.as_ref()? {
      Ok(runs) => Some(runs),
      Err(_) => None
    }
  }

  fn open_ci_url(&mut self, url: &str) {
    match self.ci.as_ref().map(|c| c.source) {
      Some(Source::GitLab) => self.open_gitlab_url(url),
      _ => self.open_url(url)
    }
  }
}

/// The CI mark's tooltip: the rollup, then the tally once the commit's runs
/// are read.
pub(crate) fn tooltip(s: &State, id: &str, rollup: &str) -> String {
  match s.ci_runs(id).map(tally).filter(|t| !t.is_empty()) {
    Some(t) => format!("{rollup}: {t}"),
    None => rollup.to_string()
  }
}

fn run_row(r: &Run, i: usize) -> El {
  let (icon, ink) = crate::forge::check_look(r.state);
  let mut name = row().grow(1.0).min_w(0.0).gap(6.0).items_center();
  if let Some(stage) = &r.stage {
    name = name.child(
      text(stage.clone())
        .font(style::SMALL)
        .color(style::faint())
        .truncate()
        .max_w(90.0)
    );
  }
  name = name.child(
    text(r.name.clone())
      .font(style::BODY)
      .color(style::text())
      .truncate()
      .min_w(0.0)
      .shrink()
  );
  let mut line = row()
    .key(format!("ci-run:{i}"))
    .w_full()
    .h(style::ROW_H)
    .px(6.0)
    .gap(style::ICON_GAP)
    .items_center()
    .radius(style::ROW_R)
    .child(rune::icon(icon, 14.0).color(ink))
    .child(name)
    .child(
      text(r.detail.clone())
        .font(style::SMALL)
        .color(style::faint())
    );
  // Every row keeps the column, so the details line up.
  line = line.child(
    text(r.elapsed.map(duration).unwrap_or_default())
      .font(style::MONO_SMALL)
      .color(style::faint())
      .min_w(52.0)
      .align(rune::Align::End)
  );
  if let Some(url) = r.url.clone() {
    line = line
      .hover(style::raised())
      .help(format!("Open {url}"))
      .on_press(move |s: &mut State| s.open_ci_url(&url));
  }
  line
}

/// The commit's CI section for its info: a heading with the tally and a
/// refresh button, then one row per run. Nothing when no forge reported CI for
/// it.
pub(crate) fn section(s: &State, id: &str) -> Option<El> {
  let ci = s.ci.as_ref().filter(|c| c.id == id)?;
  let label = match &ci.runs {
    None => "Loading…".to_string(),
    Some(Err(e)) => e.clone(),
    Some(Ok(runs)) if runs.is_empty() => "No checks".into(),
    Some(Ok(runs)) => tally(runs)
  };
  let reload = id.to_string();
  let head = row()
    .w_full()
    .h(style::ROW_H)
    .gap(style::GUTTER)
    .items_center()
    .child(col().w(72.0).child(style::label("Checks")))
    .child(
      text(label)
        .font(style::BODY)
        .color(style::dim())
        .truncate()
        .min_w(0.0)
        .grow(1.0)
    )
    .child(
      row()
        .key("ci-reload")
        .w(22.0)
        .h(22.0)
        .justify_center()
        .items_center()
        .radius(style::ROW_R)
        .hover(style::raised())
        .help("Check again")
        .on_press(move |s: &mut State| s.reload_ci(reload.clone()))
        .child(rune::icon(&crate::icons::REFRESH, 13.0).color(style::dim()))
    );
  let mut list = col().key("ci-section").w_full().gap(1.0).child(head);
  if let Some(Ok(runs)) = &ci.runs {
    // Failures first, then what's running, then the rest, each by name.
    let mut order: Vec<(usize, &Run)> = runs.iter().enumerate().collect();
    order.sort_by(|(_, a), (_, b)| b.state.cmp(&a.state).then(a.name.cmp(&b.name)));
    for (i, r) in order {
      list = list.child(run_row(r, i));
    }
  }
  Some(list)
}

#[cfg(test)]
mod tests {
  use super::*;

  fn run(state: CheckState) -> Run {
    Run {
      name: "x".into(),
      stage: None,
      state,
      detail: String::new(),
      elapsed: None,
      url: None
    }
  }

  #[test]
  fn tallies_put_the_worst_first() {
    let runs = [
      run(CheckState::Success),
      run(CheckState::Pending),
      run(CheckState::Success),
      run(CheckState::Failure)
    ];
    assert_eq!(tally(&runs), "1 failed, 1 running, 2 passed");
    assert_eq!(tally(&[]), "");
  }

  #[test]
  fn durations_read_at_a_glance() {
    assert_eq!(duration(42), "42s");
    assert_eq!(duration(185), "3m 05s");
    assert_eq!(duration(3720), "1h 02m");
  }

  #[test]
  fn an_allowed_failure_does_not_fail_the_commit() {
    let job = Job {
      name: "lint".into(),
      stage: "test".into(),
      status: Status::Failed,
      allow_failure: true,
      duration: Some(12.4),
      ..Job::default()
    };
    let r = Run::from_job(job);
    assert_eq!(r.state, CheckState::Success);
    assert_eq!(r.detail, "failed, allowed");
    assert_eq!((r.stage.as_deref(), r.elapsed), (Some("test"), Some(12)));
  }
}
