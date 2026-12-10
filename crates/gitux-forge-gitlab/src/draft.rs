//! Pure helpers around merge requests: a new one's title and description from
//! its commits, and the git commands that check one out.

use crate::MergeRequest;

/// A title from a branch name: its last part, words split on `-` and `_`, the
/// first one capitalised. `feature/login-form` reads "Login form".
pub fn title_from_branch(branch: &str) -> String {
  let leaf = branch.rsplit('/').next().unwrap_or(branch);
  let words = leaf.replace(['-', '_'], " ");
  let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
  let mut chars = words.chars();
  match chars.next() {
    Some(c) => c.to_uppercase().chain(chars).collect(),
    None => branch.to_string()
  }
}

/// A new merge request's title and description from the commits it brings
/// (subject, body), newest first, as GitLab drafts them: one commit gives its
/// own subject and body; several give the branch's name as the title and a list
/// of their subjects.
pub fn from_commits(branch: &str, commits: &[(String, String)]) -> (String, String) {
  match commits {
    [] => (title_from_branch(branch), String::new()),
    [(subject, body)] => (subject.trim().to_string(), body.trim().to_string()),
    many => {
      // Oldest first reads as the story of the branch.
      let list: Vec<String> = many
        .iter()
        .rev()
        .map(|(s, _)| format!("- {}", s.trim()))
        .collect();
      (title_from_branch(branch), list.join("\n"))
    }
  }
}

/// The git commands (arguments after `git`) that check out `mr`'s source branch
/// from `remote`, given the local branches. A branch in this project is fetched
/// and tracked under its own name; a fork's comes from the merge request's ref
/// into `mr/<iid>`.
pub fn checkout_steps(mr: &MergeRequest, remote: &str, local: &[String]) -> Vec<Vec<String>> {
  let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
  if mr.from_fork {
    let branch = format!("mr/{}", mr.iid);
    let fetch = s(&[
      "fetch",
      remote,
      &format!("refs/merge-requests/{}/head", mr.iid)
    ]);
    if local.contains(&branch) {
      return vec![
        fetch,
        s(&["checkout", &branch]),
        s(&["merge", "--ff-only", "FETCH_HEAD"]),
      ];
    }
    return vec![fetch, s(&["checkout", "-b", &branch, "FETCH_HEAD"])];
  }
  let src = mr.source.as_str();
  let fetch = s(&[
    "fetch",
    remote,
    &format!("+refs/heads/{src}:refs/remotes/{remote}/{src}")
  ]);
  if local.iter().any(|b| b == src) {
    vec![fetch, s(&["checkout", src])]
  } else {
    vec![
      fetch,
      s(&["checkout", "-b", src, "--track", &format!("{remote}/{src}")]),
    ]
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn c(s: &str, b: &str) -> (String, String) {
    (s.into(), b.into())
  }

  #[test]
  fn titles_from_branches() {
    assert_eq!(title_from_branch("feature/login-form"), "Login form");
    assert_eq!(title_from_branch("fix_the__thing"), "Fix the thing");
    assert_eq!(title_from_branch("x"), "X");
    assert_eq!(title_from_branch("---"), "---");
  }

  #[test]
  fn one_commit_gives_its_message() {
    let (t, d) = from_commits(
      "feature/login",
      &[c("Add the login form", "It validates.\n")]
    );
    assert_eq!(
      (t.as_str(), d.as_str()),
      ("Add the login form", "It validates.")
    );
  }

  #[test]
  fn several_commits_give_the_branch_and_a_list() {
    let (t, d) = from_commits("feature/login-form", &[c("Second", ""), c("First", "body")]);
    assert_eq!(t, "Login form");
    assert_eq!(d, "- First\n- Second");
    assert_eq!(
      from_commits("feature/x", &[]),
      ("X".to_string(), String::new())
    );
  }

  #[test]
  fn checkout_of_a_branch_here() {
    let mr = MergeRequest {
      iid: 7,
      source: "feature/login".into(),
      ..Default::default()
    };
    let steps = checkout_steps(&mr, "origin", &[]);
    assert_eq!(
      steps,
      [
        vec![
          "fetch",
          "origin",
          "+refs/heads/feature/login:refs/remotes/origin/feature/login"
        ],
        vec![
          "checkout",
          "-b",
          "feature/login",
          "--track",
          "origin/feature/login"
        ],
      ]
    );
    let steps = checkout_steps(&mr, "origin", &["feature/login".into()]);
    assert_eq!(steps[1], ["checkout", "feature/login"]);
  }

  #[test]
  fn checkout_of_a_forks_branch() {
    let mr = MergeRequest {
      iid: 10,
      source: "patch-1".into(),
      from_fork: true,
      ..Default::default()
    };
    let steps = checkout_steps(&mr, "origin", &[]);
    assert_eq!(
      steps,
      [
        vec!["fetch", "origin", "refs/merge-requests/10/head"],
        vec!["checkout", "-b", "mr/10", "FETCH_HEAD"]
      ]
    );
    let steps = checkout_steps(&mr, "origin", &["mr/10".into()]);
    assert_eq!(
      steps[1..],
      [
        vec!["checkout", "mr/10"],
        vec!["merge", "--ff-only", "FETCH_HEAD"]
      ]
    );
  }
}
