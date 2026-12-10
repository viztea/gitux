//! Plain words for git's common failures: what went wrong and what to do,
//! shown over git's own message in the error bar.

/// A failure explained.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Explained {
  pub title: String,
  pub hint: String
}

fn e(title: impl Into<String>, hint: impl Into<String>) -> Option<Explained> {
  Some(Explained { title: title.into(), hint: hint.into() })
}

/// The word after `marker` in `raw`, up to a quote, colon, space or line end.
fn after<'a>(raw: &'a str, marker: &str) -> Option<&'a str> {
  let at = raw.find(marker)? + marker.len();
  let rest = raw[at..].trim_start_matches(['\'', '"', ' ']);
  let word = rest
    .split(|c: char| c == '\'' || c == '"' || c == ':' || c.is_whitespace())
    .next()?;
  (!word.is_empty()).then_some(word)
}

/// The files git lists, indented, after `marker`.
fn listed(raw: &str, marker: &str) -> Vec<String> {
  let Some(at) = raw.find(marker) else {
    return Vec::new();
  };
  raw[at..]
    .lines()
    .skip(1)
    .take_while(|l| l.starts_with('\t') || l.starts_with("  "))
    .map(|l| l.trim().to_string())
    .collect()
}

fn files_hint(files: &[String]) -> String {
  match files {
    [] => String::new(),
    [one] => format!(" ({one})"),
    [first, rest @ ..] => format!(" ({first} and {} more)", rest.len())
  }
}

/// `raw` (git's or a forge's message) explained, when it is a failure people
/// often meet.
pub(crate) fn explain(raw: &str) -> Option<Explained> {
  let low = raw.to_lowercase();
  let has = |s: &str| low.contains(s);

  if has("could not resolve host") || has("could not resolve hostname") {
    let host = after(raw, "resolve hostname")
      .or_else(|| after(raw, "resolve host"))
      .unwrap_or("the remote");
    return e(
      format!("Couldn't reach {host}"),
      "Check your internet connection, or the remote's address in Remotes."
    );
  }
  if has("connection timed out") ||
    has("operation timed out") ||
    has("connection refused") ||
    has("network is unreachable")
  {
    return e(
      "The remote didn't answer",
      "Check your connection (and any VPN or proxy), then try again."
    );
  }
  if has("host key verification failed") {
    return e(
      "SSH doesn't know this server yet",
      "Run `ssh -T git@<host>` in a terminal once and accept its key, then try again."
    );
  }
  if has("permission denied (publickey") {
    return e(
      "The remote refused your SSH key",
      "Load your key into the SSH agent (`ssh-add`) and make sure it's added to your account on \
       the forge. `ssh -T git@<host>` tests it."
    );
  }
  if has("terminal prompts disabled") ||
    has("could not read username") ||
    has("could not read password") ||
    has("authentication failed") ||
    has("invalid username or password")
  {
    return e(
      "The remote needs you to sign in",
      "gitux can't type a password. Set up a credential helper (`gh auth setup-git` for GitHub, \
       `glab auth setup-git` for GitLab), or use SSH: Settings › Git › Always connect over SSH."
    );
  }
  if has("repository not found") || (has("does not appear to be a git repository") && has("fatal"))
  {
    return e(
      "The remote repository wasn't found",
      "Check its address in Remotes, and that your account can see it."
    );
  }
  if has("[rejected]") && (has("fetch first") || has("non-fast-forward")) ||
    has("updates were rejected because the remote contains work")
  {
    return e(
      "The remote has commits you don't have",
      "Pull first to bring them in, then push again. (Force push replaces them instead.)"
    );
  }
  if has("[rejected]") && has("stale info") {
    return e(
      "The remote moved since you last fetched",
      "Fetch to see what changed, then push again."
    );
  }
  if has("protected branch") || has("gh006") || has("pre-receive hook declined") {
    return e(
      "The remote refused the push",
      "The branch is protected or a server rule declined it: push to another branch and open a \
       pull request."
    );
  }
  if has("has no upstream branch") ||
    has("no upstream configured") ||
    has("no tracking information")
  {
    return e(
      "This branch has no upstream yet",
      "Push it with \"Set upstream\" ticked, or pick which remote branch it tracks."
    );
  }
  if has("would be overwritten by") {
    let files = listed(raw, "would be overwritten by");
    return e(
      format!("You have changes that would be lost{}", files_hint(&files)),
      "Commit or stash them first, then try again."
    );
  }
  if has("untracked working tree files would be") {
    let files = listed(raw, "untracked working tree files would be");
    return e(
      format!("Untracked files are in the way{}", files_hint(&files)),
      "Move, delete or commit them first, then try again."
    );
  }
  if has("index.lock") && has("file exists") {
    return e(
      "Another git command is running in this repository",
      "Wait for it to finish. If nothing is running, a crashed git left .git/index.lock behind: \
       delete it."
    );
  }
  if has("conflict") &&
    (has("automatic merge failed") || has("could not apply") || has("merge conflict in"))
  {
    return e(
      "There are conflicts to resolve",
      "Open Local Changes to resolve the conflicted files, then continue or abort."
    );
  }
  if has("you have not concluded your merge") || has("merge_head exists") {
    return e(
      "A merge is still in progress",
      "Finish it (commit) or abort it from Local Changes first."
    );
  }
  if has("rebase-merge") && has("already") || has("it seems that there is already a rebase") {
    return e(
      "A rebase is still in progress",
      "Continue or abort it from Local Changes first."
    );
  }
  if has("refusing to merge unrelated histories") {
    return e(
      "The branches share no history",
      "They started separately, so git won't merge them by default."
    );
  }
  if has("not possible to fast-forward") ||
    has("diverging branches") ||
    has("need to specify how to reconcile")
  {
    return e(
      "Your branch and its upstream have both moved",
      "Pull with Merge or Rebase picked in the Pull popover to bring them together."
    );
  }
  if has("pathspec") && has("did not match") {
    let what = after(raw, "pathspec").unwrap_or("it");
    return e(
      format!("Nothing named {what}"),
      "Check the branch or file name; fetch if it's on the remote."
    );
  }
  if has("invalid reference") || has("is not a commit and a branch") {
    return e(
      "That branch or commit doesn't exist here",
      "Fetch to get the remote's branches, then try again."
    );
  }
  if has("a branch named") && has("already exists") {
    let name = after(raw, "a branch named").unwrap_or("that");
    return e(
      format!("A branch named {name} already exists"),
      "Pick another name, or check that one out."
    );
  }
  if has("is already checked out at") || has("is already used by worktree") {
    return e(
      "That branch is checked out in another worktree",
      "Open that worktree instead, or check out another branch there first."
    );
  }
  if has("please tell me who you are") ||
    has("unable to auto-detect email") ||
    has("empty ident name")
  {
    return e(
      "Git doesn't know your name and email yet",
      "Set them in Settings › Git › Identity."
    );
  }
  if has("gpg failed to sign") || has("failed to sign the data") || has("error: cannot run gpg") {
    return e(
      "Signing the commit failed",
      "Check that your signing key (user.signingKey) is available, or turn off signing in \
       Settings › Git."
    );
  }
  if has("nothing to commit") || has("no changes added to commit") {
    return e("Nothing to commit", "Stage some changes first.");
  }
  if has("not a git repository") {
    return e(
      "This folder isn't a git repository",
      "Open its repository's folder, or create one there."
    );
  }
  if has("detected dubious ownership") {
    return e(
      "Git doesn't trust this folder's owner",
      "It belongs to another user. If that's expected, add it to safe.directory: `git config \
       --global --add safe.directory <path>`."
    );
  }
  if has("hook declined") || (has("hook") && has("exited with")) {
    return e(
      "A git hook stopped it",
      "The repository's hook said no: its message is below."
    );
  }
  if has("git-lfs") && (has("not found") || has("command not found") || has("not installed")) {
    return e(
      "This repository needs Git LFS",
      "Install git-lfs (`git lfs install`), then try again."
    );
  }
  if has("http 401") || has("bad credentials") || has("401 unauthorized") {
    return e(
      "The forge didn't accept your sign-in",
      "Sign in again with `gh auth login` or `glab auth login`, then press F5."
    );
  }
  if has("http 403") || has("rate limit") {
    return e(
      "The forge refused the request",
      "You may lack access, or hit its rate limit: try again in a while."
    );
  }
  None
}

