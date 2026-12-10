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

/// Folders per-user tool managers put programs in, which a desktop launcher's
/// `PATH` often lacks because only an interactive shell adds them: mise's and
/// asdf's shims, `~/.local/bin`, Cargo's, Nix's and Homebrew's. Those that
/// exist, in this order.
pub fn tool_dirs() -> Vec<PathBuf> {
  if cfg!(windows) {
    return Vec::new();
  }
  let var = |k: &str| {
    std::env::var_os(k)
      .filter(|v| !v.is_empty())
      .map(PathBuf::from)
  };
  let home = home();
  let at = |rel: &str| home.as_ref().map(|h| h.join(rel));
  let data = var("XDG_DATA_HOME").or_else(|| at(".local/share"));
  let candidates = [
    var("MISE_DATA_DIR")
      .or_else(|| data.as_ref().map(|d| d.join("mise")))
      .map(|d| d.join("shims")),
    var("ASDF_DATA_DIR")
      .or_else(|| at(".asdf"))
      .map(|d| d.join("shims")),
    at(".local/bin"),
    at(".cargo/bin"),
    at(".nix-profile/bin"),
    Some(PathBuf::from("/nix/var/nix/profiles/default/bin")),
    Some(PathBuf::from("/home/linuxbrew/.linuxbrew/bin")),
    at(".linuxbrew/bin"),
    Some(PathBuf::from("/opt/homebrew/bin")),
    Some(PathBuf::from("/usr/local/bin"))
  ];
  candidates
    .into_iter()
    .flatten()
    .filter(|d| d.is_dir())
    .collect()
}

/// `path` (a `PATH` value) with each of `extra` not already on it added at the
/// end, so what the user's own `PATH` finds still wins. `None` when nothing is
/// added.
pub fn extend_path(
  path: Option<&std::ffi::OsStr>, extra: &[PathBuf]
) -> Option<std::ffi::OsString> {
  let mut dirs: Vec<PathBuf> = path
    .map(|p| std::env::split_paths(p).collect())
    .unwrap_or_default();
  let before = dirs.len();
  for d in extra {
    if !dirs.contains(d) {
      dirs.push(d.clone());
    }
  }
  if dirs.len() == before {
    return None;
  }
  std::env::join_paths(dirs).ok()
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
#[allow(clippy::unwrap_used)]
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
  fn tool_folders_join_the_end_of_the_path_once() {
    let shims = PathBuf::from("/home/me/.local/share/mise/shims");
    let bin = PathBuf::from("/usr/bin");
    let path = std::env::join_paths([&bin]).unwrap();
    let out = extend_path(Some(&path), &[shims.clone(), bin.clone()]).unwrap();
    let dirs: Vec<PathBuf> = std::env::split_paths(&out).collect();
    assert_eq!(
      dirs,
      [bin.clone(), shims.clone()],
      "the user's own PATH comes first"
    );
    let again = std::env::join_paths([&bin, &shims]).unwrap();
    assert_eq!(extend_path(Some(&again), &[shims]), None, "nothing to add");
  }

  #[test]
  fn tilde_shortens_the_home_folder() {
    let Some(home) = home() else { return };
    assert_eq!(tilde(&home.join("code").join("app")), "~/code/app");
    assert_eq!(tilde(&home), "~");
    assert_eq!(tilde(Path::new("/elsewhere")), "/elsewhere");
  }
}
