//! The Settings dialog, laid out as Fork's Preferences: the sections down the
//! left, the chosen one's form on the right, scrolling. It opens from the
//! toolbar's "⋯" menu, the palette's "Settings…" and Ctrl+, (`mod+comma`).
//!
//! # Adding a section
//!
//! The dialog lists [`SECTIONS`] in order. A module adds its own page with one
//! entry there:
//!
//! ```ignore
//! Section { id: "github", name: "GitHub", icon: &icons::REMOTE, view: crate::github::settings, fields: crate::github::FIELDS },
//! ```
//!
//! `view` builds the form from the helpers here ([`group`], [`item`],
//! [`check`], [`switch`], [`segmented`], [`stepper`], [`text_field`]); each
//! control changes the settings through [`State::change_settings`], which saves
//! them. A text field is described by a [`TextField`] (how to read its value
//! and how to store a new one) and listed in the section's `fields`, so a value
//! still being typed is stored when the dialog closes. The module keeps its
//! values in a table of its own with [`Settings::section`](super::Settings::section).

use std::collections::BTreeMap;

use gitux_git::ConfigScope;
use rune::{El, ScrollSpec, TextEdit, Tx, col, el, row, text, text_input};
use rune_kit::{Checkbox, Kit, SegmentedControl, Select, Switch};

use super::{DateFormat, Density, PullMode, Settings};
use crate::modal::{Modal, Tone, button};
use crate::style::{self, ICON_GAP};
use crate::{State, icons};

/// One page of the dialog.
pub(crate) struct Section {
  /// Stable: the sidebar row's key is `settings-section:<id>`.
  pub id: &'static str,
  pub name: &'static str,
  pub icon: &'static rune::Icon,
  /// The page's form.
  pub view: fn(&State, &Kit, &mut Vec<El>) -> El,
  /// The page's text fields, stored when the dialog closes.
  pub fields: &'static [TextField]
}

/// Every page, in order. Add a module's page here.
pub(crate) const SECTIONS: &[Section] = &[
  Section {
    id: "general",
    name: "General",
    icon: &icons::SETTINGS,
    view: general,
    fields: GENERAL_FIELDS
  },
  Section {
    id: "appearance",
    name: "Appearance",
    icon: &icons::APPEARANCE,
    view: appearance,
    fields: APPEARANCE_FIELDS
  },
  Section {
    id: "git",
    name: "Git",
    icon: &icons::BRANCH,
    view: git,
    fields: GIT_FIELDS
  },
  Section {
    id: "diff",
    name: "Diff",
    icon: &icons::SPLIT,
    view: diff,
    fields: &[]
  },
  Section {
    id: "commit",
    name: "Commit",
    icon: &icons::COMMIT,
    view: commit,
    fields: &[]
  },
  Section {
    id: "keyboard",
    name: "Keyboard",
    icon: &icons::KEYBOARD,
    view: keyboard,
    fields: &[]
  },
  Section {
    id: "advanced",
    name: "Advanced",
    icon: &icons::ADVANCED,
    view: advanced,
    fields: ADVANCED_FIELDS
  }
];

/// A text setting: its id (the field's key is `set:<id>`), the hint shown while
/// it is empty, how to read its value and how to store a new one.
pub(crate) struct TextField {
  pub id: &'static str,
  pub placeholder: &'static str,
  pub get: fn(&State) -> String,
  pub set: fn(&mut State, String)
}

/// Values the dialog reads from `git config` when it opens.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct GitConfig {
  pub name_global: String,
  pub email_global: String,
  pub name_repo: String,
  pub email_repo: String,
  pub default_branch: String,
  pub gpgsign: bool
}

/// The open dialog's state in `State::prefs`.
#[derive(Default)]
pub(crate) struct Dialog {
  /// The page showing.
  pub section: &'static str,
  /// Text fields being edited, by id; a field not here shows its stored value.
  pub edits: BTreeMap<String, TextEdit>,
  /// The select whose list is open.
  pub select: Option<&'static str>,
  pub config: GitConfig,
  /// What `--version` said of the git program, after Check.
  pub git_version: Option<Result<String, String>>
}

/// `~/.gitconfig`, or in tests a file of their own so they never touch the real
/// one.
pub(crate) fn global_scope() -> ConfigScope {
  if cfg!(test) {
    ConfigScope::File(
      std::env::temp_dir().join(format!("gitux-test-gitconfig-{}", std::process::id()))
    )
  } else {
    ConfigScope::Global
  }
}

fn read_config(root: Option<&std::path::Path>) -> GitConfig {
  let global = global_scope();
  let get = |scope: &ConfigScope, key: &str| gitux_git::config_get(scope, key).unwrap_or_default();
  let (name_repo, email_repo) = root
    .map(|root| {
      let scope = ConfigScope::Repo(root.to_path_buf());
      (get(&scope, "user.name"), get(&scope, "user.email"))
    })
    .unwrap_or_default();
  GitConfig {
    name_global: get(&global, "user.name"),
    email_global: get(&global, "user.email"),
    name_repo,
    email_repo,
    default_branch: get(&global, "init.defaultBranch"),
    gpgsign: matches!(
      get(&global, "commit.gpgsign").as_str(),
      "true" | "yes" | "on" | "1"
    )
  }
}

