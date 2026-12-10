//! The Settings dialog driven through the window: opening it, its controls saving the file and
//! changing what the window does.

use std::path::PathBuf;

use rune::{Env, Key, KeyEvent, Mods, Runtime};

use super::*;
use crate::{Page, view};

/// A repository with one commit, a tag and an edit; removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("gitux-prefs-{name}-{}", std::process::id()));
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
        s.git(&["tag", "v1"]);
        std::fs::write(s.0.join("a.txt"), "two\n").unwrap();
        s
    }

    fn git(&self, args: &[&str]) -> String {
        let out = std::process::Command::new("git").args(args).current_dir(&self.0).output().unwrap();
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

fn runtime(repo: &Scratch) -> Runtime<State> {
    let env = Env { system_dark: true, scale: 2.0 };
    let mut rt = Runtime::new(State::load(repo.0.clone()), view, (1100.0, 700.0), env);
    rt.on_key = Some(crate::on_key);
    rt.frame(0.0);
    rt
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
}

fn press(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is on screen"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn ctrl(rt: &mut Runtime<State>, key: &str) {
    rt.key(KeyEvent { key: Key::Text(key.into()), mods: Mods { cmd: true, ctrl: true, ..Mods::default() } });
    settle(rt);
}

/// Puts `text` in the settings field `id`, as if typed there, and leaves the field.
fn type_into(rt: &mut Runtime<State>, id: &str, text: &str) {
    let id = id.to_string();
    let text = text.to_string();
    rt.update(move |s, _| {
        if let Some(d) = &mut s.prefs {
            d.edits.insert(id.clone(), TextEdit::new(&text));
        }
        s.commit_field(&id);
    });
    settle(rt);
}

#[test]
fn settings_open_from_the_menu_the_palette_and_ctrl_comma() {
    let repo = Scratch::new("open");
    let mut rt = runtime(&repo);
    press(&mut rt, "repo-actions");
    press(&mut rt, "action:settings");
    assert!(rt.state.prefs.is_some() && rt.find("settings-section:general").is_some(), "the ⋯ menu opens it");
    rt.key(KeyEvent::from(Key::Escape));
    settle(&mut rt);
    assert!(rt.state.prefs.is_none() && rt.find("settings-nav").is_none(), "Escape closes it");

    ctrl(&mut rt, ",");
    assert!(rt.state.prefs.is_some(), "Ctrl+, opens it");
    ctrl(&mut rt, ",");
    assert!(rt.state.prefs.is_none(), "and closes it");

    rt.update(|s, _| {
        s.palette.open(crate::palette::Mode::Commands);
        s.palette.query = TextEdit::new("settings");
    });
    settle(&mut rt);
    press(&mut rt, "palette:app.settings");
    assert!(rt.state.prefs.is_some(), "the palette opens it");

    // Every page draws, and the dialog comes back on the page it was left on.
    for sec in SECTIONS {
        press(&mut rt, &format!("settings-section:{}", sec.id));
        assert!(rt.find(&format!("settings-form:{}", sec.id)).is_some(), "{} draws", sec.id);
    }
    press(&mut rt, "settings-done");
    assert!(rt.state.prefs.is_none());
    ctrl(&mut rt, ",");
    assert_eq!(rt.state.prefs.as_ref().map(|d| d.section), Some("advanced"));
}

#[test]
fn controls_save_the_file_and_change_the_window() {
    let repo = Scratch::new("controls");
    let file = repo.0.join("config").join("settings.toml");
    let mut rt = runtime(&repo);
    let path = file.clone();
    rt.update(move |s, _| s.settings_path = Some(path.clone()));
    let id = rt.state.commits[0].id.clone();
    assert!(rt.find(&format!("avatar:{id}")).is_some());
    assert!(rt.find("section:Tags").is_some());
    let date_key = format!("date:{id}");
    let date = |rt: &Runtime<State>| rt.elements().into_iter().find(|e| e.key.as_deref() == Some(date_key.as_str())).and_then(|e| e.text);
    assert!(!date(&rt).unwrap().contains("ago"));

    ctrl(&mut rt, ",");
    press(&mut rt, "settings-section:appearance");
    press(&mut rt, "set:appearance.avatars");
    // Below the fold of the form: set it directly.
    rt.update(|s, _| s.change_settings(|st| st.appearance.sidebar.tags = false));
    press(&mut rt, "set:appearance.lane_width:inc");
    assert_eq!(rt.state.settings.appearance.lane_width, 15.0);
    rt.update(|s, _| s.change_settings(|st| st.appearance.date_format = DateFormat::Relative));
    press(&mut rt, "settings-section:diff");
    press(&mut rt, "set:diff.context:inc");
    press(&mut rt, "set:diff.context:inc");
    press(&mut rt, "set:diff.wrap");
    press(&mut rt, "settings-done");

    assert!(rt.find(&format!("avatar:{id}")).is_none(), "avatars hide");
    assert!(rt.find("section:Tags").is_none(), "the Tags section hides");
    let shown = date(&rt).unwrap();
    assert!(shown.ends_with("ago") || shown == "just now", "relative dates: {shown}");
    assert_eq!(rt.state.diff_options(), rune_kit::diff::DiffOptions::new().context(5));
    assert!(rt.state.settings.diff.wrap);

    let saved = std::fs::read_to_string(&file).unwrap();
    let back = crate::settings::Settings::from_toml(&saved).unwrap();
    assert_eq!(back, rt.state.settings, "every change is saved");
    assert!(!back.appearance.avatars && !back.appearance.sidebar.tags && back.diff.context == 5);
}

#[test]
fn confirmations_can_be_turned_off() {
    let repo = Scratch::new("confirm");
    let mut rt = runtime(&repo);
    rt.update(|s, _| {
        s.set_page(Page::Changes);
        s.ask_discard(Some("a.txt"));
    });
    assert!(rt.state.confirm.is_some(), "asks by default");
    rt.update(|s, _| {
        s.confirm = None;
        s.change_settings(|st| st.general.confirm_discard = false);
        s.ask_discard(Some("a.txt"));
    });
    assert!(rt.state.confirm.is_none(), "doesn't ask");
    assert_eq!(std::fs::read_to_string(repo.0.join("a.txt")).unwrap(), "one\n", "discarded straight away");
}

#[test]
fn identity_is_written_to_the_repository_config() {
    let repo = Scratch::new("identity");
    let mut rt = runtime(&repo);
    ctrl(&mut rt, ",");
    press(&mut rt, "settings-section:git");
    assert!(rt.find("set:git.name.repo").is_some());
    assert_eq!(rt.state.prefs.as_ref().unwrap().config.name_repo, "Tester", "read from git config");
    type_into(&mut rt, "git.name.repo", "Ada Lovelace");
    assert_eq!(repo.git(&["config", "--local", "user.name"]), "Ada Lovelace");
    // Text still in a field is stored when the dialog closes.
    rt.update(|s, _| {
        if let Some(d) = &mut s.prefs {
            d.edits.insert("git.email.repo".into(), TextEdit::new("ada@example.com"));
        }
    });
    press(&mut rt, "settings-done");
    assert_eq!(repo.git(&["config", "--local", "user.email"]), "ada@example.com");
}

#[test]
fn the_commit_body_wraps_and_pull_starts_from_the_settings() {
    let repo = Scratch::new("commit");
    let mut rt = runtime(&repo);
    rt.update(|s, _| {
        s.change_settings(|st| {
            st.commit.body_wrap = 40;
            st.git.pull_mode = PullMode::Rebase;
        });
        s.set_page(Page::Changes);
        s.stage_all(gitux_git::Side::Unstaged);
        s.commit_message = TextEdit::new("Second");
        s.commit_body = TextEdit::new("This description is long enough that it has to wrap at forty.");
        s.commit();
    });
    assert_eq!(repo.git(&["log", "-1", "--format=%B"]), "Second\n\nThis description is long enough that it\nhas to wrap at forty.");
    assert!(rt.state.refs_ui.pull.rebase, "Pull starts on Rebase");
}

#[test]
fn a_rebound_shortcut_runs_and_the_old_one_stops() {
    let repo = Scratch::new("keys");
    let mut rt = runtime(&repo);
    ctrl(&mut rt, ",");
    press(&mut rt, "settings-section:keyboard");
    type_into(&mut rt, "key:view.changes", "mod+9");
    assert_eq!(rt.state.settings.keyboard.bindings.get("view.changes").map(String::as_str), Some("mod+9"));
    type_into(&mut rt, "key:repo.refresh", "not+a+key");
    assert!(rt.state.notice.is_some() && !rt.state.settings.keyboard.bindings.contains_key("repo.refresh"), "a bad chord is refused");
    press(&mut rt, "settings-done");
    assert_eq!(rt.state.page, Page::History);
    ctrl(&mut rt, "1");
    assert_eq!(rt.state.page, Page::History, "the old chord does nothing");
    ctrl(&mut rt, "9");
    assert_eq!(rt.state.page, Page::Changes, "the new one runs the command");
    ctrl(&mut rt, ",");
    press(&mut rt, "keys-reset:view.changes");
    assert!(rt.state.settings.keyboard.bindings.is_empty());
}

#[test]
fn watching_turns_off_and_on() {
    let repo = Scratch::new("watch");
    let mut rt = runtime(&repo);
    let waker: rune::Waker = std::sync::Arc::new(|| {});
    rt.update(move |s, _| s.watch(waker.clone()));
    assert!(rt.state.watch_setup.is_some() && rt.state.events.is_some());
    rt.update(|s, _| s.change_settings(|st| st.advanced.watch = false));
    assert!(rt.state.watch_setup.is_none() && rt.state.events.is_none() && rt.state.watcher.is_none());
    rt.update(|s, _| s.change_settings(|st| st.advanced.watch = true));
    assert!(rt.state.events.is_some(), "watching again");
}

#[test]
fn whitespace_marks_cover_tabs_and_trailing_space() {
    use crate::diff_tools::whitespace_marks;
    assert_eq!(whitespace_marks("\tfn main() {  \n"), vec![0..1, 12..14]);
    assert!(whitespace_marks("clean\n").is_empty());
}

#[test]
fn the_window_zooms_from_the_keyboard_and_the_setting() {
    let repo = Scratch::new("zoom");
    let mut rt = runtime(&repo);
    // The view lays out in a window 1/zoom as many points across, so the toolbar's middle moves
    // left in the view's points.
    let (x, _) = rt.find("toolbar").unwrap();
    ctrl(&mut rt, "=");
    ctrl(&mut rt, "=");
    assert_eq!(rt.state.settings.appearance.zoom, 120);
    let (zoomed, _) = rt.find("toolbar").unwrap();
    assert!(zoomed < x * 0.9, "everything grows: {x} → {zoomed}");
    ctrl(&mut rt, "-");
    assert_eq!(rt.state.settings.appearance.zoom, 110);
    ctrl(&mut rt, "0");
    assert_eq!(rt.state.settings.appearance.zoom, 100);
    rt.update(|s, _| s.change_settings(|st| st.appearance.zoom = 999));
    assert_eq!(rt.state.settings.appearance.zoom, crate::settings::ZOOM_MAX, "kept in range");
}