#[cfg(test)]
mod tests {
  use super::*;

  fn title(raw: &str) -> String {
    explain(raw).map(|e| e.title).unwrap_or_default()
  }

  #[test]
  fn common_git_failures_get_plain_words() {
    assert_eq!(
      title(
        "ssh: Could not resolve hostname github.com: Name or service not known\nfatal: Could not \
         read from remote repository."
      ),
      "Couldn't reach github.com"
    );
    assert_eq!(
      title(
        "git@github.com: Permission denied (publickey).\nfatal: Could not read from remote \
         repository."
      ),
      "The remote refused your SSH key"
    );
    assert_eq!(
      title("fatal: could not read Username for 'https://github.com': terminal prompts disabled"),
      "The remote needs you to sign in"
    );
    assert_eq!(
      title(" ! [rejected]        main -> main (fetch first)\nerror: failed to push some refs"),
      "The remote has commits you don't have"
    );
    assert_eq!(
      title(
        "error: Your local changes to the following files would be overwritten by \
         checkout:\n\tsrc/a.rs\n\tsrc/b.rs\nPlease commit your changes or stash them before you \
         switch branches.\nAborting"
      ),
      "You have changes that would be lost (src/a.rs and 1 more)"
    );
    assert_eq!(
      title("fatal: Unable to create '/r/.git/index.lock': File exists."),
      "Another git command is running in this repository"
    );
    assert_eq!(
      title("fatal: invalid reference: no-such-branch"),
      "That branch or commit doesn't exist here"
    );
    assert_eq!(
      title("Author identity unknown\n\n*** Please tell me who you are."),
      "Git doesn't know your name and email yet"
    );
  }

  #[test]
  fn anything_else_is_left_as_git_says_it() {
    assert_eq!(explain("fatal: something nobody has seen before"), None);
  }
}