impl State {
  /// Opens the Settings dialog on `section`, or on the page it was last left
  /// on.
  pub(crate) fn open_settings(&mut self, section: Option<&'static str>) {
    self.actions_menu = false;
    self.palette.close();
    let section = section.or(self.prefs_section).unwrap_or(SECTIONS[0].id);
    self.prefs = Some(Dialog {
      section,
      config: GitConfig::default(),
      ..Dialog::default()
    });
    if self.repo.is_some() {
      self.request_git(
        Some(crate::git_requests::ReadKind::Config),
        |r| Ok(read_config(Some(r.root()))),
        |s, result| {
          if let (Some(dialog), Ok(config)) = (&mut s.prefs, result) {
            dialog.config = config;
          }
        }
      );
    } else if let Some(dialog) = &mut self.prefs {
      dialog.config = read_config(None);
    }
  }

  /// Stores any text still being typed and closes the dialog.
  pub(crate) fn close_settings(&mut self) {
    let ids: Vec<String> = self
      .prefs
      .as_ref()
      .map(|d| d.edits.keys().cloned().collect())
      .unwrap_or_default();
    for id in ids {
      self.commit_field(&id);
    }
    self.prefs_section = self.prefs.as_ref().map(|d| d.section);
    self.prefs = None;
  }

  /// Shows page `id`, storing what was typed on the page before.
  pub(crate) fn settings_page(&mut self, id: &'static str) {
    let ids: Vec<String> = self
      .prefs
      .as_ref()
      .map(|d| d.edits.keys().cloned().collect())
      .unwrap_or_default();
    for f in ids {
      self.commit_field(&f);
    }
    if let Some(d) = &mut self.prefs {
      d.section = id;
      d.edits.clear();
      d.select = None;
    }
  }

  /// Stores text field `id`'s text when it differs from the stored value.
  pub(crate) fn commit_field(&mut self, id: &str) {
    let Some(typed) = self
      .prefs
      .as_ref()
      .and_then(|d| d.edits.get(id))
      .map(|e| e.text.clone())
    else {
      return;
    };
    if let Some(cmd) = id.strip_prefix("key:") {
      self.bind_key(cmd, &typed);
      return;
    }
    let Some(field) = SECTIONS.iter().flat_map(|s| s.fields).find(|f| f.id == id) else {
      return;
    };
    if (field.get)(self) != typed {
      (field.set)(self, typed);
    }
  }

  /// Writes `key` = `value` to git's config, globally or for this repository,
  /// and keeps the dialog's copy in step; an empty value unsets it.
  fn set_git_config(&mut self, repo: bool, key: &str, value: &str) {
    let key = key.to_owned();
    let value = value.trim().to_owned();
    if self.repo.is_some() {
      let notification = key.clone();
      self.request_git(
        None,
        move |r| {
          let scope = if repo {
            ConfigScope::Repo(r.root().to_path_buf())
          } else {
            global_scope()
          };
          gitux_git::config_set(&scope, &key, &value)?;
          Ok(read_config(Some(r.root())))
        },
        move |s, result| match result {
          Ok(config) => {
            if let Some(dialog) = &mut s.prefs {
              dialog.config = config;
            }
          }
          Err(error) => s.notice = Some(format!("Couldn't set {notification}: {error}"))
        }
      );
    } else if !repo {
      match gitux_git::config_set(&global_scope(), &key, &value) {
        Ok(()) => {
          if let Some(dialog) = &mut self.prefs {
            dialog.config = read_config(None);
          }
        }
        Err(error) => self.notice = Some(format!("Couldn't set {key}: {error}"))
      }
    }
  }

  /// Binds command `id` to the chord `spec`: empty goes back to its default,
  /// "none" unbinds.
  fn bind_key(&mut self, id: &str, spec: &str) {
    let spec = spec.trim().to_lowercase();
    let Some(cmd) = crate::palette::commands().find(|c| c.id == id) else {
      return;
    };
    let current = self
      .settings
      .keys_for(id, cmd.keys)
      .unwrap_or("none")
      .to_string();
    if spec == current || (spec.is_empty() && !self.settings.keyboard.bindings.contains_key(id)) {
      return;
    }
    if !spec.is_empty() && spec != "none" && rune::Chord::parse(&spec).is_err() {
      self.notice = Some(format!(
        "“{spec}” isn't a shortcut gitux understands; try one like mod+shift+f."
      ));
      if let Some(d) = &mut self.prefs {
        d.edits.remove(&format!("key:{id}"));
      }
      return;
    }
    let default = cmd.keys.unwrap_or("none");
    let id = id.to_string();
    self.change_settings(|st| {
      if spec.is_empty() || spec == default {
        st.keyboard.bindings.remove(&id);
      } else {
        st.keyboard.bindings.insert(id.clone(), spec.clone());
      }
    });
    // Another command on the same chord would never run from the keyboard: say
    // so.
    let chord = rune::Chord::parse(&spec).ok();
    let clash = crate::palette::commands().filter(|c| c.id != id).find(|c| {
      self
        .settings
        .keys_for(c.id, c.keys)
        .and_then(|k| rune::Chord::parse(k).ok()) ==
        chord &&
        chord.is_some()
    });
    if let Some(other) = clash {
      self.notice = Some(format!(
        "{} is also the shortcut for “{}”.",
        crate::palette::chord_label(&spec),
        other.title
      ));
    }
  }
}

