//! Git access for gitux, kept free of any UI so it can be tested on its own.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0} is not inside a git repository")]
    NotARepo(PathBuf),
}

/// A repository on disk, found from any path inside its working tree.
#[derive(Debug, Clone)]
pub struct Repo {
    root: PathBuf,
}

impl Repo {
    /// Walks up from `path` to the directory that holds `.git`.
    pub fn discover(path: &Path) -> Result<Self, Error> {
        path.ancestors()
            .find(|dir| dir.join(".git").exists())
            .map(|root| Repo { root: root.to_path_buf() })
            .ok_or_else(|| Error::NotARepo(path.to_path_buf()))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The directory name, as a sidebar would show it.
    pub fn name(&self) -> String {
        self.root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.root.display().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_this_repo_from_a_subdirectory() {
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        let repo = Repo::discover(here).expect("the gitux checkout is a git repo");
        assert!(repo.root().join(".git").exists());
        assert!(here.starts_with(repo.root()));
    }
}
