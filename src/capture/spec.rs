use crate::repo::repo::DiffTool;
use crate::repo::repo::MAX_CONTEXT;
use crate::repo::repo::command_for_tool;
use crate::repo::repo::commit_header_command_for_tool;

/// How the capture loop refreshes a [`CaptureSpec`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RefreshMode {
    /// Re-run on the polling interval (working-copy diffs).
    PollWorkingCopy,
    /// Re-run when repository VCS metadata changes (mutable commit views
    /// such as `.`, `HEAD`, `top`, `prev`, or bookmarks).
    WatchVcs,
    /// Run once; re-run only on an explicit refresh (`r` / mode change).
    Once,
}

/// What the capture loop should run.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum CaptureSpec {
    /// Working-copy diff (optional `rev`). Polled on an interval.
    /// Untracked files are listed with each snapshot.
    Live { tool: DiffTool, rev: Option<String> },
    /// One commit (`sl log -r` / `git log -1`). No untracked listing.
    /// Mutable revisions watch VCS metadata; fixed hashes run once.
    Commit { tool: DiffTool, commit: String },
    /// A fixed command, such as a pull-request diff. Runs once; `r`
    /// still re-runs via refresh.
    Fixed { command: Vec<String> },
}

impl CaptureSpec {
    /// Working copy against the parent of the current commit (`prev` / `HEAD^`).
    pub(crate) fn rev_prev(tool: DiffTool) -> CaptureSpec {
        CaptureSpec::Live {
            tool,
            rev: Some(String::from(prev_rev(tool))),
        }
    }

    pub(crate) fn is_rev_prev(&self) -> bool {
        matches!(
            self,
            CaptureSpec::Live {
                tool,
                rev: Some(rev),
            } if rev == prev_rev(*tool)
        )
    }

    /// How the capture loop should refresh this spec.
    pub(crate) fn refresh_mode(&self) -> RefreshMode {
        match self {
            CaptureSpec::Live { .. } => RefreshMode::PollWorkingCopy,
            CaptureSpec::Commit { commit, .. } => {
                if is_fixed_revision(commit) {
                    RefreshMode::Once
                } else {
                    RefreshMode::WatchVcs
                }
            }
            CaptureSpec::Fixed { .. } => RefreshMode::Once,
        }
    }

    /// Whether the capture loop auto-refreshes this spec (either by
    /// polling the working copy or by watching VCS metadata).
    pub(crate) fn is_live(&self) -> bool {
        !matches!(self.refresh_mode(), RefreshMode::Once)
    }

    /// Short name of this spec (no refresh marker).
    pub(crate) fn mode_status(&self) -> String {
        match self {
            CaptureSpec::Live { rev: None, .. } => String::from("diff -r ."),
            CaptureSpec::Live {
                tool,
                rev: Some(rev),
            } => {
                if rev == prev_rev(*tool) {
                    String::from("diff -r prev")
                } else {
                    match tool {
                        DiffTool::Sl => format!("diff -r {rev}"),
                        DiffTool::Git => format!("diff {rev}"),
                    }
                }
            }
            CaptureSpec::Commit { tool, commit } => {
                if commit == current_commit_rev(*tool) {
                    String::from("diff -c .")
                } else {
                    match tool {
                        DiffTool::Sl => format!("diff -c {commit}"),
                        DiffTool::Git => format!("show {commit}"),
                    }
                }
            }
            CaptureSpec::Fixed { command } => fixed_command_status(command),
        }
    }

    /// Right-hand status-bar mode. Live specs append `(R)`.
    pub(crate) fn status_mode_text(&self) -> String {
        let base = self.mode_status();
        if self.is_live() {
            format!("{base} (R)")
        } else {
            base
        }
    }

    pub(crate) fn command(&self) -> Vec<String> {
        match self {
            CaptureSpec::Live { tool, rev } => {
                command_for_tool(*tool, MAX_CONTEXT, rev.as_deref(), None)
            }
            CaptureSpec::Commit { tool, commit } => {
                command_for_tool(*tool, MAX_CONTEXT, None, Some(commit.as_str()))
            }
            CaptureSpec::Fixed { command } => command.clone(),
        }
    }

    /// Optional commit-header command to prepend before the diff output.
    /// Used by `diff -r prev` so the current commit title and message appear
    /// above the combined commit + uncommitted diff.
    pub(crate) fn preamble_command(&self) -> Option<Vec<String>> {
        if !self.is_rev_prev() {
            return None;
        }
        let CaptureSpec::Live { tool, .. } = self else {
            return None;
        };
        Some(commit_header_command_for_tool(
            *tool,
            current_commit_rev(*tool),
        ))
    }
}

