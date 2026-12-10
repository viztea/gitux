//! gitux's preferences: a typed [`Settings`] saved as TOML to
//! `$XDG_CONFIG_HOME/gitux/settings.toml` (beside the `tabs` and `recent`
//! files), read once at startup and written back on every change. Every field
//! has a default, so a missing file, a partial one or one from an older gitux
//! all load; a file that doesn't parse is moved aside to `settings.toml.bad`
//! and the defaults are used.
//!
//! Change settings through [`State::change_settings`]: it saves the file and
//! applies what changed (rebuilding the diff, swapping the git program,
//! starting or stopping the watcher). The Settings dialog is in [`view`]; see
//! there for how a module adds its own section.
//!
//! A module that keeps settings of its own doesn't have to touch [`Settings`]:
//! any table this build doesn't know (`[github]`, say) is kept in
//! [`Settings::extra`] and written back as it was. Read and write one with
//! [`Settings::section`] and [`Settings::set_section`]:
//!
//! ```ignore
//! #[derive(Default, Serialize, Deserialize)]
//! #[serde(default)]
//! struct GitHub { token_helper: String }
//! let gh: GitHub = s.settings.section("github");
//! s.change_settings(|st| st.set_section("github", &GitHub { token_helper: "gh".into() }));
//! ```

pub(crate) mod view;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::State;

/// The window's zoom range, in percent.
pub const ZOOM_MIN: u32 = 70;
pub const ZOOM_MAX: u32 = 200;

/// `settings.toml` in gitux's config folder (`~/.config/gitux` on Linux,
/// `%APPDATA%\gitux` on Windows).
pub fn path() -> Option<PathBuf> {
  crate::repos::path().and_then(|p| p.parent().map(|d| d.join("settings.toml")))
}

/// Everything the Settings dialog edits, one table per section.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
  pub general: General,
  pub appearance: Appearance,
  pub git: GitPrefs,
  pub diff: DiffPrefs,
  pub commit: CommitPrefs,
  pub keyboard: Keyboard,
  pub advanced: Advanced,
  /// Tables this build doesn't know, kept and written back untouched (see the
  /// module).
  #[serde(flatten)]
  pub extra: toml::Table
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct General {
  /// Reopen the last session's tabs at start.
  pub reopen_tabs: bool,
  /// Ask before discarding changes.
  pub confirm_discard: bool,
  /// Ask before dropping a stash.
  pub confirm_drop_stash: bool,
  /// Ask before a force push.
  pub confirm_force_push: bool,
  /// Where Open Repository's folder picker starts; empty for the picker's own
  /// default.
  pub repository_folder: String,
  /// Opens a file: `{}` stands for its path, else the path goes last. Empty
  /// uses the desktop's app for the file.
  pub editor: String,
  /// Opens a terminal in the repository; `{}` stands for its folder. Empty
  /// tries `$TERMINAL` and the usual terminals.
  pub terminal: String,
  /// Shows the repository's folder; empty uses the desktop's file manager.
  pub file_manager: String
}

impl Default for General {
  fn default() -> Self {
    General {
      reopen_tabs: true,
      confirm_discard: true,
      confirm_drop_stash: true,
      confirm_force_push: true,
      repository_folder: String::new(),
      editor: String::new(),
      terminal: String::new(),
      file_manager: String::new()
    }
  }
}

/// How the history writes when a commit was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DateFormat {
  /// `8 Dec 2026, 09:30`.
  #[default]
  Absolute,
  /// `3 hours ago`.
  Relative
}

/// The history's row height.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Density {
  /// 18 points, as Fork's.
  #[default]
  Compact,
  /// 22 points, as the app's other lists.
  Comfortable
}

impl Density {
  pub fn row_height(self) -> f32 {
    match self {
      Density::Compact => 18.0,
      Density::Comfortable => 22.0
    }
  }
}

/// Which of the sidebar's sections show.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SidebarSections {
  pub remotes: bool,
  pub tags: bool,
  pub stashes: bool,
  pub worktrees: bool,
  pub submodules: bool
}

