//! GitLab for gitux: gitlab.com and self-hosted GitLab, over the REST API v4.
//!
//! - [`remote`] finds the GitLab project a repository's remotes point at (ssh and https,
//!   nested groups, self-hosted hosts `glab` is configured for) and builds its web URLs.
//! - [`auth`] borrows a token from the `glab` CLI or `GITLAB_TOKEN`; gitux stores none.
//! - [`Client`] reads merge requests, issues and pipelines, and creates a merge request, over
//!   a [`Transport`]: [`HttpTransport`] in the app, [`fake::FakeTransport`] in tests, which
//!   answers from recorded JSON and never touches the network.
//!
//! The plain types ([`MergeRequest`], [`Issue`], [`Pipeline`], [`Job`], ...) carry nothing
//! GitLab-specific in their shape and mirror the GitHub crate's naming where it is natural
//! (`MergeRequest` ~ `PullRequest`, `Job` ~ `CheckRun`). They are meant to merge with
//! GitHub's into a shared `gitux-forge` crate and trait; see [`types`].
//!
//! Every call blocks: run them off the UI thread.

#![forbid(unsafe_code)]

pub mod account;
pub mod auth;
mod client;
pub mod draft;
pub mod fake;
pub mod remote;
pub mod types;

pub use account::{Account, CreatedProject, Namespace, NewProject, Visibility, path_from_name};
pub use client::{Client, HttpTransport, Method, Transport};
pub use remote::Project;
pub use types::*;

/// What went wrong talking to GitLab. No variant ever carries a token.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum Error {
    /// No token: neither `glab` nor `GITLAB_TOKEN` gave one for this host.
    #[error("Not signed in to {0}")]
    SignedOut(String),
    /// GitLab answered with an error status.
    #[error("GitLab answered {status}: {message}")]
    Http { status: u16, message: String },
    /// The request didn't get an answer.
    #[error("Couldn't reach GitLab: {0}")]
    Network(String),
    /// The answer wasn't what the API documents.
    #[error("Unexpected answer from GitLab: {0}")]
    Decode(String),
}
