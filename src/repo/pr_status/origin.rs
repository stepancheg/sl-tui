use std::collections::HashMap;

use serde::Deserialize;
use tokio_util::task::AbortOnDropHandle;

use crate::repo::pr_status::cmd::run_command;
use crate::repo::pr_status::status::PrCheck;
use crate::repo::pr_status::status::PrMergeQueue;
use crate::repo::pr_status::status::PrStatus;
use crate::repo::pr_status::status::pr_status_from_parts;

pub(crate) async fn fetch_origin_statuses(
    org: &str,
    name: &str,
    numbers: &[u64],
) -> HashMap<u64, PrStatus> {
    let mut out = HashMap::new();
    for chunk in numbers.chunks(4) {
        let mut handles = Vec::new();
        for number in chunk {
            let org = org.to_owned();
            let name = name.to_owned();
            let number = *number;
            handles.push(AbortOnDropHandle::new(tokio::spawn(async move {
                let argv = origin_status_argv(&org, &name, number);
                let bytes = run_command(argv).await?;
                let status = parse_origin_status_response(&bytes)?;
                Some((number, status))
            })));
        }
        for handle in handles {
            match handle.await {
                Ok(Some((number, status))) => {
                    out.insert(number, status);
                }
                Ok(None) => {}
                Err(_) => {}
            }
        }
    }
    out
}

fn origin_status_argv(org: &str, name: &str, number: u64) -> Vec<String> {
    let mut argv = Vec::new();
    argv.push(String::from("origin"));
    argv.push(String::from("pr"));
    argv.push(String::from("view"));
    argv.push(number.to_string());
    argv.push(String::from("-R"));
    argv.push(format!("{org}/{name}"));
    argv.push(String::from("--json"));
    argv.push(String::from(
        "number,status,headSha,reviewDecision,ciState,mergeQueue",
    ));
    argv
}

fn parse_origin_status_response(bytes: &[u8]) -> Option<PrStatus> {
    let view: OriginView = serde_json::from_slice(bytes).ok()?;
    let check = view.ci_state.as_ref().and_then(origin_check_rollup);
    let merge_queue = origin_merge_queue(&view);
    Some(pr_status_from_parts(
        &view.status,
        &view.review_decision,
        merge_queue,
        check,
    ))
}

#[derive(Deserialize)]
struct OriginView {
    #[serde(default)]
    number: Option<u64>,
    status: String,
    #[serde(default, rename = "headSha")]
    head_sha: Option<String>,
    #[serde(default, rename = "reviewDecision")]
    review_decision: String,
    #[serde(default, rename = "ciState")]
    ci_state: Option<OriginCiState>,
    #[serde(default, rename = "mergeQueue")]
    merge_queue: Option<OriginMergeQueue>,
}

#[derive(Deserialize)]
struct OriginMergeQueue {
    #[serde(default)]
    status: String,
    #[serde(default)]
    members: Vec<OriginMergeQueueMember>,
}

#[derive(Deserialize)]
struct OriginMergeQueueMember {
    number: u64,
    #[serde(default, rename = "headSha")]
    head_sha: String,
}

#[derive(Deserialize)]
struct OriginCiState {
    #[serde(default, rename = "checkRunGroups")]
    check_run_groups: Vec<OriginCheckGroup>,
}

#[derive(Deserialize)]
struct OriginCheckGroup {
    #[serde(default, rename = "checkRuns")]
    check_runs: Vec<OriginCheckRun>,
}

#[derive(Deserialize)]
struct OriginCheckRun {
    #[serde(default)]
    status: String,
    #[serde(default)]
    conclusion: Option<String>,
}