impl Default for SidebarSections {
  fn default() -> Self {
    SidebarSections {
      remotes: true,
      tags: true,
      stashes: true,
      worktrees: true,
      submodules: true
    }
  }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
  /// The whole window's zoom, in percent: text, icons, rows and gaps alike.
  pub zoom: u32,
  /// The diff's font family; empty for the system's monospace.
  pub code_font: String,
  /// The diff's font size in points.
  pub code_size: f32,
  pub date_format: DateFormat,
  /// Authors' initials in a coloured disc before their names.
  pub avatars: bool,
  /// Width of one lane of the history's graph, in points.
  pub lane_width: f32,
  pub density: Density,
  pub sidebar: SidebarSections
}

impl Default for Appearance {
  fn default() -> Self {
    Appearance {
      zoom: 100,
      code_font: String::new(),
      code_size: 11.5,
      date_format: DateFormat::Absolute,
      avatars: true,
      lane_width: 14.0,
      density: Density::Compact,
      sidebar: SidebarSections::default()
    }
  }
}

/// How Pull brings in the upstream's commits by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PullMode {
  #[default]
  Merge,
  Rebase
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GitPrefs {
  /// The Pull popover's starting choice.
  pub pull_mode: PullMode,
  /// The Pull popover's starting autostash choice.
  pub autostash: bool,
  /// Fetch every remote when a repository opens.
  pub fetch_on_open: bool,
  /// Fetch every remote this often while the window is open; 0 never.
  pub auto_fetch_minutes: u32,
  /// Fetching prunes remote branches deleted on the remote.
  pub prune: bool,
  /// Reach HTTP(S) remotes over SSH (`git@host:path`), leaving their URLs as
  /// they are.
  pub prefer_ssh: bool,
  /// Hostnames of self-hosted GitLab servers, besides the ones `glab` knows and
  /// any with "gitlab" in their name. `remote-host=web-host` names a server
  /// whose remotes use another hostname than its web pages.
  pub gitlab_hosts: Vec<String>
}

/// One hostname as written: any scheme, user, path or trailing slash left
/// off, lowercased.
fn bare_host(w: &str) -> String {
  let w = w.trim();
  let w = w.split_once("://").map_or(w, |(_, rest)| rest);
  let w = w.split('/').next().unwrap_or_default();
  w.rsplit('@').next().unwrap_or_default().to_lowercase()
}

/// The hostnames in `text`: split on commas and spaces, each written as
/// [`bare_host`] makes it, each once. `a=b` (or `a = b`) keeps both sides.
pub fn parse_hosts(text: &str) -> Vec<String> {
  // `a = b` and `a => b` join into one word first.
  let text = text.replace("=>", "=");
  let text = text.split('=').map(str::trim).collect::<Vec<_>>().join("=");
  let mut out: Vec<String> = Vec::new();
  for word in text.split(|c: char| c == ',' || c.is_whitespace()) {
    let w = match word.split_once('=') {
      Some((from, to)) => {
        let (from, to) = (bare_host(from), bare_host(to));
        match (from.is_empty(), to.is_empty()) {
          (false, false) if from != to => format!("{from}={to}"),
          (_, false) => to,
          (false, true) => from,
          (true, true) => String::new()
        }
      }
      None => bare_host(word)
    };
    if !w.is_empty() && !out.contains(&w) {
      out.push(w);
    }
  }
  out
}

/// The GitLab servers in `hosts` as (web hosts, remote-host → web-host
/// aliases).
pub fn gitlab_servers(hosts: &[String]) -> (Vec<String>, Vec<(String, String)>) {
  let mut web = Vec::new();
  let mut aliases = Vec::new();
  for h in hosts {
    match h.split_once('=') {
      Some((from, to)) => {
        web.push(to.to_string());
        aliases.push((from.to_string(), to.to_string()));
      }
      None => web.push(h.clone())
    }
  }
  (web, aliases)
}

