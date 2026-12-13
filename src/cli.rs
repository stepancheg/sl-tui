use crate::arc_error;
use crate::arc_error::ArcResult;
use crate::capture::spec::CaptureSpec;
use crate::event_loop::event_loop::StartView;
use crate::interval_arg::IntervalArg;
use crate::repo::pr_diff::github_pr_diff_command;
use crate::repo::pr_diff::origin_pr_diff_command;
use crate::repo::repo::DEFAULT_CONTEXT;
use crate::repo::repo::DiffTool;
use crate::repo::repo::diff_tool;

#[derive(clap::Parser, Debug)]
pub(crate) struct Args {
    /// Seconds between command runs.
    #[clap(
        short = 'n',
        long,
        env = "LIVE_DIFF_INTERVAL",
        default_value = "0.5",
        global = true
    )]
    pub(crate) interval: IntervalArg,

    /// Use Sapling (`sl`).
    #[clap(long, conflicts_with = "git", global = true)]
    sl: bool,

    /// Use git.
    #[clap(long, conflicts_with = "sl", global = true)]
    git: bool,

    #[clap(subcommand)]
    command: Option<Command>,
}

#[derive(clap::Subcommand, Debug)]
enum Command {
    #[clap(visible_alias = "di")]
    Diff(DiffCommand),

    Show(ShowCommand),

    Sl(SlCommand),

    #[clap(visible_alias = "st")]
    Status(StatusCommand),
}

/// Open the smartlog
///
/// This is the default when no subcommand is given.
#[derive(clap::Args, Debug)]
#[clap(verbatim_doc_comment)]
struct SlCommand {}

/// Show working-copy file status
///
/// Equivalent to `diff --stat`: compares the working copy and opens
/// the diff stat view.
#[derive(clap::Args, Debug)]
#[clap(verbatim_doc_comment)]
struct StatusCommand {}

/// Show a commit message and diff
///
/// Like `sl show` / `git show`. Without a revision, the current
/// commit (`.`), which is refreshed on the interval. A digest is
/// captured once.
#[derive(clap::Args, Debug)]
#[clap(verbatim_doc_comment)]
struct ShowCommand {
    /// Revision to show.
    #[clap(short = 'r', long = "rev")]
    rev: Option<String>,

    /// Revision to show. Used when `-r` is not given.
    #[clap(value_name = "REV")]
    rev_pos: Option<String>,

    /// Open the diff stat view.
    #[clap(long)]
    stat: bool,

    /// Initial unified-diff context lines.
    #[clap(short = 'U', long = "unified", default_value_t = DEFAULT_CONTEXT)]
    context: u32,
}

/// Show a diff
///
/// Without `-r` or `-c`, the working-copy diff.
#[derive(clap::Args, Debug)]
#[clap(verbatim_doc_comment)]
struct DiffCommand {
    /// Revision to compare the working copy against.
    /// Without this flag, run the tool's default diff.
    #[clap(
        short = 'r',
        long = "rev",
        conflicts_with = "commit",
        conflicts_with = "origin_pr",
        conflicts_with = "github_pr"
    )]
    rev: Option<String>,

    /// Show this commit's message and diff (`sl show`, `git show`).
    /// A digest is captured once. `.` (the working copy) is
    /// refreshed on the interval.
    #[clap(
        short = 'c',
        long = "change",
        conflicts_with = "rev",
        conflicts_with = "origin_pr",
        conflicts_with = "github_pr"
    )]
    commit: Option<String>,

    /// Show Origin pull request N (`origin pr diff N`). Fetched once;
    /// not refreshed on an interval.
    #[clap(
        long,
        conflicts_with = "github_pr",
        conflicts_with = "rev",
        conflicts_with = "commit"
    )]
    origin_pr: Option<u64>,

    /// Show GitHub pull request N (`gh pr diff N`). Fetched once;
    /// not refreshed on an interval.
    #[clap(
        long,
        conflicts_with = "origin_pr",
        conflicts_with = "rev",
        conflicts_with = "commit"
    )]
    github_pr: Option<u64>,

    /// Open the diff stat view.
    #[clap(long)]
    stat: bool,

    /// Initial unified-diff context lines.
    #[clap(short = 'U', long = "unified", default_value_t = DEFAULT_CONTEXT)]
    context: u32,
}