// The pages' text fields.

const GENERAL_FIELDS: &[TextField] = &[
  TextField {
    id: "general.repository_folder",
    placeholder: "~/code",
    get: |s| s.settings.general.repository_folder.clone(),
    set: |s, v| s.change_settings(|st| st.general.repository_folder = v.trim().to_string())
  },
  TextField {
    id: "general.editor",
    placeholder: "The desktop's app for the file",
    get: |s| s.settings.general.editor.clone(),
    set: |s, v| s.change_settings(|st| st.general.editor = v.trim().to_string())
  },
  TextField {
    id: "general.terminal",
    placeholder: "$TERMINAL, or the first terminal found",
    get: |s| s.settings.general.terminal.clone(),
    set: |s, v| s.change_settings(|st| st.general.terminal = v.trim().to_string())
  },
  TextField {
    id: "general.file_manager",
    placeholder: "The desktop's file manager",
    get: |s| s.settings.general.file_manager.clone(),
    set: |s, v| s.change_settings(|st| st.general.file_manager = v.trim().to_string())
  }
];

const APPEARANCE_FIELDS: &[TextField] = &[TextField {
  id: "appearance.code_font",
  placeholder: "The system's monospace",
  get: |s| s.settings.appearance.code_font.clone(),
  set: |s, v| s.change_settings(|st| st.appearance.code_font = v.trim().to_string())
}];

fn config_of(s: &State) -> GitConfig {
  s.prefs
    .as_ref()
    .map(|d| d.config.clone())
    .unwrap_or_default()
}

const GIT_FIELDS: &[TextField] = &[
  TextField {
    id: "git.name.global",
    placeholder: "Your Name",
    get: |s| config_of(s).name_global,
    set: |s, v| {
      s.set_git_config(false, "user.name", &v);
    }
  },
  TextField {
    id: "git.email.global",
    placeholder: "you@example.com",
    get: |s| config_of(s).email_global,
    set: |s, v| {
      s.set_git_config(false, "user.email", &v);
    }
  },
  TextField {
    id: "git.name.repo",
    placeholder: "The global name",
    get: |s| config_of(s).name_repo,
    set: |s, v| {
      s.set_git_config(true, "user.name", &v);
    }
  },
  TextField {
    id: "git.email.repo",
    placeholder: "The global email",
    get: |s| config_of(s).email_repo,
    set: |s, v| {
      s.set_git_config(true, "user.email", &v);
    }
  },
  TextField {
    id: "git.gitlab_hosts",
    placeholder: "lab.example.com, git.example.org",
    get: |s| s.settings.git.gitlab_hosts.join(", "),
    set: |s, v| {
      s.change_settings(|st| st.git.gitlab_hosts = super::parse_hosts(&v));
    }
  },
  TextField {
    id: "git.default_branch",
    placeholder: "master",
    get: |s| config_of(s).default_branch,
    set: |s, v| {
      s.set_git_config(false, "init.defaultBranch", &v);
    }
  }
];

const ADVANCED_FIELDS: &[TextField] = &[TextField {
  id: "advanced.git_program",
  placeholder: "git, from the PATH",
  get: |s| s.settings.advanced.git_program.clone(),
  set: |s, v| {
    s.change_settings(|st| st.advanced.git_program = v.trim().to_string());
    if let Some(d) = &mut s.prefs {
      d.git_version = None;
    }
  }
}];

fn field(id: &str) -> &'static TextField {
  let found = SECTIONS.iter().flat_map(|s| s.fields).find(|f| f.id == id);
  found.unwrap_or(&GENERAL_FIELDS[0])
}

// The form's building blocks.

/// Room for the labels on the form's left.
const LABEL_W: f32 = 180.0;

/// A heading over a group of settings.
pub(crate) fn group(title: &str) -> El {
  col()
    .w_full()
    .pt(14.0)
    .pb(4.0)
    .gap(4.0)
    .child(
      text(title.to_string())
        .font(style::SMALL)
        .color(style::faint())
    )
    .child(style::hline())
}