/// Status-bar name for a fixed PR (or other) command.
fn fixed_command_status(command: &[String]) -> String {
    let Some(program) = command.first() else {
        return String::from("diff");
    };
    let mut number = "";
    for arg in command.iter().rev() {
        if arg.is_empty() {
            continue;
        }
        if arg.bytes().all(|b| b.is_ascii_digit()) {
            number = arg.as_str();
            break;
        }
    }
    if number.is_empty() {
        return program.clone();
    }
    if program == "origin" {
        return format!("origin pr {number}");
    }
    if program == "gh" {
        return format!("gh pr {number}");
    }
    format!("{program} {number}")
}

/// Revision naming the current commit for `tool`.
fn current_commit_rev(tool: DiffTool) -> &'static str {
    match tool {
        DiffTool::Sl => ".",
        DiffTool::Git => "HEAD",
    }
}

/// Revision naming the parent of the current commit for `tool`.
/// Sapling's `prev` is that parent; git's equivalent is `HEAD^`.
fn prev_rev(tool: DiffTool) -> &'static str {
    match tool {
        DiffTool::Sl => "prev",
        DiffTool::Git => "HEAD^",
    }
}

/// Whether `rev` names an immutable commit hash (full or short hex digest,
/// optionally followed by `^`/`~` ancestry operators).
/// Symbolic names and revsets (`.`, `HEAD`, `top`, `prev`, `main`, `draft()`,
/// etc.) can move and return `false`.
fn is_fixed_revision(rev: &str) -> bool {
    let base = strip_ancestry_suffix(rev.trim());
    let len = base.len();
    if !(6..=64).contains(&len) || !base.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    len >= 7 || base.bytes().any(|b| b.is_ascii_digit())
}