impl Default for GitPrefs {
  fn default() -> Self {
    GitPrefs {
      pull_mode: PullMode::Merge,
      autostash: false,
      fetch_on_open: false,
      auto_fetch_minutes: 0,
      prune: true,
      prefer_ssh: false,
      gitlab_hosts: Vec::new()
    }
  }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiffPrefs {
  /// Unchanged lines kept around each change.
  pub context: u32,
  /// Ignore whitespace at the start and end of lines.
  pub ignore_whitespace: bool,
  /// Wrap long lines instead of scrolling sideways.
  pub wrap: bool,
  /// Tint the changed words inside a changed line.
  pub word_diff: bool,
  /// Mark tabs and trailing spaces.
  pub show_whitespace: bool
}

impl Default for DiffPrefs {
  fn default() -> Self {
    DiffPrefs {
      context: 3,
      ignore_whitespace: false,
      wrap: false,
      word_diff: true,
      show_whitespace: false
    }
  }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CommitPrefs {
  /// The summary's length past which its counter turns amber.
  pub summary_guide: u32,
  /// Hard-wrap the description at this column when committing; 0 leaves it as
  /// typed.
  pub body_wrap: u32
}

impl Default for CommitPrefs {
  fn default() -> Self {
    CommitPrefs { summary_guide: 72, body_wrap: 0 }
  }
}

/// Shortcuts the user rebound: a command's id to a chord spec ("mod+shift+f"),
/// or "none".
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Keyboard {
  pub bindings: BTreeMap<String, String>
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Advanced {
  /// The git program to run; empty for `git` on the `PATH`.
  pub git_program: String,
  /// Watch the working tree and reread it when files change.
  pub watch: bool
}

impl Default for Advanced {
  fn default() -> Self {
    Advanced { git_program: String::new(), watch: true }
  }
}

impl Settings {
  /// The settings in `text`, kept within range.
  pub fn from_toml(text: &str) -> Result<Settings, String> {
    let mut s: Settings = toml::from_str(text).map_err(|e| e.to_string())?;
    s.sanitize();
    Ok(s)
  }

  pub fn to_toml(&self) -> String {
    toml::to_string_pretty(self).unwrap_or_default()
  }

  /// The settings saved at `path`; the defaults when there is no file. A file
  /// that doesn't parse is moved to `<path>.bad` and the second value says so.
  pub fn load(path: &Path) -> (Settings, Option<String>) {
    let Ok(text) = std::fs::read_to_string(path) else {
      return (Settings::default(), None);
    };
    match Settings::from_toml(&text) {
      Ok(s) => (s, None),
      Err(e) => {
        let bad = path.with_extension("toml.bad");
        std::fs::rename(path, &bad).ok();
        let msg = format!(
          "{} couldn't be read, so the defaults are used (it was moved to {}): {e}",
          path.display(),
          bad.display()
        );
        (Settings::default(), Some(msg))
      }
    }
  }

  /// Writes the settings to `path`, through a temporary file so a crash never
  /// leaves half.
  pub fn save(&self, path: &Path) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
      std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, self.to_toml())?;
    std::fs::rename(&tmp, path)
  }

  /// Pulls numbers back into range and drops bindings that don't parse.
  pub fn sanitize(&mut self) {
    let a = &mut self.appearance;
    a.zoom = a.zoom.clamp(ZOOM_MIN, ZOOM_MAX);
    a.code_size = if a.code_size.is_finite() {
      a.code_size.clamp(8.0, 24.0)
    } else {
      11.5
    };
    a.lane_width = if a.lane_width.is_finite() {
      a.lane_width.clamp(8.0, 28.0).round()
    } else {
      14.0
    };
    self.diff.context = self.diff.context.min(1000);
    self.git.auto_fetch_minutes = self.git.auto_fetch_minutes.min(24 * 60);
    self.commit.summary_guide = self.commit.summary_guide.clamp(20, 200);
    self.commit.body_wrap = if self.commit.body_wrap == 0 {
      0
    } else {
      self.commit.body_wrap.clamp(40, 200)
    };
    self
      .keyboard
      .bindings
      .retain(|_, spec| spec == "none" || rune::Chord::parse(spec).is_ok());
  }