/// A setting's row: its label on the left, the control on the right, and an
/// explanation under the control when there is one.
pub(crate) fn item(label: &str, help: Option<&str>, control: El) -> El {
  let mut right = col()
    .grow(1.0)
    .min_w(0.0)
    .gap(3.0)
    .child(row().w_full().min_h(26.0).items_center().child(control));
  if let Some(h) = help {
    right = right.child(
      text(h.to_string())
        .font(style::SMALL)
        .color(style::faint())
        .w_full()
        .wrap()
    );
  }
  row()
    .w_full()
    .py(3.0)
    .gap(12.0)
    .items_start()
    .child(
      row().w(LABEL_W).min_h(26.0).items_center().child(
        text(label.to_string())
          .font(style::BODY)
          .color(style::dim())
          .truncate()
      )
    )
    .child(right)
}

/// A checkbox that changes the settings with `f`; keyed `set:<id>`.
pub(crate) fn check(k: &Kit, id: &str, label: &str, on: bool, f: fn(&mut Settings)) -> El {
  Checkbox::new(on)
    .label(label)
    .on_toggle(move |s: &mut State| s.change_settings(f))
    .build(k)
    .key(format!("set:{id}"))
}

/// A switch that changes the settings with `f`; keyed `set:<id>`.
pub(crate) fn switch(k: &Kit, id: &str, on: bool, f: fn(&mut Settings)) -> El {
  Switch::new(on)
    .hide_label()
    .label(id.to_string())
    .on_toggle(move |s: &mut State| s.change_settings(f))
    .build(k)
    .key(format!("set:{id}"))
}

/// One of a few choices; `f` stores the one picked. Keyed `set:<id>`.
pub(crate) fn segmented(
  k: &Kit, id: &str, labels: &[&str], at: usize, f: fn(&mut Settings, usize)
) -> El {
  SegmentedControl::new(labels, Some(at))
    .label(id.to_string())
    .fit()
    .on_pick(move |s: &mut State, i, _| s.change_settings(|st| f(st, i)))
    .build(k)
    .key(format!("set:{id}"))
}

/// A number with − and + buttons either side (`set:<id>:dec`, `set:<id>:inc`).
pub(crate) fn stepper(
  id: &str, value: String, dec: fn(&mut Settings), inc: fn(&mut Settings)
) -> El {
  let b = |key: String, glyph: &'static rune::Icon, help: &str, f: fn(&mut Settings)| {
    row()
      .key(key)
      .size(24.0, 24.0)
      .center()
      .help(help.to_string())
      .hover(style::raised())
      .press(style::line())
      .child(rune::icon(glyph, style::ICON).color(style::dim()))
      .on_press(move |s: &mut State| s.change_settings(f))
  };
  row()
    .key(format!("set:{id}"))
    .h(26.0)
    .items_center()
    .radius(style::CONTROL_R)
    .fill(style::field())
    .clip_rounded(style::CONTROL_R)
    .child(b(format!("set:{id}:dec"), &icons::UNSTAGE, "Less", dec))
    .child(
      row().h_full().min_w(44.0).px(6.0).center().child(
        text(value)
          .key(format!("value:{id}"))
          .font(style::MONO)
          .color(style::text())
      )
    )
    .child(b(format!("set:{id}:inc"), &icons::STAGE, "More", inc))
}

/// The box a text field sits in.
fn field_box(input: El) -> El {
  style::field_box(row(), false)
    .w_full()
    .h(26.0)
    .px(8.0)
    .items_center()
    .child(input.grow(1.0))
}

/// A text field for `f`, stored on Enter, when it loses focus and when the
/// dialog closes.
pub(crate) fn text_field(s: &State, f: &'static TextField) -> El {
  edit_box(s, f.id.to_string(), (f.get)(s), f.placeholder)
}

fn edit_box(s: &State, id: String, stored: String, placeholder: &str) -> El {
  let shown = s
    .prefs
    .as_ref()
    .and_then(|d| d.edits.get(&id))
    .cloned()
    .unwrap_or_else(|| TextEdit::new(&stored));
  let (lens_id, submit_id, blur_id) = (id.clone(), id.clone(), id.clone());
  let input = text_input(&shown, style::BODY)
    .key(format!("set:{id}"))
    .label(placeholder.to_string())
    .placeholder(placeholder.to_string(), style::faint())
    .color(style::text())
    .on_edit_opt(rune::edit_access_opt(move |s: &mut State| {
      let d = s.prefs.as_mut()?;
      Some(
        d.edits
          .entry(lens_id.clone())
          .or_insert_with(|| TextEdit::new(&stored))
      )
    }))
    .on_submit(move |s: &mut State, _: &mut Tx| s.commit_field(&submit_id))
    .on_focus_change(move |s: &mut State, focused, _: &mut Tx| {
      if !focused {
        s.commit_field(&blur_id);
      }
    });
  field_box(input)
}

/// A small outlined button beside a field.
fn side_button(key: &str, label: &str) -> El {
  row()
    .key(key.to_string())
    .h(26.0)
    .px(10.0)
    .center()
    .radius(style::CONTROL_R)
    .fill(style::field())
    .hover(style::raised())
    .press(style::line())
    .child(
      text(label.to_string())
        .font(style::BODY)
        .color(style::text())
    )
}

/// A page's form; the section list already names it.
fn page(_title: &str, body: Vec<El>) -> El {
  let mut c = col().key("settings-page").w_full().px(20.0).pb(20.0);
  for e in body {
    c = c.child(e);
  }
  c
}

