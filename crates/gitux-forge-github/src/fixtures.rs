//! Recorded GitHub responses for `anomalyco/gitux`, for tests here and in the app: a
//! [`FixtureTransport`] that answers every request the client makes without the network.

use crate::{FixtureTransport, ForgeRemote, GitHub};

pub const PULLS: &str = include_str!("../fixtures/pulls_graphql.json");
pub const PULL_42: &str = include_str!("../fixtures/pull_42.json");
pub const CHECK_RUNS_42: &str = include_str!("../fixtures/check_runs_42.json");
pub const STATUS_42: &str = include_str!("../fixtures/status_42.json");
pub const REVIEWS_42: &str = include_str!("../fixtures/reviews_42.json");
pub const COMMITS_42: &str = include_str!("../fixtures/commits_42.json");
pub const ISSUES: &str = include_str!("../fixtures/issues.json");
pub const COMMIT_CHECKS: &str = include_str!("../fixtures/commit_checks_graphql.json");
pub const CREATE_PULL: &str = include_str!("../fixtures/create_pull.json");

/// `github.com/anomalyco/gitux`.
pub fn remote() -> ForgeRemote {
    ForgeRemote { host: "github.com".into(), owner: "anomalyco".into(), repo: "gitux".into() }
}

/// Every recorded response on its route.
pub fn transport() -> FixtureTransport {
    let r = "/repos/anomalyco/gitux";
    let sha = "4242424242424242424242424242424242424242";
    FixtureTransport::new()
        .route("POST graphql PullRequests", PULLS)
        .route("POST graphql CommitChecks", COMMIT_CHECKS)
        .route(&format!("GET {r}/pulls/42"), PULL_42)
        .route(&format!("GET {r}/commits/{sha}/check-runs"), CHECK_RUNS_42)
        .route(&format!("GET {r}/commits/{sha}/status"), STATUS_42)
        .route(&format!("GET {r}/pulls/42/reviews"), REVIEWS_42)
        .route(&format!("GET {r}/pulls/42/commits"), COMMITS_42)
        .route(&format!("GET {r}/issues"), ISSUES)
        .route(&format!("POST {r}/pulls"), CREATE_PULL)
}

/// A client over [`transport`].
pub fn client() -> GitHub<FixtureTransport> {
    GitHub::new(remote(), transport())
}
