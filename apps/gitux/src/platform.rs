//! Where things live and how to open them, on each platform: the home folder,
//! gitux's config folder, and the system's opener for a link or file.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The user's home folder: `HOME`, or `USERPROFILE` on Windows.
pub fn home() -> Option<PathBuf> {
  std::env::home_dir().filter(|h| !h.as_os_str().is_empty())
}

/// The folder per-user configuration goes in: `%APPDATA%` on Windows,
/// `~/Library/Application Support` on macOS, else `$XDG_CONFIG_HOME` or
/// `~/.config`.
pub fn config_base() -> Option<PathBuf> {
  let var = |k: &str| {
    std::env::var_os(k)
      .filter(|v| !v.is_empty())
      .map(PathBuf::from)
  };
  if cfg!(windows) {
    var("APPDATA").or_else(|| home().map(|h| h.join("AppData").join("Roaming")))
  } else if cfg!(target_os = "macos") {
    home().map(|h| h.join("Library").join("Application Support"))
  } else {
    var("XDG_CONFIG_HOME").or_else(|| home().map(|h| h.join(".config")))
  }
}

/// gitux's own config folder: `GITUX_CONFIG_DIR` when set, else `gitux` in
/// [`config_base`].
pub fn config_dir() -> Option<PathBuf> {
  if let Some(dir) = std::env::var_os("GITUX_CONFIG_DIR").filter(|d| !d.is_empty()) {
    return Some(PathBuf::from(dir));
  }
  config_base().map(|b| b.join("gitux"))
}

/// `path` with the home folder written `~`, separated by `/` on every platform.
pub fn tilde(path: &Path) -> String {
  match home() {
    Some(home) if path.starts_with(&home) => {
      let rest = path
        .strip_prefix(&home)
        .map(|p| p.display().to_string())
        .unwrap_or_default();
      if rest.is_empty() {
        "~".into()
      } else {
        format!("~/{}", rest.replace('\\', "/"))
      }
    }
    _ => path.display().to_string()
  }
}

/// The program and arguments that open `target`, a link or a path, the way the
/// desktop would: `xdg-open` on Linux, `open` on macOS, and the URL handler on
/// Windows (which, unlike `start`, takes `&` in a link as it is).
pub fn opener(target: &str) -> (String, Vec<String>) {
  if cfg!(windows) {
    (
      "rundll32".into(),
      vec!["url.dll,FileProtocolHandler".into(), target.into()]
    )
  } else if cfg!(target_os = "macos") {
    ("open".into(), vec![target.into()])
  } else {
    ("xdg-open".into(), vec![target.into()])
  }
}

/// Opens `target`, a link or a path, with the desktop's opener.
// Test builds record links instead of opening them.
#[cfg_attr(test, allow(dead_code))]
pub fn open(target: &str) -> std::io::Result<()> {
  let (program, args) = opener(target);
  gitux_log::launch(gitux_log::Kind::Cli, Command::new(program).args(args))
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn the_opener_suits_the_platform() {
    let (program, args) = opener("https://example.com/?a=1&b=2");
    assert_eq!(
      args.last().map(String::as_str),
      Some("https://example.com/?a=1&b=2")
    );
    if cfg!(windows) {
      assert_eq!(program, "rundll32");
    } else if cfg!(target_os = "macos") {
      assert_eq!(program, "open");
    } else {
      assert_eq!(program, "xdg-open");
    }
  }

  #[test]
  fn tilde_shortens_the_home_folder() {
    let Some(home) = home() else { return };
    assert_eq!(tilde(&home.join("code").join("app")), "~/code/app");
    assert_eq!(tilde(&home), "~");
    assert_eq!(tilde(Path::new("/elsewhere")), "/elsewhere");
  }
}