fn strip_ancestry_suffix(mut rev: &str) -> &str {
    loop {
        let without_digits = rev.trim_end_matches(|c: char| c.is_ascii_digit());
        if let Some(prefix) = without_digits
            .strip_suffix('^')
            .or_else(|| without_digits.strip_suffix('~'))
        {
            rev = prefix;
        } else {
            return rev;
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::capture::spec::CaptureSpec;
    use crate::capture::spec::RefreshMode;
    use crate::repo::pr_diff::github_pr_diff_command;
    use crate::repo::pr_diff::origin_pr_diff_command;
    use crate::repo::repo::DiffTool;

    #[test]
    fn test_capture_spec_commands() {
        let sl_default = CaptureSpec::Live {
            tool: DiffTool::Sl,
            rev: None,
        };
        assert_eq!(
            vec![
                String::from("sl"),
                String::from("diff"),
                String::from("-U"),
                String::from("10000"),
                String::from("--config"),
                String::from("diff.showfunc=true"),
            ],
            sl_default.command()
        );
        assert_eq!(false, sl_default.is_rev_prev());
        assert_eq!(true, sl_default.is_live());

        let sl_change = CaptureSpec::Commit {
            tool: DiffTool::Sl,
            commit: String::from("."),
        };
        assert_eq!(
            vec![
                String::from("sl"),
                String::from("log"),
                String::from("-r"),
                String::from("."),
                String::from("--patch"),
                String::from("--config"),
                String::from("diff.unified=10000"),
                String::from("--config"),
                String::from("diff.showfunc=true"),
                String::from("-T"),
                String::from(
                    "commit:      {node|short}\nuser:        {author}\ndate:        {date|isodate}\ndescription:\n{desc}\n\n"
                ),
            ],
            sl_change.command()
        );
        assert_eq!(false, sl_change.is_rev_prev());
        assert_eq!(true, sl_change.is_live());
        assert_eq!("diff -c .", sl_change.mode_status());
        assert_eq!("diff -c . (R)", sl_change.status_mode_text());
        assert_eq!("diff -r . (R)", sl_default.status_mode_text());

        let sl_prev = CaptureSpec::rev_prev(DiffTool::Sl);
        assert_eq!(
            vec![
                String::from("sl"),
                String::from("diff"),
                String::from("-U"),
                String::from("10000"),
                String::from("--config"),
                String::from("diff.showfunc=true"),
                String::from("-r"),
                String::from("prev"),
            ],
            sl_prev.command()
        );
        assert_eq!(true, sl_prev.is_rev_prev());
        assert_eq!(true, sl_prev.is_live());
        assert_eq!("diff -r prev", sl_prev.mode_status());

        let git_default = CaptureSpec::Live {
            tool: DiffTool::Git,
            rev: None,
        };
        assert_eq!(
            vec![
                String::from("git"),
                String::from("diff"),
                String::from("--no-ext-diff"),
                String::from("--unified=10000"),
            ],
            git_default.command()
        );

        let git_change = CaptureSpec::Commit {
            tool: DiffTool::Git,
            commit: String::from("HEAD"),
        };
        assert_eq!(
            vec![
                String::from("git"),
                String::from("log"),
                String::from("-1"),
                String::from("-p"),
                String::from("--no-ext-diff"),
                String::from("--unified=10000"),
                String::from("HEAD"),
            ],
            git_change.command()
        );
        assert_eq!(false, git_change.is_rev_prev());
        assert_eq!(true, git_change.is_live());
        assert_eq!("diff -c .", git_change.mode_status());
        assert_eq!("diff -c . (R)", git_change.status_mode_text());
        let fixed = CaptureSpec::Commit {
            tool: DiffTool::Sl,
            commit: String::from("0123456789abcdef0123456789abcdef01234567"),
        };
        assert_eq!(false, fixed.is_live());
        assert_eq!(
            "diff -c 0123456789abcdef0123456789abcdef01234567",
            fixed.mode_status()
        );

        let git_prev = CaptureSpec::rev_prev(DiffTool::Git);
        assert_eq!(
            vec![
                String::from("git"),
                String::from("diff"),
                String::from("--no-ext-diff"),
                String::from("--unified=10000"),
                String::from("HEAD^"),
            ],
            git_prev.command()
        );
        assert_eq!(true, git_prev.is_rev_prev());

        assert_eq!("diff -r .", sl_default.mode_status());
        assert_eq!("diff -c .", sl_change.mode_status());
        assert_eq!("diff -r prev", sl_prev.mode_status());
        assert_eq!("diff -c .", git_change.mode_status());
        assert_eq!("diff -r prev", git_prev.mode_status());
        assert_eq!("diff -r . (R)", sl_default.status_mode_text());
        let custom = CaptureSpec::Live {
            tool: DiffTool::Sl,
            rev: Some(String::from("main")),
        };
        assert_eq!("diff -r main", custom.mode_status());
        assert_eq!("diff -r main (R)", custom.status_mode_text());
        let pr = CaptureSpec::Fixed {
            command: origin_pr_diff_command(41),
        };
        assert_eq!("origin pr 41", pr.mode_status());
        let gh = CaptureSpec::Fixed {
            command: github_pr_diff_command(7),
        };
        assert_eq!("gh pr 7", gh.mode_status());
    }

    #[test]
    fn test_commit_is_live_unless_fixed_revision() {
        for rev in [
            ".",
            ".^",
            "top",
            "top^",
            "bottom",
            "prev",
            "next",
            "HEAD",
            "HEAD~2",
            "main",
            "origin/master",
            "draft()",
            "facade",
        ] {
            let spec = CaptureSpec::Commit {
                tool: DiffTool::Sl,
                commit: String::from(rev),
            };
            assert_eq!(true, spec.is_live(), "expected live for {rev}");
            assert_eq!(
                RefreshMode::WatchVcs,
                spec.refresh_mode(),
                "expected WatchVcs for {rev}"
            );
        }
        let top = CaptureSpec::Commit {
            tool: DiffTool::Sl,
            commit: String::from("top"),
        };
        assert_eq!("diff -c top (R)", top.status_mode_text());

        for rev in [
            "abc123",
            "52bdfa8",
            "deadbeef",
            "519fda8cb1",
            "517c2d851212",
            "517c2d851212^",
            "517c2d851212~2",
            "0123456789abcdef0123456789abcdef01234567",
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        ] {
            let spec = CaptureSpec::Commit {
                tool: DiffTool::Sl,
                commit: String::from(rev),
            };
            assert_eq!(false, spec.is_live(), "expected fixed for {rev}");
            assert_eq!(
                RefreshMode::Once,
                spec.refresh_mode(),
                "expected Once for {rev}"
            );
        }

        let live = CaptureSpec::Live {
            tool: DiffTool::Sl,
            rev: None,
        };
        assert_eq!(RefreshMode::PollWorkingCopy, live.refresh_mode());

        let pr = CaptureSpec::Fixed {
            command: origin_pr_diff_command(41),
        };
        assert_eq!(RefreshMode::Once, pr.refresh_mode());
    }

    #[test]
    fn test_preamble_command_only_for_rev_prev() {
        let sl_prev = CaptureSpec::rev_prev(DiffTool::Sl);
        assert_eq!(true, sl_prev.preamble_command().is_some());
        let sl_default = CaptureSpec::Live {
            tool: DiffTool::Sl,
            rev: None,
        };
        assert_eq!(None, sl_default.preamble_command());
        let sl_change = CaptureSpec::Commit {
            tool: DiffTool::Sl,
            commit: String::from("."),
        };
        assert_eq!(None, sl_change.preamble_command());
    }
}