// The pages.

fn general(s: &State, k: &Kit, _: &mut Vec<El>) -> El {
  let g = &s.settings.general;
  let browse =
    side_button("settings-browse-folder", "Browse…").on_press_tx(|s: &mut State, tx: &mut Tx| {
      tx.open_folder(s.repo_picker_options(), |s: &mut State, picked, _| {
        if let Ok(Some(dir)) = picked {
          if let Some(d) = &mut s.prefs {
            d.edits.remove("general.repository_folder");
          }
          s.change_settings(|st| st.general.repository_folder = dir.display().to_string());
        }
      });
    });
  page(
    "General",
    vec![
      group("Startup"),
      item(
        "Tabs",
        None,
        check(
          k,
          "general.reopen_tabs",
          "Reopen the last session's tabs",
          g.reopen_tabs,
          |st| {
            st.general.reopen_tabs = !st.general.reopen_tabs;
          }
        )
      ),
      group("Confirmations"),
      item(
        "Ask before",
        None,
        check(
          k,
          "general.confirm_discard",
          "Discarding changes or lines",
          g.confirm_discard,
          |st| {
            st.general.confirm_discard = !st.general.confirm_discard;
          }
        )
      ),
      item(
        "",
        None,
        check(
          k,
          "general.confirm_drop_stash",
          "Dropping a stash",
          g.confirm_drop_stash,
          |st| {
            st.general.confirm_drop_stash = !st.general.confirm_drop_stash;
          }
        )
      ),
      item(
        "",
        None,
        check(
          k,
          "general.confirm_force_push",
          "Force pushing",
          g.confirm_force_push,
          |st| {
            st.general.confirm_force_push = !st.general.confirm_force_push;
          }
        )
      ),
      group("Folders and apps"),
      item(
        "Repositories folder",
        Some("Where Open Repository… starts looking."),
        row()
          .w_full()
          .gap(6.0)
          .items_center()
          .child(
            col()
              .grow(1.0)
              .min_w(0.0)
              .child(text_field(s, field("general.repository_folder")))
          )
          .child(browse)
      ),
      item(
        "Editor",
        Some("Opens files. {} stands for the file; otherwise it goes last."),
        text_field(s, field("general.editor"))
      ),
      item(
        "Terminal",
        Some("Open in Terminal starts it in the repository. {} stands for the folder."),
        text_field(s, field("general.terminal"))
      ),
      item(
        "File manager",
        Some("Open in File Manager shows the repository's folder."),
        text_field(s, field("general.file_manager"))
      ),
    ]
  )
}

fn appearance(s: &State, k: &Kit, _: &mut Vec<El>) -> El {
  let a = &s.settings.appearance;
  let size = format!("{}", a.code_size);
  let lane = format!("{}", a.lane_width);
  let bar = &a.sidebar;
  page(
    "Appearance",
    vec![
      group("Window"),
      item(
        "Zoom",
        Some("Everything at once: text, icons and rows. Ctrl+= and Ctrl+− too; Ctrl+0 resets."),
        stepper(
          "appearance.zoom",
          format!("{}%", a.zoom),
          |st| st.appearance.zoom = st.appearance.zoom.saturating_sub(10),
          |st| st.appearance.zoom += 10
        )
      ),
      group("Code"),
      item(
        "Font",
        Some("A family name, such as JetBrains Mono, for diffs."),
        text_field(s, field("appearance.code_font"))
      ),
      item(
        "Size",
        None,
        stepper(
          "appearance.code_size",
          size,
          |st| st.appearance.code_size -= 0.5,
          |st| st.appearance.code_size += 0.5
        )
      ),
      group("History"),
      item(
        "Dates",
        None,
        segmented(
          k,
          "appearance.date_format",
          &["Absolute", "Relative"],
          usize::from(a.date_format == DateFormat::Relative),
          |st, i| {
            st.appearance.date_format = if i == 1 {
              DateFormat::Relative
            } else {
              DateFormat::Absolute
            };
          }
        )
      ),
      item(
        "Rows",
        None,
        segmented(
          k,
          "appearance.density",
          &["Compact", "Comfortable"],
          usize::from(a.density == Density::Comfortable),
          |st, i| {
            st.appearance.density = if i == 1 {
              Density::Comfortable
            } else {
              Density::Compact
            };
          }
        )
      ),
      item(
        "Graph lane width",
        None,
        stepper(
          "appearance.lane_width",
          lane,
          |st| st.appearance.lane_width -= 1.0,
          |st| st.appearance.lane_width += 1.0
        )
      ),
      item(
        "Authors",
        None,
        check(k, "appearance.avatars", "Show avatars", a.avatars, |st| {
          st.appearance.avatars = !st.appearance.avatars
        })
      ),
      group("Sidebar"),
      item(
        "Sections",
        None,
        col()
          .gap(2.0)
          .child(check(
            k,
            "appearance.sidebar.worktrees",
            "Worktrees",
            bar.worktrees,
            |st| {
              st.appearance.sidebar.worktrees = !st.appearance.sidebar.worktrees;
            }
          ))
          .child(check(
            k,
            "appearance.sidebar.remotes",
            "Remotes",
            bar.remotes,
            |st| st.appearance.sidebar.remotes = !st.appearance.sidebar.remotes
          ))
          .child(check(
            k,
            "appearance.sidebar.stashes",
            "Stashes",
            bar.stashes,
            |st| st.appearance.sidebar.stashes = !st.appearance.sidebar.stashes
          ))
          .child(check(
            k,
            "appearance.sidebar.tags",
            "Tags",
            bar.tags,
            |st| st.appearance.sidebar.tags = !st.appearance.sidebar.tags
          ))
          .child(check(
            k,
            "appearance.sidebar.submodules",
            "Submodules",
            bar.submodules,
            |st| {
              st.appearance.sidebar.submodules = !st.appearance.sidebar.submodules;
            }
          ))
      ),
    ]
  )
}

