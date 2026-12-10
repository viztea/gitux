//! The Signature row in a commit's details: shown only for signed commits, with a badge saying
//! whether git verified the signature, who signed and with which key. Verifying runs the
//! signing program, so it happens off the UI thread and the badge appears when it's done.

use gitux_git::signature::{SignatureCheck, SignatureState};
use rune::{El, oklch, row, text};

use crate::State;
use crate::style;

/// A verification running in the background: which commit, and what it found.
pub type Verifying = rune::Latest<(String, Option<SignatureCheck>)>;

impl State {
    /// Starts verifying the signature of the commit whose details show; called when one is
    /// selected.
    pub(crate) fn check_signature(&mut self) {
        let id = match &self.detail {
            Some(Ok(d)) => d.id.clone(),
            _ => {
                self.tools.signature = None;
                return;
            }
        };
        if self.tools.signature.as_ref().is_some_and(|(i, _)| *i == id) {
            return;
        }
        self.tools.signature = None;
        let Some(root) = self.repo.as_ref().map(|r| r.root().to_path_buf()) else { return };
        if let Some(w) = &self.waker {
            self.tools.verifying.set_waker(w.clone());
        }
        self.tools.verifying.request((root, id), |(root, id)| {
            let check = gitux_git::Repo::discover(&root).ok().and_then(|r| r.verify_commit(&id).ok()).flatten();
            (id, check)
        });
    }

    /// Takes a finished verification. Returns whether anything changed.
    pub(crate) fn poll_signature(&mut self) -> bool {
        let Some((id, check)) = self.tools.verifying.take() else { return false };
        let showing = matches!(&self.detail, Some(Ok(d)) if d.id == id);
        if showing {
            self.tools.signature = Some((id, check));
        }
        showing
    }
}

/// The badge for commit `id`'s signature, when the commit is signed.
pub fn badge(s: &State, id: &str) -> Option<El> {
    let (checked, check) = s.tools.signature.as_ref()?;
    let SignatureCheck { state, signer, key } = check.as_ref().filter(|_| checked == id)?;
    let (icon, color) = match state {
        SignatureState::Good => (&crate::icons::SIGNED, oklch(0.74, 0.14, 150.0)),
        SignatureState::Untrusted | SignatureState::Expired => (&crate::icons::SIGNED, style::dim()),
        SignatureState::Unverifiable => (&crate::icons::SIGNED, style::faint()),
        SignatureState::Bad | SignatureState::Revoked => (&crate::icons::WARNING, style::danger()),
    };
    let mut r = row()
        .key("signature-badge")
        .gap(style::ICON_GAP)
        .items_center()
        .min_w(0.0)
        .child(rune::icon(icon, style::ICON).color(color))
        .child(text(state.describe()).font(style::BODY).color(color));
    let who = if signer.is_empty() { key.clone() } else { format!("{signer} · {key}") };
    if !who.trim().is_empty() {
        r = r.child(text(who).font(style::MONO_SMALL).color(style::faint()).truncate().min_w(0.0).shrink());
    }
    Some(r)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use crate::tools::testing::*;

    #[test]
    fn a_signed_commit_shows_its_signature_and_an_unsigned_one_none() {
        let repo = Scratch::new("signature");
        repo.commit("a.txt", "a\n", "unsigned");
        let key = repo.0.join(".git/test-key");
        let made = std::process::Command::new("ssh-keygen").args(["-q", "-t", "ed25519", "-N", "", "-C", "t@example.com", "-f"]).arg(&key).status();
        if !made.is_ok_and(|s| s.success()) {
            return;
        }
        let public = std::fs::read_to_string(key.with_extension("pub")).unwrap();
        let allowed = repo.0.join(".git/allowed_signers");
        std::fs::write(&allowed, format!("t@example.com {public}")).unwrap();
        for (k, v) in [
            ("gpg.format", "ssh"),
            ("gpg.ssh.program", "ssh-keygen"),
            ("user.signingkey", key.to_str().unwrap()),
            ("gpg.ssh.allowedSignersFile", allowed.to_str().unwrap()),
        ] {
            repo.git(&["config", k, v]);
        }
        std::fs::write(repo.0.join("a.txt"), "b\n").unwrap();
        repo.git(&["commit", "-q", "-S", "-am", "signed"]);

        let mut rt = repo.open();
        rt.update(|s, _| s.commit_tab = crate::detail::CommitTab::Commit);
        let signed = rt.state.commits[0].id.clone();
        press(&mut rt, &format!("commit:{signed}"));
        for _ in 0..300 {
            if rt.state.tools.signature.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            rt.update(|s, _| {
                s.poll_signature();
            });
        }
        settle(&mut rt);
        let check = rt.state.tools.signature.clone().and_then(|(_, c)| c).expect("checked as signed");
        assert_eq!(check.state, gitux_git::signature::SignatureState::Good);
        assert!(rt.find("signature-badge").is_some(), "the signed commit has a badge");
        assert!(says(&rt, "Verified"));

        let unsigned = rt.state.commits[1].id.clone();
        press(&mut rt, &format!("commit:{unsigned}"));
        assert!(rt.find("signature-badge").is_none(), "the last commit's badge doesn't linger");
        for _ in 0..300 {
            if rt.state.tools.signature.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            rt.update(|s, _| {
                s.poll_signature();
            });
        }
        assert_eq!(rt.state.tools.signature, Some((unsigned, None)), "checked, and unsigned");
    }
}