pub(crate) fn start_view(args: &Args, tool: Option<DiffTool>) -> ArcResult<StartView> {
    match &args.command {
        None => match tool {
            // No subcommand behaves as `sl`. A git-only repository
            // has no smartlog, so open the diff.
            Some(DiffTool::Sl) => Ok(StartView::Tree),
            Some(DiffTool::Git) => Ok(StartView::Diff),
            None => Ok(StartView::Diff),
        },
        Some(Command::Sl(_)) => match tool {
            Some(DiffTool::Sl) => Ok(StartView::Tree),
            Some(DiffTool::Git) => Err(arc_error!("sl requires a Sapling repository")),
            None => Err(arc_error!("sl requires a Sapling repository")),
        },
        Some(Command::Diff(diff)) => {
            if diff.stat {
                Ok(StartView::Stat)
            } else {
                Ok(StartView::Diff)
            }
        }
        Some(Command::Show(show)) => {
            if show.stat {
                Ok(StartView::Stat)
            } else {
                Ok(StartView::Diff)
            }
        }
        Some(Command::Status(_)) => Ok(StartView::Stat),
    }
}

pub(crate) fn initial_context(args: &Args) -> u32 {
    match &args.command {
        Some(Command::Diff(diff)) => diff.context,
        Some(Command::Show(show)) => show.context,
        Some(Command::Sl(_)) => DEFAULT_CONTEXT,
        Some(Command::Status(_)) => DEFAULT_CONTEXT,
        None => DEFAULT_CONTEXT,
    }
}

/// Revision for `show`: `-r REV`, or a positional REV, or `.`.
fn show_revision(show: &ShowCommand) -> ArcResult<String> {
    match (&show.rev, &show.rev_pos) {
        (Some(_), Some(_)) => Err(arc_error!(
            "show: pass the revision with -r or as an argument, not both"
        )),
        (Some(rev), None) => Ok(rev.clone()),
        (None, Some(rev)) => Ok(rev.clone()),
        (None, None) => Ok(String::from(".")),
    }
}