/// Map Origin's `mergeQueue` summary onto the active or failed
/// merge-queue state for this PR.
fn origin_merge_queue(view: &OriginView) -> Option<PrMergeQueue> {
    let queue = view.merge_queue.as_ref()?;
    match queue.status.to_ascii_lowercase().as_str() {
        "queued" => Some(PrMergeQueue::Queued),
        "validating" | "merging" => Some(PrMergeQueue::Landing),
        "evicted" => {
            // An evicted entry can linger after a new commit is pushed;
            // only treat it as current when this PR's head matches the
            // queued member SHA (or when SHA info is absent).
            if merge_queue_matches_head(view, queue) {
                Some(PrMergeQueue::Failed)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// True unless the PR and the matching merge-queue member both carry
/// head SHAs and they disagree.
fn merge_queue_matches_head(view: &OriginView, queue: &OriginMergeQueue) -> bool {
    let Some(number) = view.number else {
        return true;
    };
    let Some(head_sha) = view.head_sha.as_deref() else {
        return true;
    };
    if head_sha.is_empty() {
        return true;
    }
    let Some(member) = queue.members.iter().find(|m| m.number == number) else {
        return true;
    };
    if member.head_sha.is_empty() {
        return true;
    }
    member.head_sha == head_sha
}

/// Roll check runs up the way Origin's commit rollup does: a failure
/// wins over pending, pending wins over success. No runs means no
/// glyph.
fn origin_check_rollup(ci: &OriginCiState) -> Option<PrCheck> {
    let mut saw_run = false;
    let mut pending = false;
    let mut failed = false;
    for group in &ci.check_run_groups {
        for run in &group.check_runs {
            saw_run = true;
            let status = run.status.to_ascii_lowercase();
            if status != "completed" {
                // queued, in_progress, rerequested, failing: not done.
                pending = true;
                continue;
            }
            let conclusion = run.conclusion.as_deref().unwrap_or("").to_ascii_lowercase();
            match conclusion.as_str() {
                "success" | "neutral" | "skipped" => {}
                _ => {
                    // failure, cancelled, timed_out, action_required,
                    // stale, or a completed run with no conclusion.
                    failed = true;
                }
            }
        }
    }
    if !saw_run {
        return None;
    }
    if failed {
        return Some(PrCheck::Failed);
    }
    if pending {
        return Some(PrCheck::Pending);
    }
    Some(PrCheck::Ok)
}

#[cfg(test)]
mod tests {
    use crate::repo::pr_status::origin::origin_status_argv;
    use crate::repo::pr_status::origin::parse_origin_status_response;
    use crate::repo::pr_status::status::PrCheck;
    use crate::repo::pr_status::status::PrReview;
    use crate::repo::pr_status::status::PrStatus;

    #[test]
    fn test_parse_origin_status_response() {
        let bytes = br#"{
          "number": 7,
          "status": "open",
          "reviewDecision": "CHANGES_REQUESTED",
          "ciState": {
            "checkRunGroups": [
              {
                "checkRuns": [
                  {"status": "completed", "conclusion": "success"},
                  {"status": "completed", "conclusion": "failure"}
                ]
              }
            ]
          }
        }"#;
        assert_eq!(
            Some(PrStatus {
                review: PrReview::ChangesRequested,
                check: Some(PrCheck::Failed),
            }),
            parse_origin_status_response(bytes)
        );
        let pending = br#"{
          "status": "open",
          "reviewDecision": "",
          "ciState": {
            "checkRunGroups": [
              {"checkRuns": [{"status": "in_progress", "conclusion": null}]}
            ]
          }
        }"#;
        assert_eq!(
            Some(PrStatus {
                review: PrReview::Unreviewed,
                check: Some(PrCheck::Pending),
            }),
            parse_origin_status_response(pending)
        );
        let empty =
            br#"{"status":"merged","reviewDecision":"APPROVED","ciState":{"checkRunGroups":[]}}"#;
        assert_eq!(
            Some(PrStatus {
                review: PrReview::Merged,
                check: None,
            }),
            parse_origin_status_response(empty)
        );
    }

    #[test]
    fn test_origin_merge_queue_statuses() {
        let queued = br#"{
          "number": 10,
          "status": "open",
          "headSha": "aaaa",
          "reviewDecision": "APPROVED",
          "mergeQueue": {
            "status": "queued",
            "members": [{"number": 10, "headSha": "aaaa"}]
          }
        }"#;
        assert_eq!(
            Some(PrStatus {
                review: PrReview::LandQueued,
                check: None,
            }),
            parse_origin_status_response(queued)
        );

        let validating = br#"{
          "number": 10,
          "status": "open",
          "headSha": "aaaa",
          "reviewDecision": "APPROVED",
          "mergeQueue": {
            "status": "validating",
            "members": [{"number": 10, "headSha": "aaaa"}]
          }
        }"#;
        assert_eq!(
            Some(PrStatus {
                review: PrReview::Landing,
                check: None,
            }),
            parse_origin_status_response(validating)
        );

        let merging = br#"{
          "number": 10,
          "status": "open",
          "headSha": "aaaa",
          "reviewDecision": "APPROVED",
          "mergeQueue": {
            "status": "merging",
            "members": [{"number": 10, "headSha": "aaaa"}]
          }
        }"#;
        assert_eq!(
            Some(PrStatus {
                review: PrReview::Landing,
                check: None,
            }),
            parse_origin_status_response(merging)
        );

        let evicted_current = br#"{
          "number": 10,
          "status": "open",
          "headSha": "aaaa",
          "reviewDecision": "APPROVED",
          "mergeQueue": {
            "status": "evicted",
            "members": [{"number": 10, "headSha": "aaaa"}]
          }
        }"#;
        assert_eq!(
            Some(PrStatus {
                review: PrReview::LandFailed,
                check: None,
            }),
            parse_origin_status_response(evicted_current)
        );

        let evicted_stale = br#"{
          "number": 10,
          "status": "open",
          "headSha": "bbbb",
          "reviewDecision": "APPROVED",
          "mergeQueue": {
            "status": "evicted",
            "members": [{"number": 10, "headSha": "aaaa"}]
          }
        }"#;
        assert_eq!(
            Some(PrStatus {
                review: PrReview::Approved,
                check: None,
            }),
            parse_origin_status_response(evicted_stale)
        );

        let cancelled = br#"{
          "number": 10,
          "status": "open",
          "headSha": "aaaa",
          "reviewDecision": "APPROVED",
          "mergeQueue": {
            "status": "cancelled",
            "members": [{"number": 10, "headSha": "aaaa"}]
          }
        }"#;
        assert_eq!(
            Some(PrStatus {
                review: PrReview::Approved,
                check: None,
            }),
            parse_origin_status_response(cancelled)
        );

        let merged = br#"{
          "number": 10,
          "status": "merged",
          "headSha": "aaaa",
          "reviewDecision": "APPROVED",
          "mergeQueue": {
            "status": "merged",
            "members": [{"number": 10, "headSha": "aaaa"}]
          }
        }"#;
        assert_eq!(
            Some(PrStatus {
                review: PrReview::Merged,
                check: None,
            }),
            parse_origin_status_response(merged)
        );
    }

    #[test]
    fn test_origin_status_command_argv() {
        assert_eq!(
            vec![
                String::from("origin"),
                String::from("pr"),
                String::from("view"),
                String::from("9"),
                String::from("-R"),
                String::from("spacexsi/xai"),
                String::from("--json"),
                String::from("number,status,headSha,reviewDecision,ciState,mergeQueue"),
            ],
            origin_status_argv("spacexsi", "xai", 9)
        );
    }
}