  /// Another module's table `name`, or its defaults.
  #[allow(dead_code)]
  pub fn section<T: DeserializeOwned + Default>(&self, name: &str) -> T {
    self
      .extra
      .get(name)
      .cloned()
      .and_then(|v| v.try_into().ok())
      .unwrap_or_default()
  }

  /// Stores another module's table `name`.
  #[allow(dead_code)]
  pub fn set_section<T: Serialize>(&mut self, name: &str, value: &T) {
    if let Ok(v) = toml::Value::try_from(value) {
      self.extra.insert(name.to_string(), v);
    }
  }

  /// The git program to run, or `None` for `git` on the `PATH`.
  pub fn git_program(&self) -> Option<PathBuf> {
    let p = self.advanced.git_program.trim();
    (!p.is_empty()).then(|| PathBuf::from(p))
  }

  /// The shortcut for command `id`: the user's binding, else `default`.
  pub fn keys_for<'a>(&'a self, id: &str, default: Option<&'a str>) -> Option<&'a str> {
    match self.keyboard.bindings.get(id).map(String::as_str) {
      Some("none") => None,
      Some(spec) => Some(spec),
      None => default
    }
  }
}

/// The words of a command line, split on spaces; quotes keep spaces in.
pub fn split_command(line: &str) -> Vec<String> {
  let mut out = Vec::new();
  let mut word = String::new();
  let mut quote = None;
  let mut any = false;
  for c in line.chars() {
    match (quote, c) {
      (Some(q), c) if c == q => quote = None,
      (None, '"' | '\'') => {
        quote = Some(c);
        any = true;
      }
      (None, c) if c.is_whitespace() => {
        if any {
          out.push(std::mem::take(&mut word));
          any = false;
        }
      }
      (_, c) => {
        word.push(c);
        any = true;
      }
    }
  }
  if any {
    out.push(word);
  }
  out
}

/// `line` as a program and its arguments, `{}` replaced by `path`, or `path`
/// added last when `append` and there is no `{}`.
pub fn command_for(line: &str, path: &Path, append: bool) -> Option<(String, Vec<String>)> {
  let mut words = split_command(line);
  if words.is_empty() {
    return None;
  }
  let shown = path.display().to_string();
  let placeholder = words.iter().any(|w| w.contains("{}"));
  for w in &mut words {
    *w = w.replace("{}", &shown);
  }
  if append && !placeholder {
    words.push(shown);
  }
  let program = words.remove(0);
  Some((program, words))
}

/// Whether `program` is a file, or found on the `PATH`.
fn on_path(program: &str) -> bool {
  if program.contains('/') {
    return Path::new(program).is_file();
  }
  std::env::var_os("PATH")
    .map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
    .unwrap_or_default()
    .into_iter()
    .chain(crate::platform::tool_dirs())
    .any(|d| d.join(program).is_file())
}

/// Terminals tried, in order, when none is set and `$TERMINAL` isn't either.
const TERMINALS: [&str; 9] = [
  "x-terminal-emulator",
  "kgx",
  "gnome-terminal",
  "konsole",
  "ptyxis",
  "alacritty",
  "kitty",
  "foot",
  "xterm"
];

/// Starts `program` with `args` in `dir`, not waiting for it.
fn spawn(program: &str, args: &[String], dir: &Path) -> Result<(), String> {
  gitux_log::launch(
    gitux_log::Kind::Cli,
    std::process::Command::new(program)
      .args(args)
      .current_dir(dir)
      .stdin(std::process::Stdio::null())
  )
  .map_err(|e| format!("Couldn't run {program}: {e}"))
}

impl State {
  /// Changes the settings with `f`, then saves them and applies what changed.
  pub(crate) fn change_settings(&mut self, f: impl FnOnce(&mut Settings)) {
    let before = self.settings.clone();
    f(&mut self.settings);
    self.settings.sanitize();
    if self.settings == before {
      return;
    }
    if let Some(p) = &self.settings_path &&
      let Err(e) = self.settings.save(p)
    {
      self.notice = Some(format!(
        "Couldn't save the settings to {}: {e}",
        p.display()
      ));
    }
    self.settings_changed(&before);
  }

