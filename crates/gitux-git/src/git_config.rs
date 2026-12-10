//! Reading and writing the git settings gitux exposes, for a settings screen.
//!
//! [`Config`] reads and writes through `git config`, so it sees and writes exactly what the
//! command line does: includes, conditional includes and `$XDG_CONFIG_HOME/git/config` all
//! count. It covers two scopes:
//!
//! - [`Scope::Global`], the user's own file (`~/.gitconfig`, or `$GIT_CONFIG_GLOBAL`);
//! - [`Scope::Local`], one repository's `.git/config`, only for a [`Config`] made with
//!   [`Config::for_repo`].
//!
//! Every setting has a typed getter and setter. A getter reads the value set *at that scope*
//! (`None` when that scope doesn't set it); [`Config::effective`] reads what git would use,
//! every scope merged. A setter given `None` unsets the key at that scope, so the next scope
//! out shows through again.
//!
//! ```no_run
//! # use gitux_git::git_config::{Config, Scope, PullRebase};
//! # fn demo(repo: &gitux_git::Repo) -> Result<(), gitux_git::Error> {
//! let cfg = Config::for_repo(repo);
//! cfg.set_user_email(Scope::Local, Some("me@work.example"))?;
//! cfg.set_pull_rebase(Scope::Global, Some(PullRebase::Rebase))?;
//! let now = cfg.effective()?;
//! assert_eq!(now.user_email.as_deref(), Some("me@work.example"));
//! # Ok(()) }
//! ```

use std::path::{Path, PathBuf};
use std::process::Stdio;

use crate::{Error, Repo};

/// Which config file a read or write goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scope {
    /// The user's file: `~/.gitconfig` (or `$GIT_CONFIG_GLOBAL`).
    Global,
    /// The repository's `.git/config`.
    Local,
}

impl Scope {
    fn flag(self) -> &'static str {
        match self {
            Scope::Global => "--global",
            Scope::Local => "--local",
        }
    }
}

/// What `git pull` does with the upstream's commits (`pull.rebase`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PullRebase {
    /// Merges them (`false`).
    Merge,
    /// Rebases local commits onto them (`true`).
    Rebase,
    /// Rebases, keeping local merge commits (`merges`).
    RebaseMerges,
}

impl PullRebase {
    /// The value as git writes it.
    pub fn as_str(self) -> &'static str {
        match self {
            PullRebase::Merge => "false",
            PullRebase::Rebase => "true",
            PullRebase::RebaseMerges => "merges",
        }
    }

    /// Reads a `pull.rebase` value; git's boolean spellings count. `interactive` reads as
    /// [`PullRebase::Rebase`], since gitux never opens an editor.
    pub fn parse(value: &str) -> Option<PullRebase> {
        match value.trim().to_ascii_lowercase().as_str() {
            "merges" | "m" => Some(PullRebase::RebaseMerges),
            "interactive" | "i" => Some(PullRebase::Rebase),
            v => parse_bool(v).map(|b| if b { PullRebase::Rebase } else { PullRebase::Merge }),
        }
    }
}

/// The settings gitux exposes, each `None` where it isn't set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settings {
    /// `user.name`: the name commits are made with.
    pub user_name: Option<String>,
    /// `user.email`.
    pub user_email: Option<String>,
    /// `pull.rebase`.
    pub pull_rebase: Option<PullRebase>,
    /// `fetch.prune`: whether a fetch drops remote-tracking branches deleted on the remote.
    pub fetch_prune: Option<bool>,
    /// `commit.gpgsign`: whether commits are signed.
    pub commit_gpgsign: Option<bool>,
}

/// Reads and writes git settings for one repository, or for the user alone. See the module.
#[derive(Debug, Clone)]
pub struct Config {
    /// The repository, for [`Scope::Local`] and effective reads.
    repo: Option<PathBuf>,
    /// Stands in for the user's global file, so tests never touch the real one.
    global_file: Option<PathBuf>,
}

fn parse_bool(v: &str) -> Option<bool> {
    match v.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" | "" => Some(true),
        "false" | "no" | "off" | "0" => Some(false),
        _ => None,
    }
}