/// The auto-fetch choices, in minutes; 0 is off.
const FETCH_EVERY: [(u32, &str); 6] = [
  (0, "Never"),
  (5, "Every 5 minutes"),
  (10, "Every 10 minutes"),
  (15, "Every 15 minutes"),
  (30, "Every 30 minutes"),
  (60, "Every hour")
];

fn git(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
  let g = &s.settings.git;
  let c = config_of(s);
  let labels: Vec<&str> = FETCH_EVERY.iter().map(|(_, l)| *l).collect();
  let current = FETCH_EVERY
    .iter()
    .find(|(m, _)| *m == g.auto_fetch_minutes)
    .map_or_else(
      || format!("Every {} minutes", g.auto_fetch_minutes),
      |(_, l)| l.to_string()
    );
  let open = s
    .prefs
    .as_ref()
    .is_some_and(|d| d.select == Some("git.auto_fetch"));
  let every = Select::new("set:git.auto_fetch", &labels)
    .current(Some(&current))
    .current_label(Some(current.clone()))
    .width(200.0)
    .open(open)
    .surface_fill(style::panel())
    .on_toggle(|s: &mut State| {
      if let Some(d) = &mut s.prefs {
        d.select = if d.select.is_some() {
          None
        } else {
          Some("git.auto_fetch")
        };
      }
    })
    .on_close(|s: &mut State| {
      if let Some(d) = &mut s.prefs {
        d.select = None;
      }
    })
    .on_choose(|s: &mut State, picked: &str, _: &mut Tx| {
      if let Some(d) = &mut s.prefs {
        d.select = None;
      }
      if let Some((m, _)) = FETCH_EVERY.iter().find(|(_, l)| *l == picked) {
        let m = *m;
        s.change_settings(|st| st.git.auto_fetch_minutes = m);
      }
    })
    .build(k, layer);
  let gpg = Checkbox::new(c.gpgsign)
    .label("Sign commits (commit.gpgsign)")
    .on_toggle(|s: &mut State| {
      let on = s.prefs.as_ref().is_some_and(|d| d.config.gpgsign);
      s.set_git_config(false, "commit.gpgsign", if on { "" } else { "true" });
    })
    .build(k)
    .key("set:git.gpgsign");
  let mut body = vec![
    group("Identity, for every repository"),
    item("Name", None, text_field(s, field("git.name.global"))),
    item("Email", None, text_field(s, field("git.email.global"))),
  ];
  if s.repo.is_some() {
    body.extend([
      group(&format!("Identity in {}", s.name)),
      item(
        "Name",
        Some("Empty uses the name above."),
        text_field(s, field("git.name.repo"))
      ),
      item(
        "Email",
        Some("Empty uses the email above."),
        text_field(s, field("git.email.repo"))
      )
    ]);
  }
  body.extend([
    group("Commits"),
    item(
      "Signing",
      Some("Git signs with the key in user.signingKey."),
      gpg
    ),
    item(
      "Default branch",
      Some("The first branch of a new repository (init.defaultBranch)."),
      text_field(s, field("git.default_branch"))
    ),
    group("Pull"),
    item(
      "Integrate by",
      Some("Pull's choice when it opens."),
      segmented(
        k,
        "git.pull_mode",
        &["Merge", "Rebase"],
        usize::from(g.pull_mode == PullMode::Rebase),
        |st, i| {
          st.git.pull_mode = if i == 1 {
            PullMode::Rebase
          } else {
            PullMode::Merge
          };
        }
      )
    ),
    item(
      "Local changes",
      None,
      check(
        k,
        "git.autostash",
        "Stash and reapply them around a pull",
        g.autostash,
        |st| st.git.autostash = !st.git.autostash
      )
    ),
    group("Fetch"),
    item(
      "On open",
      None,
      check(
        k,
        "git.fetch_on_open",
        "Fetch when a repository opens",
        g.fetch_on_open,
        |st| st.git.fetch_on_open = !st.git.fetch_on_open
      )
    ),
    item("In the background", None, every),
    item(
      "Prune",
      None,
      check(
        k,
        "git.prune",
        "Remove remote branches deleted on the remote",
        g.prune,
        |st| st.git.prune = !st.git.prune
      )
    ),
    group("Remotes"),
    item(
      "SSH",
      Some("Fetch, pull, push and clone use git@host: for HTTPS remotes"),
      check(
        k,
        "git.prefer_ssh",
        "Always connect over SSH",
        g.prefer_ssh,
        |st| st.git.prefer_ssh = !st.git.prefer_ssh
      )
    ),
    item(
      "GitLab servers",
      Some(
        "Self-hosted GitLab hostnames, comma-separated. When remotes use another name than the \
         website, write remote=website, like git.example.com=lab.example.com. Sign in with `glab \
         auth login --hostname <website>`."
      ),
      text_field(s, field("git.gitlab_hosts"))
    )
  ]);
  page("Git", body)
}

