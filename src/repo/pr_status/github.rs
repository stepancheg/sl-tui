use std::collections::HashMap;

use serde::Deserialize;

use crate::repo::pr_status::cmd::run_command;
use crate::repo::pr_status::status::PrCheck;
use crate::repo::pr_status::status::PrStatus;
use crate::repo::pr_status::status::pr_status_from_parts;

pub(crate) async fn fetch_github_statuses(
    owner: &str,
    repo: &str,
    numbers: &[u64],
) -> HashMap<u64, PrStatus> {
    let mut out = HashMap::new();
    // One GraphQL request per chunk so a long stack stays under the
    // query size GitHub accepts.
    for chunk in numbers.chunks(20) {
        let query = github_status_graphql_query(chunk);
        let argv = github_status_argv(owner, repo, &query);
        let Some(bytes) = run_command(argv).await else {
            continue;
        };
        for (number, status) in parse_github_status_response(&bytes) {
            out.insert(number, status);
        }
    }
    out
}

/// GitHub `statusCheckRollup.state`. ssl draws SUCCESS / PENDING /
/// FAILURE; ERROR is a failed rollup.
fn pr_check_from_github_rollup(state: &str) -> Option<PrCheck> {
    match state {
        "SUCCESS" => Some(PrCheck::Ok),
        "PENDING" | "EXPECTED" => Some(PrCheck::Pending),
        "FAILURE" | "ERROR" => Some(PrCheck::Failed),
        _ => None,
    }
}

fn github_status_graphql_query(numbers: &[u64]) -> String {
    let mut q =
        String::from("query($owner:String!,$name:String!){repository(owner:$owner,name:$name){");
    for number in numbers {
        q.push_str(&format!(
            "pr{number}:pullRequest(number:{number}){{number state reviewDecision commits(last:1){{nodes{{commit{{statusCheckRollup{{state}}}}}}}}}}"
        ));
    }
    q.push_str("}}");
    q
}

fn github_status_argv(owner: &str, repo: &str, query: &str) -> Vec<String> {
    let mut argv = Vec::new();
    argv.push(String::from("gh"));
    argv.push(String::from("api"));
    argv.push(String::from("graphql"));
    argv.push(String::from("-f"));
    argv.push(format!("query={query}"));
    argv.push(String::from("-f"));
    argv.push(format!("owner={owner}"));
    argv.push(String::from("-f"));
    argv.push(format!("name={repo}"));
    argv
}

fn parse_github_status_response(bytes: &[u8]) -> Vec<(u64, PrStatus)> {
    let Ok(root) = serde_json::from_slice::<GithubGraphql>(bytes) else {
        return Vec::new();
    };
    let Some(data) = root.data else {
        return Vec::new();
    };
    let Some(repo) = data.repository else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for pr in repo.0.values() {
        let Some(pr) = pr else {
            continue;
        };
        let check = pr
            .commits
            .as_ref()
            .and_then(|c| c.nodes.first())
            .and_then(|n| n.commit.as_ref())
            .and_then(|c| c.status_check_rollup.as_ref())
            .and_then(|r| r.state.as_deref())
            .and_then(pr_check_from_github_rollup);
        let review = pr.review_decision.as_deref().unwrap_or("");
        let state = pr.state.as_deref().unwrap_or("");
        out.push((pr.number, pr_status_from_parts(state, review, None, check)));
    }
    out
}

#[derive(Deserialize)]
struct GithubGraphql {
    data: Option<GithubData>,
}

#[derive(Deserialize)]
struct GithubData {
    repository: Option<GithubRepo>,
}

/// Alias map (`pr12`, `pr34`, ...). Null when that PR does not exist.
#[derive(Deserialize)]
struct GithubRepo(HashMap<String, Option<GithubPr>>);

#[derive(Deserialize)]
struct GithubPr {
    number: u64,
    state: Option<String>,
    #[serde(default, rename = "reviewDecision")]
    review_decision: Option<String>,
    commits: Option<GithubCommits>,
}

#[derive(Deserialize)]
struct GithubCommits {
    nodes: Vec<GithubCommitNode>,
}

#[derive(Deserialize)]
struct GithubCommitNode {
    commit: Option<GithubCommit>,
}

#[derive(Deserialize)]
struct GithubCommit {
    #[serde(default, rename = "statusCheckRollup")]
    status_check_rollup: Option<GithubRollup>,
}

#[derive(Deserialize)]
struct GithubRollup {
    state: Option<String>,
}

#[cfg(test)]
mod tests {
    use crate::repo::pr_status::github::github_status_argv;
    use crate::repo::pr_status::github::github_status_graphql_query;
    use crate::repo::pr_status::github::parse_github_status_response;
    use crate::repo::pr_status::github::pr_check_from_github_rollup;
    use crate::repo::pr_status::status::PrCheck;
    use crate::repo::pr_status::status::PrReview;
    use crate::repo::pr_status::status::PrStatus;

    #[test]
    fn test_pr_check_from_github_rollup() {
        assert_eq!(Some(PrCheck::Ok), pr_check_from_github_rollup("SUCCESS"));
        assert_eq!(
            Some(PrCheck::Pending),
            pr_check_from_github_rollup("PENDING")
        );
        assert_eq!(
            Some(PrCheck::Failed),
            pr_check_from_github_rollup("FAILURE")
        );
        assert_eq!(Some(PrCheck::Failed), pr_check_from_github_rollup("ERROR"));
        assert_eq!(None, pr_check_from_github_rollup(""));
    }

    #[test]
    fn test_parse_github_status_response() {
        let bytes = br#"{
          "data": {
            "repository": {
              "pr12": {
                "number": 12,
                "state": "OPEN",
                "reviewDecision": "APPROVED",
                "commits": {
                  "nodes": [
                    {"commit": {"statusCheckRollup": {"state": "SUCCESS"}}}
                  ]
                }
              },
              "pr13": null
            }
          }
        }"#;
        let got = parse_github_status_response(bytes);
        assert_eq!(1, got.len());
        assert_eq!(12, got[0].0);
        assert_eq!(
            PrStatus {
                review: PrReview::Approved,
                check: Some(PrCheck::Ok),
            },
            got[0].1
        );
    }

    #[test]
    fn test_github_status_command_argv() {
        assert_eq!(
            vec![
                String::from("gh"),
                String::from("api"),
                String::from("graphql"),
                String::from("-f"),
                String::from("query=Q"),
                String::from("-f"),
                String::from("owner=stepancheg"),
                String::from("-f"),
                String::from("name=sl-tui"),
            ],
            github_status_argv("stepancheg", "sl-tui", "Q")
        );
        let query = github_status_graphql_query(&[12, 34]);
        assert_eq!(true, query.contains("pr12:pullRequest(number:12)"));
        assert_eq!(true, query.contains("pr34:pullRequest(number:34)"));
    }
}