impl Config {
    /// The user's settings, with no repository: only [`Scope::Global`] can be used, and
    /// [`Config::effective`] merges the system and global files.
    pub fn global() -> Config {
        Config { repo: None, global_file: None }
    }

    /// The settings of `repo`: both scopes, and what applies there.
    pub fn for_repo(repo: &Repo) -> Config {
        Config { repo: Some(repo.root().to_path_buf()), global_file: None }
    }

    /// Uses `path` as the global file instead of the user's (`GIT_CONFIG_GLOBAL`).
    pub fn with_global_file(mut self, path: impl Into<PathBuf>) -> Config {
        self.global_file = Some(path.into());
        self
    }

    /// The repository this reads, when it has one.
    pub fn repo(&self) -> Option<&Path> {
        self.repo.as_deref()
    }

    fn git(&self, args: &[&str]) -> Result<std::process::Output, Error> {
        let mut cmd = crate::config::git_command();
        match &self.repo {
            Some(r) => {
                cmd.arg("-C").arg(r);
            }
            // Outside any repository, so `git config` can't pick a local file up from the
            // working directory.
            None => {
                cmd.current_dir(std::env::temp_dir()).env("GIT_DIR", "/nonexistent-gitux");
            }
        }
        if let Some(g) = &self.global_file {
            cmd.env("GIT_CONFIG_GLOBAL", g);
        }
        cmd.args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null())
            .output()
            .map_err(|e| Error::Git(format!("running git: {e}")))
    }

    fn check_scope(&self, scope: Scope) -> Result<(), Error> {
        if scope == Scope::Local && self.repo.is_none() {
            return Err(Error::Git("Repository settings need a repository.".into()));
        }
        Ok(())
    }

    fn read(&self, scope: Option<Scope>, key: &str, ty: Option<&str>) -> Result<Option<String>, Error> {
        if let Some(s) = scope {
            self.check_scope(s)?;
        }
        let mut args = vec!["config"];
        if let Some(s) = scope {
            args.push(s.flag());
        } else if self.repo.is_none() {
            // Merged, but without a repository: system and global only.
            args.push("--includes");
        }
        let ty_flag = ty.map(|t| format!("--type={t}"));
        if let Some(t) = &ty_flag {
            args.push(t);
        }
        args.extend(["--get", key]);
        let out = self.git(&args)?;
        match out.status.code() {
            Some(0) => Ok(Some(String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_string())),
            // 1: the key isn't set.
            Some(1) => Ok(None),
            _ => Err(Error::Git(String::from_utf8_lossy(&out.stderr).trim().to_string())),
        }
    }

    /// The raw value of `key` at `scope`, or `None` when that scope doesn't set it.
    pub fn get(&self, scope: Scope, key: &str) -> Result<Option<String>, Error> {
        self.read(Some(scope), key, None)
    }

    /// The raw value of `key` that git would use here, every scope merged.
    pub fn get_effective(&self, key: &str) -> Result<Option<String>, Error> {
        self.read(None, key, None)
    }

    /// Sets `key` to `value` at `scope`, or unsets it there when `value` is `None`. Unsetting
    /// a key that isn't set succeeds.
    pub fn set(&self, scope: Scope, key: &str, value: Option<&str>) -> Result<(), Error> {
        self.check_scope(scope)?;
        let out = match value {
            Some(v) => self.git(&["config", scope.flag(), "--replace-all", key, v])?,
            None => self.git(&["config", scope.flag(), "--unset-all", key])?,
        };
        match out.status.code() {
            Some(0) => Ok(()),
            // 5: unsetting a key that isn't there.
            Some(5) if value.is_none() => Ok(()),
            _ => Err(Error::Git(String::from_utf8_lossy(&out.stderr).trim().to_string())),
        }
    }

    fn get_bool(&self, scope: Option<Scope>, key: &str) -> Result<Option<bool>, Error> {
        Ok(self.read(scope, key, Some("bool"))?.as_deref().and_then(parse_bool))
    }

    fn settings_at(&self, scope: Option<Scope>) -> Result<Settings, Error> {
        Ok(Settings {
            user_name: self.read(scope, "user.name", None)?,
            user_email: self.read(scope, "user.email", None)?,
            pull_rebase: self.read(scope, "pull.rebase", None)?.as_deref().and_then(PullRebase::parse),
            fetch_prune: self.get_bool(scope, "fetch.prune")?,
            commit_gpgsign: self.get_bool(scope, "commit.gpgsign")?,
        })
    }

    /// The settings `scope` sets itself.
    pub fn settings(&self, scope: Scope) -> Result<Settings, Error> {
        self.settings_at(Some(scope))
    }

    /// The settings git uses here, every scope merged.
    pub fn effective(&self) -> Result<Settings, Error> {
        self.settings_at(None)
    }

    /// Writes every field of `settings` to `scope`: a `None` field unsets its key there.
    pub fn write(&self, scope: Scope, settings: &Settings) -> Result<(), Error> {
        self.set_user_name(scope, settings.user_name.as_deref())?;
        self.set_user_email(scope, settings.user_email.as_deref())?;
        self.set_pull_rebase(scope, settings.pull_rebase)?;
        self.set_fetch_prune(scope, settings.fetch_prune)?;
        self.set_commit_gpgsign(scope, settings.commit_gpgsign)
    }

    /// `user.name` at `scope`.
    pub fn user_name(&self, scope: Scope) -> Result<Option<String>, Error> {
        self.get(scope, "user.name")
    }

    /// Sets `user.name` at `scope`; `None` or a blank name unsets it.
    pub fn set_user_name(&self, scope: Scope, name: Option<&str>) -> Result<(), Error> {
        self.set(scope, "user.name", name.map(str::trim).filter(|n| !n.is_empty()))
    }

    /// `user.email` at `scope`.
    pub fn user_email(&self, scope: Scope) -> Result<Option<String>, Error> {
        self.get(scope, "user.email")
    }

    /// Sets `user.email` at `scope`; `None` or a blank address unsets it.
    pub fn set_user_email(&self, scope: Scope, email: Option<&str>) -> Result<(), Error> {
        self.set(scope, "user.email", email.map(str::trim).filter(|e| !e.is_empty()))
    }

    /// `pull.rebase` at `scope`.
    pub fn pull_rebase(&self, scope: Scope) -> Result<Option<PullRebase>, Error> {
        Ok(self.get(scope, "pull.rebase")?.as_deref().and_then(PullRebase::parse))
    }

    pub fn set_pull_rebase(&self, scope: Scope, mode: Option<PullRebase>) -> Result<(), Error> {
        self.set(scope, "pull.rebase", mode.map(PullRebase::as_str))
    }

    /// `fetch.prune` at `scope`.
    pub fn fetch_prune(&self, scope: Scope) -> Result<Option<bool>, Error> {
        self.get_bool(Some(scope), "fetch.prune")
    }

    pub fn set_fetch_prune(&self, scope: Scope, prune: Option<bool>) -> Result<(), Error> {
        self.set(scope, "fetch.prune", prune.map(|b| if b { "true" } else { "false" }))
    }

    /// `commit.gpgsign` at `scope`.
    pub fn commit_gpgsign(&self, scope: Scope) -> Result<Option<bool>, Error> {
        self.get_bool(Some(scope), "commit.gpgsign")
    }

    pub fn set_commit_gpgsign(&self, scope: Scope, sign: Option<bool>) -> Result<(), Error> {
        self.set(scope, "commit.gpgsign", sign.map(|b| if b { "true" } else { "false" }))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use std::process::Command;

    /// A throwaway repository and a global file standing in for the user's; removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gitux-git-config-{name}-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            std::fs::create_dir_all(dir.join("repo")).unwrap();
            let ok = Command::new("git").args(["init", "-q", "-b", "main"]).current_dir(dir.join("repo")).status().unwrap();
            assert!(ok.success());
            std::fs::write(dir.join("global"), "").unwrap();
            Scratch(dir)
        }

        fn config(&self) -> Config {
            Config::for_repo(&Repo::discover(&self.0.join("repo")).unwrap()).with_global_file(self.0.join("global"))
        }

        fn global(&self) -> Config {
            Config::global().with_global_file(self.0.join("global"))
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    #[test]
    fn identity_per_scope_with_local_over_global() {
        let s = Scratch::new("identity");
        let cfg = s.config();
        assert_eq!(cfg.user_name(Scope::Local).unwrap(), None);
        cfg.set_user_name(Scope::Global, Some("Global Me")).unwrap();
        cfg.set_user_email(Scope::Global, Some("me@home.example")).unwrap();
        cfg.set_user_email(Scope::Local, Some("  me@work.example ")).unwrap();

        assert_eq!(cfg.user_name(Scope::Global).unwrap().as_deref(), Some("Global Me"));
        assert_eq!(cfg.user_name(Scope::Local).unwrap(), None);
        assert_eq!(cfg.user_email(Scope::Local).unwrap().as_deref(), Some("me@work.example"));
        let eff = cfg.effective().unwrap();
        assert_eq!(eff.user_name.as_deref(), Some("Global Me"));
        assert_eq!(eff.user_email.as_deref(), Some("me@work.example"));

        // The global file is the stand-in, and a global-only Config reads it too.
        assert!(std::fs::read_to_string(s.0.join("global")).unwrap().contains("Global Me"));
        assert_eq!(s.global().user_email(Scope::Global).unwrap().as_deref(), Some("me@home.example"));
        assert_eq!(s.global().effective().unwrap().user_email.as_deref(), Some("me@home.example"));

        // Unsetting locally lets the global address show through; unsetting twice is fine.
        cfg.set_user_email(Scope::Local, None).unwrap();
        cfg.set_user_email(Scope::Local, Some("")).unwrap();
        assert_eq!(cfg.effective().unwrap().user_email.as_deref(), Some("me@home.example"));
    }

    #[test]
    fn pull_fetch_and_signing_round_trip() {
        let s = Scratch::new("typed");
        let cfg = s.config();
        assert_eq!(cfg.settings(Scope::Local).unwrap(), Settings::default());

        cfg.set_pull_rebase(Scope::Local, Some(PullRebase::RebaseMerges)).unwrap();
        cfg.set_fetch_prune(Scope::Global, Some(true)).unwrap();
        cfg.set_commit_gpgsign(Scope::Local, Some(false)).unwrap();
        cfg.set_commit_gpgsign(Scope::Global, Some(true)).unwrap();

        assert_eq!(cfg.pull_rebase(Scope::Local).unwrap(), Some(PullRebase::RebaseMerges));
        assert_eq!(cfg.pull_rebase(Scope::Global).unwrap(), None);
        assert_eq!(cfg.fetch_prune(Scope::Global).unwrap(), Some(true));
        assert_eq!(cfg.fetch_prune(Scope::Local).unwrap(), None);
        let eff = cfg.effective().unwrap();
        assert_eq!(eff.commit_gpgsign, Some(false));
        assert_eq!(eff.fetch_prune, Some(true));

        // git's other spellings read as the same values.
        cfg.set(Scope::Local, "pull.rebase", Some("yes")).unwrap();
        cfg.set(Scope::Local, "fetch.prune", Some("off")).unwrap();
        assert_eq!(cfg.pull_rebase(Scope::Local).unwrap(), Some(PullRebase::Rebase));
        assert_eq!(cfg.fetch_prune(Scope::Local).unwrap(), Some(false));

        // `write` sets a whole scope at once, unsetting what's None.
        let want = Settings { user_name: Some("Writer".into()), pull_rebase: Some(PullRebase::Merge), ..Settings::default() };
        cfg.write(Scope::Local, &want).unwrap();
        assert_eq!(cfg.settings(Scope::Local).unwrap(), want);
    }

    #[test]
    fn local_scope_needs_a_repository() {
        let s = Scratch::new("no-repo");
        let g = s.global();
        assert!(g.repo().is_none());
        assert!(g.set_user_name(Scope::Local, Some("x")).is_err());
        assert!(g.user_name(Scope::Local).is_err());
        g.set_user_name(Scope::Global, Some("Only Global")).unwrap();
        assert_eq!(g.user_name(Scope::Global).unwrap().as_deref(), Some("Only Global"));
    }
}