fn diff(s: &State, k: &Kit, _: &mut Vec<El>) -> El {
  let d = &s.settings.diff;
  page(
    "Diff",
    vec![
      group("Lines"),
      item(
        "Context",
        Some("Unchanged lines kept around each change."),
        stepper(
          "diff.context",
          d.context.to_string(),
          |st| st.diff.context = st.diff.context.saturating_sub(1),
          |st| st.diff.context += 1
        )
      ),
      item(
        "Whitespace",
        None,
        check(
          k,
          "diff.ignore_whitespace",
          "Ignore whitespace at the start and end of lines",
          d.ignore_whitespace,
          |st| {
            st.diff.ignore_whitespace = !st.diff.ignore_whitespace;
          }
        )
      ),
      item(
        "",
        None,
        check(
          k,
          "diff.show_whitespace",
          "Mark tabs and trailing spaces",
          d.show_whitespace,
          |st| st.diff.show_whitespace = !st.diff.show_whitespace
        )
      ),
      item(
        "Long lines",
        None,
        check(
          k,
          "diff.wrap",
          "Wrap instead of scrolling sideways",
          d.wrap,
          |st| st.diff.wrap = !st.diff.wrap
        )
      ),
      item(
        "Changed words",
        None,
        check(
          k,
          "diff.word_diff",
          "Highlight the words that changed in a line",
          d.word_diff,
          |st| st.diff.word_diff = !st.diff.word_diff
        )
      ),
    ]
  )
}

fn commit(s: &State, k: &Kit, _: &mut Vec<El>) -> El {
  let c = &s.settings.commit;
  let mut body = vec![
    group("Message"),
    item(
      "Summary length",
      Some("The counter under the summary turns amber past this."),
      stepper(
        "commit.summary_guide",
        c.summary_guide.to_string(),
        |st| st.commit.summary_guide -= 1,
        |st| st.commit.summary_guide += 1
      )
    ),
    item(
      "Description",
      None,
      check(
        k,
        "commit.wrap",
        "Wrap the description when committing",
        c.body_wrap > 0,
        |st| {
          st.commit.body_wrap = if st.commit.body_wrap > 0 { 0 } else { 72 };
        }
      )
    ),
  ];
  if c.body_wrap > 0 {
    body.push(item(
      "Wrap at column",
      Some("Indented lines are left as they are."),
      stepper(
        "commit.body_wrap",
        c.body_wrap.to_string(),
        |st| st.commit.body_wrap -= 1,
        |st| st.commit.body_wrap += 1
      )
    ));
  }
  page("Commit", body)
}

fn keyboard(s: &State, k: &Kit, _: &mut Vec<El>) -> El {
  let mut list = col().key("settings-keys").w_full();
  for c in crate::palette::commands() {
    let spec = s
      .settings
      .keys_for(c.id, c.keys)
      .unwrap_or("none")
      .to_string();
    let changed = s.settings.keyboard.bindings.contains_key(c.id);
    let shown = if spec == "none" {
      String::new()
    } else {
      crate::palette::chord_label(&spec)
    };
    let mut r = row()
      .key(format!("keys:{}", c.id))
      .w_full()
      .h(30.0)
      .gap(12.0)
      .items_center()
      .child(
        text(c.title.trim_end_matches('…').to_string())
          .font(style::BODY)
          .color(style::text())
          .truncate()
          .grow(1.0)
          .min_w(0.0)
      )
      .child(
        text(shown)
          .font(style::MONO_SMALL)
          .color(style::dim())
          .w(90.0)
          .truncate()
      );
    let field = edit_box(
      s,
      format!("key:{}", c.id),
      if spec == "none" && c.keys.is_none() {
        String::new()
      } else {
        spec.clone()
      },
      "none"
    );
    r = r.child(col().w(150.0).child(field));
    let id = c.id;
    r = r.child(if changed {
      style::icon_button(&icons::RESET, "Back to the default")
        .on_press(move |s: &mut State| {
          if let Some(d) = &mut s.prefs {
            d.edits.remove(&format!("key:{id}"));
          }
          s.change_settings(|st| {
            st.keyboard.bindings.remove(id);
          });
        })
        .build(k)
        .key(format!("keys-reset:{id}"))
    } else {
      el().w(22.0)
    });
    list = list.child(r);
  }
  page(
    "Keyboard",
    vec![
      group("Commands"),
      text(
        "Type a shortcut such as mod+shift+f (mod is Ctrl), none to turn one off, or clear it for \
         the default."
          .to_string()
      )
      .font(style::SMALL)
      .color(style::faint())
      .w_full()
      .wrap()
      .py(4.0),
      list,
    ]
  )
}

