<p align="center">
  <img src="apps/gitux/assets/logo.svg" width="96" alt="">
</p>

<h1 align="center">gitux</h1>

<p align="center">A fast, <a href="https://git-fork.com">Fork</a>-like Git client for Linux, written in Rust.</p>

<p align="center">
  <img src="docs/screenshot.png" alt="gitux showing a repository's commit history, with a commit's changed file and its diff below">
</p>

gitux is a desktop Git client built for Linux first. It's dense and keyboard-friendly, it
draws on the GPU with [Rune](https://github.com/anomalyco/rune), and it uses your own `git`
for everything that changes a repository, so hooks, signing, credentials and config behave
as they do on the command line.

> [!NOTE]
> **Built with AI.** Most of gitux's code, tests and docs were written by an AI coding
> assistant (Anthropic's Claude), working from its maintainer's direction and feedback. It's
> tested, but it's young software: keep backups of anything important, and report what
> breaks.

## Features

**Local changes**
- Stage and unstage files, folders, hunks or single lines; discard with confirmation.
- Flat list or folder tree, with a side-by-side or unified diff, word wrap and whitespace
  toggles.
- Commit with a summary and description, amend, and see why a hook refused a commit.
- Stash, apply, pop and drop.

**History**
- A commit graph of every branch, with search by message, author, hash or branch.
- Commit details: message, signature, changed files and their diffs, and a file tree at
  that commit.
- From a commit's menu: check out, branch, tag, cherry-pick, revert, reset, bisect, save as
  a patch, and copy its SHA or message.
- Edit history in place: **Edit Message**, **Squash into Parent**, **Fixup into Parent** and
  **Drop**, or squash and drop several commits picked with Ctrl and Shift. Rewording and
  squashing don't touch your files and work with local changes in place.
- Interactive rebase: reorder, reword, edit, squash, fixup and drop in one dialog.
- File history and blame.

**Branches and remotes**
- Branches, remotes, tags, stashes, worktrees and submodules in the sidebar, with a filter.
- Fetch, pull and push, with upstream tracking and force-with-lease.
- Merge and rebase, and a merge view for conflicts: take ours, theirs or both.
- Worktrees show when they have uncommitted changes, and open in their own tab.
- The reflog, to find and restore lost commits.

**GitHub and GitLab**
- Pull requests and merge requests, issues, and CI checks and pipelines.
- Create a pull request or merge request from the current branch, or check one out.
- Create a GitHub or GitLab repository from a local one and push to it.
- Open the repository, a commit or a branch on the web.

**Everywhere**
- Tabs: several repositories open at once, restored on the next launch.
- A command palette (`Ctrl+Shift+P`) and quick open for branches, tags and commits (`Ctrl+P`).
- The window follows changes you make from a terminal as they happen. `F5` rereads the
  repository.
- Settings for general behaviour, appearance, git, diffs, commits, key bindings and more.

## Install

### Arch Linux and derivatives

The PKGBUILD builds the commit you have checked out:

```bash
cd packaging/arch && makepkg -si
```

Run the same command again to upgrade. Uncommitted changes aren't packaged.

### From source

You need a recent stable Rust toolchain (edition 2024), `git`, and Vulkan, Wayland or X11
libraries for the window.

```bash
cargo build --profile dist -p gitux
```

The binary is `target/dist/gitux`. Use `cargo run --release -p gitux` for a quicker build
while working on gitux.

### Optional tools

| Tool | For |
| --- | --- |
| [`gh`](https://cli.github.com) | GitHub pull requests, checks and repository creation (`gh auth login`) |
| [`glab`](https://gitlab.com/gitlab-org/cli) | GitLab merge requests, pipelines and project creation (`glab auth login`) |
| `git-lfs` | Git LFS files |

gitux never stores a token. It borrows one from `gh` or `glab`, or from `GH_TOKEN`,
`GITHUB_TOKEN` or `GITLAB_TOKEN`.

## Usage

```bash
gitux                 # reopen the last tabs, or show the welcome screen
gitux path/to/repo    # open a repository
```

### Keyboard shortcuts

`Ctrl` is `Cmd` on macOS. Press `?` for the full list in the app; every binding can be
changed in Settings.

| Keys | Action |
| --- | --- |
| `Ctrl+Shift+P` | Command palette |
| `Ctrl+P` | Go to a branch, tag or commit |
| `Ctrl+1` / `Ctrl+2` | Local Changes / All Commits |
| `Ctrl+F` | Search commits |
| `Ctrl+Enter` | Commit, in the commit message |
| `Ctrl+Shift+F` / `L` / `K` | Fetch / Pull / Push |
| `Ctrl+Shift+B` | New branch |
| `Ctrl+Shift+S` | Stash changes |
| `Ctrl+O` | Open a repository |
| `F5` | Refresh |
| `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | Zoom in / out / reset |
| `Ctrl+,` | Settings |

### Files and environment

gitux keeps its files in `$XDG_CONFIG_HOME/gitux` (usually `~/.config/gitux`):
`settings.toml`, the open `tabs`, and the `recent` repositories.

| Variable | Effect |
| --- | --- |
| `GITUX_CONFIG_DIR` | Keep every gitux file in this folder instead |
| `GITUX_FONT` | Use this font family for the UI; `bundled` uses the bundled Inter |

## Development

The workspace has one app and three libraries:

| Crate | What it holds |
| --- | --- |
| `apps/gitux` | The app: views, dialogs and state |
| `crates/gitux-git` | Git access with no UI: status, history, graph, rebase, history edits, operations |
| `crates/gitux-forge-github` | GitHub API: pull requests, issues, checks, repository creation |
| `crates/gitux-forge-gitlab` | GitLab API: merge requests, issues, pipelines, project creation |

```bash
cargo test --workspace
cargo clippy --workspace --all-targets
```

Tests run against throwaway repositories and recorded API responses; none of them use the
network.

Debug builds can render a screen to a PNG without opening a window, which is handy for
checking a layout:

```bash
cargo run -p gitux -- --scene changes --snap out.png
```

## License

MIT
