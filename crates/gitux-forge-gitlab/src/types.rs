//! What gitux shows from GitLab, as plain data.
//!
//! These types are meant to merge with the GitHub crate's (`PullRequest`, `Issue`,
//! `CheckRun`) into a shared `gitux-forge` crate behind a `Forge` trait. The mapping:
//!
//! | GitLab here        | GitHub               | shared name (proposed) |
//! |--------------------|----------------------|------------------------|
//! | [`MergeRequest`]   | `PullRequest`        | `ChangeRequest`        |
//! | `iid`              | `number`             | `number`               |
//! | `source`/`target`  | `head`/`base`        | `source`/`target`      |
//! | [`Pipeline`]       | check suite          | `Checks`               |
//! | [`Job`]            | `CheckRun`           | `Check`                |
//! | [`Status`]         | status + conclusion  | `CheckStatus`          |
//! | [`Approvals`]      | reviews              | `Approvals`            |
//! | [`Issue`]          | `Issue`              | `Issue`                |
//!
//! Nothing here holds a GitLab-only shape: ids are numbers, times are Unix seconds, URLs are
//! strings.

/// Someone on GitLab.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct User {
    pub username: String,
    /// Their display name; may equal `username`.
    pub name: String,
}

/// Where a merge request stands. GitHub's pull request has the same states, `Locked` aside.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MrState {
    #[default]
    Open,
    Closed,
    Merged,
    /// Being merged right now.
    Locked,
}

impl MrState {
    pub fn parse(s: &str) -> Self {
        match s {
            "closed" => MrState::Closed,
            "merged" => MrState::Merged,
            "locked" => MrState::Locked,
            _ => MrState::Open,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            MrState::Open => "Open",
            MrState::Closed => "Closed",
            MrState::Merged => "Merged",
            MrState::Locked => "Merging",
        }
    }
}

/// A pipeline's or job's state, folded to what a client shows. GitLab's finer states
/// (`created`, `preparing`, `waiting_for_resource`, `scheduled`) count as `Pending`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum Status {
    #[default]
    Pending,
    Running,
    Success,
    Failed,
    Canceled,
    Skipped,
    /// Waiting for someone to start it.
    Manual,
}

impl Status {
    pub fn parse(s: &str) -> Self {
        match s {
            "running" => Status::Running,
            "success" => Status::Success,
            "failed" => Status::Failed,
            "canceled" | "canceling" => Status::Canceled,
            "skipped" => Status::Skipped,
            "manual" => Status::Manual,
            _ => Status::Pending,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Status::Pending => "Pending",
            Status::Running => "Running",
            Status::Success => "Passed",
            Status::Failed => "Failed",
            Status::Canceled => "Canceled",
            Status::Skipped => "Skipped",
            Status::Manual => "Manual",
        }
    }

    /// Whether it is still going: pending or running.
    pub fn active(self) -> bool {
        matches!(self, Status::Pending | Status::Running)
    }
}

/// One job of a pipeline: GitHub's `CheckRun`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Job {
    pub id: u64,
    pub name: String,
    pub stage: String,
    pub status: Status,
    pub web_url: String,
    /// Seconds it ran, once it started.
    pub duration: Option<f64>,
    /// A failure that is allowed: the pipeline still passes.
    pub allow_failure: bool,
}

/// A CI pipeline: the jobs run for one commit on one ref.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Pipeline {
    pub id: u64,
    pub status: Status,
    /// The branch or tag it ran for.
    pub ref_name: String,
    pub sha: String,
    pub web_url: String,
    /// Its jobs, in stage order; empty until read (lists leave them out).
    pub jobs: Vec<Job>,
}

/// Who approved a merge request and how many approvals it still needs.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Approvals {
    pub approved: bool,
    pub required: u32,
    pub left: u32,
    pub by: Vec<User>,
}

/// A merge request: GitHub's `PullRequest`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MergeRequest {
    /// Its number within the project (`!7`).
    pub iid: u64,
    pub title: String,
    pub description: String,
    pub author: User,
    pub state: MrState,
    pub draft: bool,
    /// The branch it merges, and the branch it merges into.
    pub source: String,
    pub target: String,
    /// The source branch's tip.
    pub sha: String,
    /// Whether the source branch lives in another project (a fork).
    pub from_fork: bool,
    pub web_url: String,
    /// Its latest pipeline, when known; lists fill it from the project's recent pipelines.
    pub pipeline: Option<Pipeline>,
    /// Filled when the merge request is read on its own.
    pub approvals: Option<Approvals>,
    /// Last updated, in Unix seconds.
    pub updated: i64,
}

/// A commit in a merge request.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CommitRef {
    pub id: String,
    pub title: String,
    pub author: String,
    /// Unix seconds.
    pub created: i64,
}

/// A merge request with everything its detail page shows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MergeRequestDetail {
    /// With `pipeline` (and its jobs) and `approvals` filled.
    pub mr: MergeRequest,
    pub commits: Vec<CommitRef>,
}

/// An issue.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Issue {
    pub iid: u64,
    pub title: String,
    pub author: User,
    /// Open or closed.
    pub open: bool,
    pub labels: Vec<String>,
    pub web_url: String,
    pub updated: i64,
}

/// The project as the API describes it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProjectInfo {
    pub id: u64,
    pub default_branch: String,
    pub web_url: String,
}

/// What the sidebar and toolbar show, read in one go.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Overview {
    pub project: ProjectInfo,
    /// Open merge requests, most recently updated first, each with its latest pipeline.
    pub merge_requests: Vec<MergeRequest>,
    pub issues: Vec<Issue>,
    /// Recent pipelines, newest first: the history's status dots come from these.
    pub pipelines: Vec<Pipeline>,
}

impl Overview {
    /// The newest pipeline for commit `sha`.
    pub fn pipeline_for_commit(&self, sha: &str) -> Option<&Pipeline> {
        self.pipelines.iter().find(|p| p.sha == sha)
    }

    /// The newest pipeline on `branch`.
    pub fn pipeline_for_branch(&self, branch: &str) -> Option<&Pipeline> {
        self.pipelines.iter().find(|p| p.ref_name == branch)
    }

    /// The open merge request from `branch`, not counting forks' branches of the same name.
    pub fn merge_request_for_branch(&self, branch: &str) -> Option<&MergeRequest> {
        self.merge_requests.iter().find(|m| m.source == branch && !m.from_fork)
    }
}

/// A merge request to create.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NewMergeRequest {
    pub source: String,
    pub target: String,
    pub title: String,
    pub description: String,
    pub draft: bool,
}

impl NewMergeRequest {
    /// The title GitLab is sent: a draft's starts with `Draft: `, which is how every GitLab
    /// version marks one.
    pub fn sent_title(&self) -> String {
        let t = self.title.trim();
        let marked = ["draft:", "[draft]", "(draft)"].iter().any(|p| t.to_ascii_lowercase().starts_with(p));
        if self.draft && !marked { format!("Draft: {t}") } else { t.to_string() }
    }
}