  /// Applies the difference between `before` and the current settings.
  fn settings_changed(&mut self, before: &Settings) {
    let now = self.settings.clone();
    if now.advanced.git_program != before.advanced.git_program {
      gitux_git::set_git_program(now.git_program());
    }
    if now.git.gitlab_hosts != before.git.gitlab_hosts {
      self.retry_gitlab();
    }
    if now.git.prefer_ssh != before.git.prefer_ssh {
      gitux_git::set_prefer_ssh(now.git.prefer_ssh);
    }
    if now.git != before.git {
      self.seed_from_settings();
    }
    if now.diff.context != before.diff.context ||
      now.diff.ignore_whitespace != before.diff.ignore_whitespace
    {
      self.diff.set_selection(None);
      self.file_view.diff.set_selection(None);
      self.rebuild_diff();
    }
    if now.diff.wrap != before.diff.wrap {
      let wrap = now.diff.wrap;
      self.diff.set_wrap(wrap);
      self.file_view.diff.set_wrap(wrap);
    }
    if now.advanced.watch != before.advanced.watch {
      if self.settings.advanced.watch {
        if let Some(w) = self.waker.clone() {
          self.watch(w);
        }
        self.refresh();
      } else {
        self.watcher = None;
        self.watch_setup = None;
        self.events = None;
      }
    }
  }

  /// Zooms the window by `step` percent (10 a step), or back to 100% when
  /// `step` is 0.
  pub(crate) fn zoom_by(&mut self, step: i32) {
    self.change_settings(|st| {
      let z = &mut st.appearance.zoom;
      *z = if step == 0 {
        100
      } else {
        z.saturating_add_signed(step * 10).clamp(ZOOM_MIN, ZOOM_MAX)
      };
    });
  }

  /// Fills this tab's remote options in from the settings: Pull's mode and
  /// autostash, Fetch's prune.
  pub(crate) fn seed_from_settings(&mut self) {
    let g = &self.settings.git;
    self.refs_ui.pull.rebase = g.pull_mode == PullMode::Rebase;
    self.refs_ui.pull.autostash = g.autostash;
    self.refs_ui.fetch.prune = g.prune;
  }

  /// Fetches every remote in the background, when there are remotes and nothing
  /// else runs.
  pub(crate) fn fetch_in_background(&mut self) {
    self.last_fetch = Some(Instant::now());
    if self.op.is_some() || self.refs_info.remotes.is_empty() {
      return;
    }
    self.start_job(gitux_git::RemoteJob::Fetch { remote: None, prune: self.settings.git.prune });
  }

  /// Fetches when the auto-fetch interval has passed since the last fetch;
  /// whether it did.
  pub(crate) fn auto_fetch(&mut self) -> bool {
    let minutes = self.settings.git.auto_fetch_minutes;
    if minutes == 0 || self.repo.is_none() || self.op.is_some() {
      return false;
    }
    let due = self
      .last_fetch
      .is_none_or(|t| t.elapsed().as_secs() >= u64::from(minutes) * 60);
    if due {
      self.fetch_in_background();
    }
    due && self.op.is_some()
  }

  /// Opens `path` (relative to the repository): a folder in the file manager, a
  /// file in the editor; either in the desktop's app for it when none is set.
  pub(crate) fn open_in_app(&mut self, path: &str) {
    let Some(root) = self.repo.as_ref().map(|r| r.root().to_path_buf()) else {
      return;
    };
    let full = root.join(path);
    if !full.exists() {
      self.notice = Some(format!("{path} isn't in the working tree"));
      return;
    }
    let g = &self.settings.general;
    let line = if full.is_dir() {
      &g.file_manager
    } else {
      &g.editor
    };
    let (program, args) = command_for(line, &full, true)
      .unwrap_or_else(|| crate::platform::opener(&full.display().to_string()));
    if let Err(e) = spawn(&program, &args, &root) {
      self.notice = Some(e);
    }
  }