fn advanced(s: &State, k: &Kit, _: &mut Vec<El>) -> El {
  let a = &s.settings.advanced;
  let check_git = side_button("settings-check-git", "Check").on_press(|s: &mut State| {
    s.commit_field("advanced.git_program");
    let program = s.settings.git_program().unwrap_or_else(|| "git".into());
    let v = gitux_git::git_version(&program).map_err(|e| e.to_string());
    if let Some(d) = &mut s.prefs {
      d.git_version = Some(v);
    }
  });
  let version = match s.prefs.as_ref().and_then(|d| d.git_version.clone()) {
    Some(Ok(v)) => Some(v),
    Some(Err(e)) => Some(e),
    None => None
  };
  let mut program = col().w_full().gap(3.0).child(
    row()
      .w_full()
      .gap(6.0)
      .items_center()
      .child(
        col()
          .grow(1.0)
          .min_w(0.0)
          .child(text_field(s, field("advanced.git_program")))
      )
      .child(check_git)
  );
  if let Some(v) = version {
    program = program.child(
      text(v)
        .key("settings-git-version")
        .font(style::MONO_SMALL)
        .color(style::dim())
    );
  }
  page(
    "Advanced",
    vec![
      group("Git"),
      item(
        "Git program",
        Some("A path to another git, or a wrapper around it."),
        program
      ),
      group("Watching"),
      item(
        "Watch for changes",
        Some("Reread the repository when its files change. Off, use Refresh (F5)."),
        row()
          .gap(ICON_GAP)
          .items_center()
          .child(switch(k, "advanced.watch", a.watch, |st| {
            st.advanced.watch = !st.advanced.watch
          }))
      ),
      group("Files"),
      item(
        "Settings file",
        None,
        text(
          s.settings_path
            .as_ref()
            .map_or_else(|| "Not saved".to_string(), |p| p.display().to_string())
        )
        .font(style::MONO_SMALL)
        .color(style::dim())
        .truncate_middle()
      ),
    ]
  )
}

/// The section list down the dialog's left.
fn nav(at: &str) -> El {
  let mut c = col()
    .key("settings-nav")
    .w(168.0)
    .h_full()
    .py(8.0)
    .px(6.0)
    .gap(1.0)
    .fill(style::panel());
  for sec in SECTIONS {
    let on = sec.id == at;
    let id = sec.id;
    let r = row()
      .key(format!("settings-section:{}", sec.id))
      .w_full()
      .h(style::ROW_H + 4.0)
      .px(8.0)
      .gap(ICON_GAP)
      .radius(4.0)
      .items_center()
      .child(rune::icon(sec.icon, style::ICON).color(if on { style::text() } else { style::dim() }))
      .child(text(sec.name.to_string()).font(style::BODY).color(if on {
        style::text()
      } else {
        style::dim()
      }))
      .on_press(move |s: &mut State| s.settings_page(id));
    c = c.child(if on {
      r.fill(style::raised())
    } else {
      r.hover(style::raised())
    });
  }
  c
}

/// The dialog, when open.
pub(crate) fn view(s: &State, k: &Kit, layer: &mut Vec<El>) {
  let Some(d) = &s.prefs else { return };
  let section = SECTIONS
    .iter()
    .find(|x| x.id == d.section)
    .unwrap_or(&SECTIONS[0]);
  let form = (section.view)(s, k, layer);
  let form = style::scrolls(
    col()
      .key(format!("settings-form:{}", section.id))
      .grow(1.0)
      .min_h(0.0)
      .w_full()
      .scroll(ScrollSpec { stick_bottom: false })
      .child(form)
  );
  let body = row()
    .key("settings-body")
    .w_full()
    .grow(1.0)
    .min_h(0.0)
    .child(nav(section.id))
    .child(el().w(1.0).h_full().fill(style::line()))
    .child(col().grow(1.0).min_w(0.0).h_full().child(form));
  let saved = match &s.settings_path {
    Some(_) => "Changes are saved as you make them.",
    None => "Settings aren't saved in this window."
  };
  Modal::new(
    "settings",
    "Settings",
    &icons::SETTINGS,
    State::close_settings
  )
  .width(780.0)
  .height(560.0)
  .flush()
  .child(body)
  .footer_left(text(saved).font(style::SMALL).color(style::faint()))
  .action(
    button("settings-done", "Done", Tone::Primary).on_press(|s: &mut State| s.close_settings())
  )
  .build(k, layer);
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "view_tests.rs"]
mod tests;
