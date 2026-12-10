//! Commit signatures: whether a commit is signed (GPG, SSH or X.509), and whether git could
//! verify the signature with the keys it trusts.
//!
//! Verifying runs the signing program, which can take a moment, so [`Repo::verify_commit`]
//! first reads the raw commit and only verifies when it carries a signature at all.

use crate::worktree::run_git;
use crate::{Error, Repo};

/// What verifying a commit's signature found, from git's `%G?`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureState {
    /// A good signature by a trusted key (`G`).
    Good,
    /// A good signature by a key not marked trusted (`U`).
    Untrusted,
    /// A good signature that has expired, or by a key that has (`X`, `Y`).
    Expired,
    /// A good signature by a revoked key (`R`).
    Revoked,
    /// A bad signature: the commit changed after signing, or the key doesn't match (`B`).
    Bad,
    /// Signed, but git couldn't check it: the key is missing, or no allowed-signers file is
    /// configured for SSH (`E`).
    Unverifiable,
}

impl SignatureState {
    fn from_code(code: &str) -> Option<SignatureState> {
        Some(match code {
            "G" => SignatureState::Good,
            "U" => SignatureState::Untrusted,
            "X" | "Y" => SignatureState::Expired,
            "R" => SignatureState::Revoked,
            "B" => SignatureState::Bad,
            "E" => SignatureState::Unverifiable,
            _ => return None,
        })
    }

    /// Whether the signature itself checks out (good, if perhaps untrusted or expired).
    pub fn is_valid(self) -> bool {
        matches!(self, SignatureState::Good | SignatureState::Untrusted | SignatureState::Expired)
    }

    /// A short description, as a badge says it.
    pub fn describe(self) -> &'static str {
        match self {
            SignatureState::Good => "Verified",
            SignatureState::Untrusted => "Signed, key not trusted",
            SignatureState::Expired => "Signed, expired",
            SignatureState::Revoked => "Signed, key revoked",
            SignatureState::Bad => "Bad signature",
            SignatureState::Unverifiable => "Signed, can't verify",
        }
    }
}

/// A commit's signature and what verifying it found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureCheck {
    pub state: SignatureState,
    /// Who signed it, as the key names them (`%GS`); empty when git couldn't tell.
    pub signer: String,
    /// The signing key's id or fingerprint (`%GK`).
    pub key: String,
}

impl Repo {
    /// Whether commit `id` is signed: `None` when it isn't, otherwise what verifying it found.
    pub fn verify_commit(&self, id: &str) -> Result<Option<SignatureCheck>, Error> {
        let raw = run_git(self.root(), &["cat-file", "commit", id], None)?;
        // The headers end at the first blank line; a signature is a `gpgsig` header.
        let headers = raw.split(|b| *b == b'\n').take_while(|l| !l.is_empty());
        let signed = headers.into_iter().any(|l| l.starts_with(b"gpgsig ") || l.starts_with(b"gpgsig-sha256 "));
        if !signed {
            return Ok(None);
        }
        let out = run_git(self.root(), &["show", "-s", "--format=%G?%x00%GS%x00%GK", id, "--"], None)?;
        let out = String::from_utf8_lossy(&out);
        let mut f = out.trim_end_matches('\n').split('\0');
        let code = f.next().unwrap_or_default();
        let state = SignatureState::from_code(code).unwrap_or(SignatureState::Unverifiable);
        Ok(Some(SignatureCheck { state, signer: f.next().unwrap_or_default().to_string(), key: f.next().unwrap_or_default().to_string() }))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gitux-signature-{name}-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).ok();
            std::fs::create_dir_all(dir.join("repo")).unwrap();
            let s = Scratch(dir);
            s.git(&["init", "-q", "-b", "main"]);
            for (k, v) in [("user.name", "Tester"), ("user.email", "t@example.com"), ("commit.gpgsign", "false")] {
                s.git(&["config", k, v]);
            }
            s
        }

        fn git(&self, args: &[&str]) -> String {
            let out = Command::new("git").args(args).current_dir(self.0.join("repo")).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        }

        fn repo(&self) -> Repo {
            Repo::discover(&self.0.join("repo")).unwrap()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    /// An SSH key to sign with, or `None` where ssh-keygen isn't installed.
    fn ssh_key(dir: &std::path::Path) -> Option<PathBuf> {
        let key = dir.join("key");
        let ok = Command::new("ssh-keygen").args(["-q", "-t", "ed25519", "-N", "", "-C", "t@example.com", "-f"]).arg(&key).status().ok()?;
        ok.success().then_some(key)
    }

    #[test]
    fn unsigned_commits_have_no_signature() {
        let s = Scratch::new("unsigned");
        s.git(&["commit", "-q", "--allow-empty", "-m", "plain"]);
        assert_eq!(s.repo().verify_commit("HEAD").unwrap(), None);
    }

    #[test]
    fn an_ssh_signature_verifies_once_its_signer_is_allowed() {
        let s = Scratch::new("ssh");
        let Some(key) = ssh_key(&s.0) else { return };
        s.git(&["config", "gpg.format", "ssh"]);
        // Not whatever signing program the user configured globally (an agent, say).
        s.git(&["config", "gpg.ssh.program", "ssh-keygen"]);
        s.git(&["config", "user.signingkey", key.to_str().unwrap()]);
        s.git(&["commit", "-q", "-S", "--allow-empty", "-m", "signed"]);
        s.git(&["config", "gpg.ssh.allowedSignersFile", "/nonexistent/gitux-allowed-signers"]);

        let check = s.repo().verify_commit("HEAD").unwrap().expect("it is signed");
        assert_eq!(check.state, SignatureState::Untrusted, "a good signature, but nobody is allowed yet: {check:?}");
        assert_eq!(check.signer, "");

        let public = std::fs::read_to_string(key.with_extension("pub")).unwrap();
        let allowed = s.0.join("allowed_signers");
        std::fs::write(&allowed, format!("t@example.com {public}")).unwrap();
        s.git(&["config", "gpg.ssh.allowedSignersFile", allowed.to_str().unwrap()]);
        let check = s.repo().verify_commit("HEAD").unwrap().unwrap();
        assert_eq!(check.state, SignatureState::Good, "{check:?}");
        assert_eq!(check.signer, "t@example.com");
        assert!(check.key.starts_with("SHA256:"), "{}", check.key);
    }

    #[test]
    fn reads_every_state_code() {
        assert_eq!(SignatureState::from_code("G"), Some(SignatureState::Good));
        assert_eq!(SignatureState::from_code("Y"), Some(SignatureState::Expired));
        assert_eq!(SignatureState::from_code("B"), Some(SignatureState::Bad));
        assert_eq!(SignatureState::from_code("N"), None);
        assert!(!SignatureState::Bad.is_valid() && SignatureState::Untrusted.is_valid());
    }
}