  /// Opens a terminal in the repository's folder.
  pub(crate) fn open_terminal(&mut self) {
    let Some(root) = self.repo.as_ref().map(|r| r.root().to_path_buf()) else {
      return;
    };
    let line = self.settings.general.terminal.trim().to_string();
    let found = command_for(&line, &root, false).or_else(|| {
      let env = std::env::var("TERMINAL").ok().filter(|t| on_path(t.trim()));
      let name = env.or_else(|| TERMINALS.iter().find(|t| on_path(t)).map(|t| t.to_string()))?;
      Some((name, Vec::new()))
    });
    match found {
      Some((program, args)) => {
        if let Err(e) = spawn(&program, &args, &root) {
          self.notice = Some(e);
        }
      }
      None => self.notice = Some("No terminal found: set one in Settings › General.".into())
    }
  }

  /// Options for the folder picker that opens a repository: starting in the
  /// repository folder from the settings, when there is one.
  pub(crate) fn repo_picker_options(&self) -> rune::FileDialogOptions {
    let mut o = rune::FileDialogOptions::new();
    let dir = self.settings.general.repository_folder.trim();
    if !dir.is_empty() {
      o.directory = Some(expand_home(dir));
    }
    o
  }
}

/// `path` with a leading `~` written out as the home folder.
pub fn expand_home(path: &str) -> PathBuf {
  match (path.strip_prefix("~"), crate::platform::home()) {
    (Some(rest), Some(home))
      if rest.is_empty() || rest.starts_with('/') || rest.starts_with('\\') =>
    {
      home.join(rest.trim_start_matches(['/', '\\']))
    }
    _ => PathBuf::from(path)
  }
}

/// Hard-wraps `body` at `width` columns: long lines break at their last space
/// before the column. Lines that start with a space (code, quoted output) and
/// lines with no space to break at stay as they are; 0 leaves the whole body
/// alone.
pub fn wrap_body(body: &str, width: u32) -> String {
  if width == 0 {
    return body.to_string();
  }
  let width = width as usize;
  let mut out: Vec<String> = Vec::new();
  for line in body.lines() {
    if line.starts_with([' ', '\t']) || line.chars().count() <= width {
      out.push(line.to_string());
      continue;
    }
    let mut rest = line.to_string();
    while rest.chars().count() > width {
      let cut: String = rest.chars().take(width + 1).collect();
      let Some(at) = cut.rfind(' ').filter(|&i| i > 0) else {
        break;
      };
      out.push(rest[..at].trim_end().to_string());
      rest = rest[at..].trim_start().to_string();
    }
    out.push(rest);
  }
  out.join("\n")
}

#[cfg(test)]
mod host_tests {
  #[test]
  fn server_lists_take_hosts_however_they_are_written() {
    assert_eq!(
      super::parse_hosts(
        "https://Lab.vzt.gay/, git@git.example.org  lab.vzt.gay,,code.example.com/team"
      ),
      ["lab.vzt.gay", "git.example.org", "code.example.com"]
    );
    assert!(super::parse_hosts(" , ").is_empty());
    assert_eq!(
      super::parse_hosts("git.vzt.gay = https://lab.vzt.gay/, a.b=>c.d"),
      ["git.vzt.gay=lab.vzt.gay", "a.b=c.d"]
    );
    let (web, aliases) =
      super::gitlab_servers(&super::parse_hosts("x.org git.vzt.gay=lab.vzt.gay"));
    assert_eq!(web, ["x.org", "lab.vzt.gay"]);
    assert_eq!(
      aliases,
      [("git.vzt.gay".to_string(), "lab.vzt.gay".to_string())]
    );
  }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
  use super::*;

  fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gitux-settings-{name}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    dir
  }

  #[test]
  fn a_missing_file_gives_the_defaults() {
    let dir = scratch("missing");
    let (s, problem) = Settings::load(&dir.join("settings.toml"));
    assert_eq!(s, Settings::default());
    assert!(problem.is_none());
    assert!(s.general.reopen_tabs && s.general.confirm_discard && s.advanced.watch);
    assert_eq!((s.diff.context, s.commit.summary_guide), (3, 72));
  }

  #[test]
  fn settings_round_trip_through_the_file() {
    let dir = scratch("round-trip");
    let file = dir.join("gitux").join("settings.toml");
    let mut s = Settings::default();
    s.general.editor = "code --wait".into();
    s.appearance.date_format = DateFormat::Relative;
    s.appearance.sidebar.tags = false;
    s.git.pull_mode = PullMode::Rebase;
    s.git.auto_fetch_minutes = 15;
    s.diff.context = 10;
    s.commit.body_wrap = 72;
    s.keyboard
      .bindings
      .insert("remote.fetch".into(), "mod+alt+f".into());
    s.set_section(
      "github",
      &BTreeMap::from([("host".to_string(), "github.com".to_string())])
    );
    s.save(&file).unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
      text.contains("[diff]") && text.contains("date_format = \"relative\""),
      "readable TOML:\n{text}"
    );
    let (back, problem) = Settings::load(&file);
    assert!(problem.is_none());
    assert_eq!(back, s);
    let gh: BTreeMap<String, String> = back.section("github");
    assert_eq!(
      gh.get("host").map(String::as_str),
      Some("github.com"),
      "unknown tables are kept"
    );
    std::fs::remove_dir_all(&dir).ok();
  }

  #[test]
  fn a_partial_file_fills_in_the_rest_and_numbers_are_clamped() {
    let s = Settings::from_toml(
      "[diff]\ncontext = 5\n[appearance]\ncode_size = 99.0\n[keyboard.bindings]\n\"repo.refresh\" \
       = \"not a chord+++\"\n"
    )
    .unwrap();
    assert_eq!(s.diff.context, 5);
    assert!(s.diff.word_diff, "the rest of [diff] keeps its defaults");
    assert_eq!(s.general, General::default());
    assert_eq!(s.appearance.code_size, 24.0);
    assert!(
      s.keyboard.bindings.is_empty(),
      "a binding that doesn't parse is dropped"
    );
  }

  #[test]
  fn a_broken_file_is_moved_aside() {
    let dir = scratch("broken");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("settings.toml");
    std::fs::write(&file, "[diff\ncontext = ").unwrap();
    let (s, problem) = Settings::load(&file);
    assert_eq!(s, Settings::default());
    assert!(problem.is_some());
    assert!(!file.exists() && dir.join("settings.toml.bad").exists());
    std::fs::remove_dir_all(&dir).ok();
  }

  #[test]
  fn command_lines_split_and_take_the_path() {
    assert_eq!(
      split_command(r#"code --wait "my file""#),
      ["code", "--wait", "my file"]
    );
    let (p, a) = command_for("subl -n", Path::new("/r/a.txt"), true).unwrap();
    assert_eq!(
      (p.as_str(), a),
      ("subl", vec!["-n".to_string(), "/r/a.txt".to_string()])
    );
    let (p, a) = command_for("kitty --directory {}", Path::new("/r"), false).unwrap();
    assert_eq!(
      (p.as_str(), a),
      ("kitty", vec!["--directory".to_string(), "/r".to_string()])
    );
    assert!(command_for("  ", Path::new("/r"), true).is_none());
  }

  #[test]
  fn bodies_wrap_at_the_column() {
    let body = "one two three four five six\n  code stays long as it is here\nshort";
    assert_eq!(wrap_body(body, 0), body);
    assert_eq!(
      wrap_body(body, 10),
      "one two\nthree four\nfive six\n  code stays long as it is here\nshort"
    );
  }
}
