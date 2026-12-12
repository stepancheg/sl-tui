use crate::diff::model::DiffOutput;
use crate::diff::parse::parse_diff;
use crate::repo::repo::parse_untracked_paths;

const UNCOMMITTED_INCLUDED_NOTE: &str = "(includes uncommitted changes)";

#[derive(Eq, PartialEq)]
pub(crate) enum CachedDiff {
    Bytes(Vec<u8>),
    Error(String),
}

/// `Failed` is a non-zero exit or a spawn error. Both leave the
/// untracked list empty, matching the previous loop behaviour.
#[derive(Eq, PartialEq)]
pub(crate) enum CachedUntracked {
    Failed,
    Ok(Vec<u8>),
}

/// What the last sent snapshot was built from. Used to skip
/// `parse_diff` and a UI update when a refresh reproduces the same
/// bytes. This does not skip the `sl`/`git` processes themselves.
struct CachedSnapshot {
    diff: CachedDiff,
    untracked: CachedUntracked,
    output: DiffOutput,
}

pub(crate) struct SnapshotCache {
    cached: Option<CachedSnapshot>,
}

impl SnapshotCache {
    pub(crate) fn new() -> SnapshotCache {
        SnapshotCache { cached: None }
    }

    /// Return a `DiffOutput` to send to the UI, or `None` when the raw
    /// inputs match the last snapshot and `force_send` is false.
    pub(crate) fn resolve(
        &mut self,
        diff: CachedDiff,
        untracked: CachedUntracked,
        force_send: bool,
    ) -> Option<DiffOutput> {
        let unchanged = match &self.cached {
            Some(prev) => prev.diff == diff && prev.untracked == untracked,
            None => false,
        };
        if unchanged {
            // Same bytes: reuse the cached DiffOutput. A forced send
            // still delivers it so a loading placeholder can clear.
            if force_send {
                return self.cached.as_ref().map(|prev| prev.output.clone());
            }
            return None;
        }
        let output = match &self.cached {
            Some(prev) if prev.diff == diff => {
                let mut output = prev.output.clone();
                output.set_untracked(untracked_paths(&untracked));
                output
            }
            _ => {
                let mut output = match &diff {
                    CachedDiff::Bytes(bytes) => parse_diff(bytes),
                    CachedDiff::Error(text) => DiffOutput::message(text),
                };
                output.set_untracked(untracked_paths(&untracked));
                output
            }
        };
        self.cached = Some(CachedSnapshot {
            diff,
            untracked,
            output: output.clone(),
        });
        Some(output)
    }
}

pub(crate) fn prepend_rev_prev_header(mut header: Vec<u8>, diff: Vec<u8>) -> Vec<u8> {
    while header.last() == Some(&b'\n') {
        header.pop();
    }
    header.extend_from_slice(b"\n\n");
    header.extend_from_slice(UNCOMMITTED_INCLUDED_NOTE.as_bytes());
    header.extend_from_slice(b"\n\n");
    header.extend_from_slice(&diff);
    header
}

fn untracked_paths(untracked: &CachedUntracked) -> Vec<String> {
    match untracked {
        CachedUntracked::Failed => Vec::new(),
        CachedUntracked::Ok(bytes) => parse_untracked_paths(bytes),
    }
}

#[cfg(test)]
mod tests {
    use crate::capture::snapshot::CachedUntracked;
    use crate::capture::snapshot::prepend_rev_prev_header;
    use crate::capture::snapshot::untracked_paths;
    use crate::diff::parse::parse_diff;
    use crate::diff::preamble::commit_description_lines;

    #[test]
    fn test_untracked_paths_empty_on_failure() {
        assert_eq!(
            Vec::<String>::new(),
            untracked_paths(&CachedUntracked::Failed)
        );
        assert_eq!(
            vec![String::from("a"), String::from("b")],
            untracked_paths(&CachedUntracked::Ok(b"b\0a\0".to_vec()))
        );
    }

    #[test]
    fn test_rev_prev_preamble_includes_commit_header_and_uncommitted_note() {
        let sl_header = b"commit:      0123456789ab\nuser:        Test\ndate:        2026-01-01\ndescription:\nSubject line\n\n".to_vec();
        let diff = b"diff --git a/foo b/foo\n--- a/foo\n+++ b/foo\n@@ -1 +1 @@\n-a\n+b\n".to_vec();
        let combined = prepend_rev_prev_header(sl_header, diff.clone());
        let parsed = parse_diff(&combined);
        assert_eq!(
            vec![
                String::from("Subject line"),
                String::new(),
                String::from("(includes uncommitted changes)"),
            ],
            commit_description_lines(&parsed.preamble_lines())
        );

        let git_header =
            b"commit 0123456789ab\nAuthor: Test\nDate:   2026-01-01\n\n    Subject line\n".to_vec();
        let combined_git = prepend_rev_prev_header(git_header, diff);
        let parsed_git = parse_diff(&combined_git);
        assert_eq!(
            vec![
                String::from("Subject line"),
                String::new(),
                String::from("(includes uncommitted changes)"),
            ],
            commit_description_lines(&parsed_git.preamble_lines())
        );
    }
}
