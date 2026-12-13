/// Review or merge-queue state painted next to `#N`, matching `sl ssl`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PrReview {
    /// PR is closed. `sl ssl` styles this as committed.
    Closed,
    /// PR is merged.
    Merged,
    /// PR is waiting in the merge queue (`ssl.landenqueued`).
    LandQueued,
    /// PR is actively validating or merging in the merge queue (`ssl.landing`).
    Landing,
    /// PR was evicted from the merge queue (`ssl.landfailed`).
    LandFailed,
    Approved,
    ChangesRequested,
    ReviewRequired,
    /// Open, with no review decision.
    Unreviewed,
}

/// Merge-queue state for an open PR, when the forge reports one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PrMergeQueue {
    Queued,
    Landing,
    Failed,
}

/// CI rollup glyph, matching `sl ssl`'s GitHub signal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PrCheck {
    Ok,
    Pending,
    Failed,
}

/// Status for one pull request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PrStatus {
    pub(crate) review: PrReview,
    pub(crate) check: Option<PrCheck>,
}

impl PrStatus {
    /// Word `sl ssl` prints after the PR link.
    pub(crate) fn review_text(self) -> &'static str {
        match self.review {
            PrReview::Closed => "Closed",
            PrReview::Merged => "Merged",
            PrReview::LandQueued => "Queued",
            PrReview::Landing => "Landing",
            PrReview::LandFailed => "Evicted",
            PrReview::Approved => "Approved",
            PrReview::ChangesRequested => "Changes Requested",
            PrReview::ReviewRequired => "Review Required",
            PrReview::Unreviewed => "Unreviewed",
        }
    }

    /// Glyph `sl ssl` prints for the check rollup. `None` when there
    /// is no rollup (or it is a state ssl does not draw).
    pub(crate) fn check_glyph(self) -> Option<&'static str> {
        match self.check {
            Some(PrCheck::Ok) => Some("\u{2713}"),
            Some(PrCheck::Pending) => Some("\u{22ef}"),
            Some(PrCheck::Failed) => Some("\u{2717}"),
            None => None,
        }
    }
}

/// Map a forge PR state plus review decision, merge-queue state, and
/// check rollup onto the `sl ssl` labels. `state` is `OPEN` / `CLOSED`
/// / `MERGED` (GitHub) or `open` / `closed` / `merged` / `draft`
/// (Origin).
pub(crate) fn pr_status_from_parts(
    state: &str,
    review_decision: &str,
    merge_queue: Option<PrMergeQueue>,
    check: Option<PrCheck>,
) -> PrStatus {
    let state = state.to_ascii_uppercase();
    let review = if state == "CLOSED" {
        PrReview::Closed
    } else if state == "MERGED" {
        PrReview::Merged
    } else if let Some(queue) = merge_queue {
        match queue {
            PrMergeQueue::Queued => PrReview::LandQueued,
            PrMergeQueue::Landing => PrReview::Landing,
            PrMergeQueue::Failed => PrReview::LandFailed,
        }
    } else {
        // OPEN, DRAFT, or anything else: ssl uses the review decision.
        match review_decision {
            "APPROVED" => PrReview::Approved,
            "CHANGES_REQUESTED" => PrReview::ChangesRequested,
            "REVIEW_REQUIRED" => PrReview::ReviewRequired,
            _ => PrReview::Unreviewed,
        }
    };
    PrStatus { review, check }
}

#[cfg(test)]
mod tests {
    use crate::repo::pr_status::status::PrCheck;
    use crate::repo::pr_status::status::PrMergeQueue;
    use crate::repo::pr_status::status::PrReview;
    use crate::repo::pr_status::status::PrStatus;
    use crate::repo::pr_status::status::pr_status_from_parts;

    #[test]
    fn test_pr_status_from_parts_matches_ssl() {
        assert_eq!(
            PrStatus {
                review: PrReview::Merged,
                check: Some(PrCheck::Ok),
            },
            pr_status_from_parts("MERGED", "APPROVED", None, Some(PrCheck::Ok))
        );
        assert_eq!(
            PrStatus {
                review: PrReview::Merged,
                check: None,
            },
            pr_status_from_parts("merged", "APPROVED", Some(PrMergeQueue::Landing), None)
        );
        assert_eq!(
            PrStatus {
                review: PrReview::Closed,
                check: None,
            },
            pr_status_from_parts("closed", "CHANGES_REQUESTED", None, None)
        );
        assert_eq!(
            PrStatus {
                review: PrReview::Approved,
                check: Some(PrCheck::Pending),
            },
            pr_status_from_parts("OPEN", "APPROVED", None, Some(PrCheck::Pending))
        );
        assert_eq!(
            PrStatus {
                review: PrReview::LandQueued,
                check: Some(PrCheck::Ok),
            },
            pr_status_from_parts(
                "open",
                "APPROVED",
                Some(PrMergeQueue::Queued),
                Some(PrCheck::Ok),
            )
        );
        assert_eq!(
            PrStatus {
                review: PrReview::Landing,
                check: Some(PrCheck::Ok),
            },
            pr_status_from_parts(
                "open",
                "APPROVED",
                Some(PrMergeQueue::Landing),
                Some(PrCheck::Ok),
            )
        );
        assert_eq!(
            PrStatus {
                review: PrReview::LandFailed,
                check: Some(PrCheck::Failed),
            },
            pr_status_from_parts(
                "open",
                "APPROVED",
                Some(PrMergeQueue::Failed),
                Some(PrCheck::Failed),
            )
        );
        assert_eq!(
            PrStatus {
                review: PrReview::ChangesRequested,
                check: Some(PrCheck::Failed),
            },
            pr_status_from_parts("open", "CHANGES_REQUESTED", None, Some(PrCheck::Failed))
        );
        assert_eq!(
            PrStatus {
                review: PrReview::ReviewRequired,
                check: None,
            },
            pr_status_from_parts("draft", "REVIEW_REQUIRED", None, None)
        );
        assert_eq!(
            PrStatus {
                review: PrReview::Unreviewed,
                check: None,
            },
            pr_status_from_parts("OPEN", "", None, None)
        );
        assert_eq!(
            "Approved",
            pr_status_from_parts("OPEN", "APPROVED", None, None).review_text()
        );
        assert_eq!(
            "Queued",
            pr_status_from_parts("open", "APPROVED", Some(PrMergeQueue::Queued), None)
                .review_text()
        );
        assert_eq!(
            "Landing",
            pr_status_from_parts("open", "APPROVED", Some(PrMergeQueue::Landing), None)
                .review_text()
        );
        assert_eq!(
            "Evicted",
            pr_status_from_parts("open", "APPROVED", Some(PrMergeQueue::Failed), None)
                .review_text()
        );
        assert_eq!(
            Some("\u{2713}"),
            PrStatus {
                review: PrReview::Approved,
                check: Some(PrCheck::Ok),
            }
            .check_glyph()
        );
    }
}