/// PR diffs do not need a local repository. A working-copy or commit
/// diff does, and that is when the sl/git tool is resolved.
pub(crate) fn capture_spec(args: &Args) -> ArcResult<CaptureSpec> {
    let diff = match &args.command {
        Some(Command::Diff(diff)) => Some(diff),
        Some(Command::Show(_)) => None,
        Some(Command::Sl(_)) => None,
        Some(Command::Status(_)) => None,
        None => None,
    };
    if let Some(number) = diff.and_then(|d| d.origin_pr) {
        return Ok(CaptureSpec::Fixed {
            command: origin_pr_diff_command(number),
        });
    }
    if let Some(number) = diff.and_then(|d| d.github_pr) {
        return Ok(CaptureSpec::Fixed {
            command: github_pr_diff_command(number),
        });
    }
    let tool = if args.sl {
        DiffTool::Sl
    } else if args.git {
        DiffTool::Git
    } else {
        diff_tool()?
    };
    if let Some(Command::Show(show)) = &args.command {
        let commit = show_revision(show)?;
        return Ok(CaptureSpec::Commit { tool, commit });
    }
    if let Some(commit) = diff.and_then(|d| d.commit.as_ref()) {
        return Ok(CaptureSpec::Commit {
            tool,
            commit: commit.clone(),
        });
    }
    Ok(CaptureSpec::Live {
        tool,
        rev: diff.and_then(|d| d.rev.clone()),
    })
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use crate::capture::spec::CaptureSpec;
    use crate::cli::Args;
    use crate::cli::Command;
    use crate::cli::DiffCommand;
    use crate::cli::capture_spec;
    use crate::cli::initial_context;
    use crate::cli::show_revision;
    use crate::cli::start_view;
    use crate::event_loop::event_loop::StartView;
    use crate::repo::pr_diff::github_pr_diff_command;
    use crate::repo::pr_diff::origin_pr_diff_command;
    use crate::repo::repo::DEFAULT_CONTEXT;
    use crate::repo::repo::DiffTool;

    #[test]
    fn test_sl_and_git_flags_conflict() {
        let err = Args::try_parse_from(["sl-tui", "--sl", "--git"]).unwrap_err();
        let text = err.to_string();
        assert_eq!(true, text.contains("--sl"));
        assert_eq!(true, text.contains("--git"));
    }

    #[test]
    fn test_sl_flag_parses() {
        let args = Args::try_parse_from(["sl-tui", "--sl"]).unwrap();
        assert_eq!(true, args.sl);
        assert_eq!(false, args.git);
    }

    #[test]
    fn test_git_flag_parses() {
        let args = Args::try_parse_from(["sl-tui", "--git"]).unwrap();
        assert_eq!(false, args.sl);
        assert_eq!(true, args.git);
    }

    fn diff_args(args: &Args) -> &DiffCommand {
        match &args.command {
            Some(Command::Diff(diff)) => diff,
            Some(Command::Show(_)) => panic!("expected diff subcommand"),
            Some(Command::Sl(_)) => panic!("expected diff subcommand"),
            Some(Command::Status(_)) => panic!("expected diff subcommand"),
            None => panic!("expected diff subcommand"),
        }
    }

    #[test]
    fn test_default_command_is_tree() {
        let args = Args::try_parse_from(["sl-tui"]).unwrap();
        assert_eq!(true, args.command.is_none());
        let args = Args::try_parse_from(["sl-tui", "sl"]).unwrap();
        assert_eq!(true, matches!(args.command, Some(Command::Sl(_))));
    }

    #[test]
    fn test_show_revision_parses() {
        let args = Args::try_parse_from(["sl-tui", "show"]).unwrap();
        let spec = capture_spec(&args).unwrap();
        match spec {
            CaptureSpec::Commit { commit, .. } => {
                assert_eq!(String::from("."), commit);
            }
            CaptureSpec::Live { .. } => panic!("expected commit"),
            CaptureSpec::Fixed { .. } => panic!("expected commit"),
        }
        let args = Args::try_parse_from(["sl-tui", "show", "abc"]).unwrap();
        match capture_spec(&args).unwrap() {
            CaptureSpec::Commit { commit, .. } => {
                assert_eq!(String::from("abc"), commit);
            }
            _ => panic!("expected commit"),
        }
        let args = Args::try_parse_from(["sl-tui", "show", "-r", "main"]).unwrap();
        match capture_spec(&args).unwrap() {
            CaptureSpec::Commit { commit, .. } => {
                assert_eq!(String::from("main"), commit);
            }
            _ => panic!("expected commit"),
        }
        let args = Args::try_parse_from(["sl-tui", "show", "-r", "main", "abc"]).unwrap();
        match &args.command {
            Some(Command::Show(show)) => {
                assert_eq!(true, show_revision(show).is_err());
            }
            _ => panic!("expected show"),
        }
    }

    #[test]
    fn test_diff_alias_di_parses() {
        let args = Args::try_parse_from(["sl-tui", "di"]).unwrap();
        assert_eq!(true, matches!(args.command, Some(Command::Diff(_))));
        let args = Args::try_parse_from(["sl-tui", "diff", "-c", "."]).unwrap();
        assert_eq!(Some(String::from(".")), diff_args(&args).commit);
    }

    #[test]
    fn test_rev_flag_parses() {
        let args = Args::try_parse_from(["sl-tui", "diff", "-r", ".^"]).unwrap();
        assert_eq!(Some(String::from(".^")), diff_args(&args).rev);
        let args = Args::try_parse_from(["sl-tui", "diff", "--rev", "main"]).unwrap();
        assert_eq!(Some(String::from("main")), diff_args(&args).rev);
        let args = Args::try_parse_from(["sl-tui", "diff"]).unwrap();
        assert_eq!(None, diff_args(&args).rev);
    }

    #[test]
    fn test_origin_pr_flag_parses() {
        let args = Args::try_parse_from(["sl-tui", "diff", "--origin-pr", "41"]).unwrap();
        assert_eq!(Some(41), diff_args(&args).origin_pr);
        assert_eq!(None, diff_args(&args).github_pr);
        let spec = capture_spec(&args).unwrap();
        match spec {
            CaptureSpec::Fixed { command } => {
                assert_eq!(origin_pr_diff_command(41), command);
            }
            CaptureSpec::Live { .. } => panic!("expected fixed command"),
            CaptureSpec::Commit { .. } => panic!("expected fixed command"),
        }
    }

    #[test]
    fn test_github_pr_flag_parses() {
        let args = Args::try_parse_from(["sl-tui", "diff", "--github-pr", "41"]).unwrap();
        assert_eq!(Some(41), diff_args(&args).github_pr);
        assert_eq!(None, diff_args(&args).origin_pr);
        let spec = capture_spec(&args).unwrap();
        match spec {
            CaptureSpec::Fixed { command } => {
                assert_eq!(github_pr_diff_command(41), command);
            }
            CaptureSpec::Live { .. } => panic!("expected fixed command"),
            CaptureSpec::Commit { .. } => panic!("expected fixed command"),
        }
    }

    #[test]
    fn test_pr_flags_conflict_with_each_other_and_rev() {
        let err = Args::try_parse_from(["sl-tui", "diff", "--origin-pr", "1", "--github-pr", "2"])
            .unwrap_err();
        assert_eq!(true, err.to_string().contains("--origin-pr"));
        let err =
            Args::try_parse_from(["sl-tui", "diff", "--origin-pr", "1", "-r", "main"]).unwrap_err();
        assert_eq!(true, err.to_string().contains("--origin-pr"));
        let err =
            Args::try_parse_from(["sl-tui", "diff", "--github-pr", "1", "-c", "abc"]).unwrap_err();
        assert_eq!(true, err.to_string().contains("--github-pr"));
    }

    #[test]
    fn test_unified_flag_parses() {
        let args = Args::try_parse_from(["sl-tui"]).unwrap();
        assert_eq!(DEFAULT_CONTEXT, initial_context(&args));
        let args = Args::try_parse_from(["sl-tui", "diff", "-U", "0"]).unwrap();
        assert_eq!(0, diff_args(&args).context);
        let args = Args::try_parse_from(["sl-tui", "diff", "--unified", "12"]).unwrap();
        assert_eq!(12, diff_args(&args).context);
        let args = Args::try_parse_from(["sl-tui", "show", "-U", "5"]).unwrap();
        match &args.command {
            Some(Command::Show(show)) => assert_eq!(5, show.context),
            _ => panic!("expected show"),
        }
        let err = Args::try_parse_from(["sl-tui", "-U", "3"]).unwrap_err();
        assert_eq!(
            true,
            err.to_string().contains("-U") || err.to_string().contains("unified")
        );
    }

    #[test]
    fn test_stat_flag_parses_on_diff() {
        let args = Args::try_parse_from(["sl-tui", "diff"]).unwrap();
        assert_eq!(false, diff_args(&args).stat);
        let args = Args::try_parse_from(["sl-tui", "diff", "--stat"]).unwrap();
        assert_eq!(true, diff_args(&args).stat);
        let err = Args::try_parse_from(["sl-tui", "--stat"]).unwrap_err();
        assert_eq!(
            true,
            err.to_string().contains("--stat") || err.to_string().contains("stat")
        );
    }

    #[test]
    fn test_status_and_st_open_working_copy_stat() {
        for subcommand in ["status", "st"] {
            let args = Args::try_parse_from(["sl-tui", subcommand, "--sl"]).unwrap();
            assert_eq!(true, matches!(args.command, Some(Command::Status(_))));
            assert_eq!(DEFAULT_CONTEXT, initial_context(&args));
            assert_eq!(
                StartView::Stat,
                start_view(&args, Some(DiffTool::Sl)).unwrap()
            );
            assert_eq!(
                StartView::Stat,
                start_view(&args, Some(DiffTool::Git)).unwrap()
            );
            match capture_spec(&args).unwrap() {
                CaptureSpec::Live { tool, rev } => {
                    assert_eq!(DiffTool::Sl, tool);
                    assert_eq!(None, rev);
                }
                CaptureSpec::Commit { .. } => panic!("expected live working-copy diff"),
                CaptureSpec::Fixed { .. } => panic!("expected live working-copy diff"),
            }
        }
        let args = Args::try_parse_from(["sl-tui", "st", "--git"]).unwrap();
        match capture_spec(&args).unwrap() {
            CaptureSpec::Live { tool, rev } => {
                assert_eq!(DiffTool::Git, tool);
                assert_eq!(None, rev);
            }
            CaptureSpec::Commit { .. } => panic!("expected live working-copy diff"),
            CaptureSpec::Fixed { .. } => panic!("expected live working-copy diff"),
        }
    }
}
