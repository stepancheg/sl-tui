use std::env;
use std::path::Path;

use crate::arc_error::ArcResult;
use crate::repo::git::git_commit_diff_command;
use crate::repo::git::git_commit_header_command;
use crate::repo::git::git_diff_command;
use crate::repo::git::git_untracked_command;
use crate::repo::sl::command::sl_commit_diff_command;
use crate::repo::sl::command::sl_commit_header_command;
use crate::repo::sl::command::sl_diff_command;
use crate::repo::sl::command::sl_untracked_command;
use crate::repo::stamp::RepoMeta;

/// Diff command for the repository that contains `dir`.
///
/// Sapling is used when the repository already has sl metadata (a `.sl`
/// directory, or `.git/sl`). Probing does not run `sl`: `sl root` creates
/// `.git/sl` in a plain git repository. Otherwise the repository is
/// treated as git.
/// Git and sl default to 3 lines of unified context.
pub(crate) const DEFAULT_CONTEXT: u32 = 3;
/// Upper bound for `u`/`U` context stepping and the fixed `-U` passed
/// to `git`/`sl` so context adjustments slice hunks client-side.
pub(crate) const MAX_CONTEXT: u32 = 10_000;

#[cfg_attr(not(test), expect(dead_code))]
fn diff_command_in(dir: &Path) -> ArcResult<Vec<String>> {
    let tool = diff_tool_in(dir)?;
    Ok(command_for_tool(tool, DEFAULT_CONTEXT, None, None))
}

fn diff_tool_in(dir: &Path) -> ArcResult<DiffTool> {
    repo_kind(dir)
}

pub(crate) fn diff_tool() -> ArcResult<DiffTool> {
    let dir = env::current_dir()?;
    diff_tool_in(&dir)
}

pub(crate) fn command_for_tool(
    tool: DiffTool,
    context: u32,
    rev: Option<&str>,
    commit: Option<&str>,
) -> Vec<String> {
    match commit {
        Some(commit) => match tool {
            DiffTool::Sl => sl_commit_diff_command(context, commit),
            DiffTool::Git => git_commit_diff_command(context, commit),
        },
        None => match tool {
            DiffTool::Sl => sl_diff_command(context, rev),
            DiffTool::Git => git_diff_command(context, rev),
        },
    }
}

/// Commit header and description without a patch, for prepending to
/// `diff -r prev`.
pub(crate) fn commit_header_command_for_tool(tool: DiffTool, commit: &str) -> Vec<String> {
    match tool {
        DiffTool::Sl => sl_commit_header_command(commit),
        DiffTool::Git => git_commit_header_command(commit),
    }
}

/// List untracked, non-ignored paths. Output is NUL-separated and
/// relative to the repository root.
pub(crate) fn untracked_command_for_tool(tool: DiffTool) -> Vec<String> {
    match tool {
        DiffTool::Sl => sl_untracked_command(),
        DiffTool::Git => git_untracked_command(),
    }
}

/// Parse NUL-separated paths from [`untracked_command_for_tool`].
/// The result is sorted and deduplicated.
pub(crate) fn parse_untracked_paths(bytes: &[u8]) -> Vec<String> {
    let mut paths = Vec::new();
    for part in bytes.split(|b| *b == 0) {
        if part.is_empty() {
            continue;
        }
        paths.push(String::from_utf8_lossy(part).into_owned());
    }
    paths.sort();
    paths.dedup();
    paths
}

const CONTEXT_STEPS: &[u32] = &[
    0,
    1,
    2,
    3,
    4,
    6,
    8,
    10,
    12,
    16,
    20,
    24,
    32,
    40,
    50,
    64,
    80,
    100,
    150,
    200,
    300,
    500,
    1_000,
    2_000,
    5_000,
    MAX_CONTEXT,
];

/// Next context size after `u` (decrease) or `U` (increase).
/// Steps along a rounded geometric ladder and stays put at 0 and [`MAX_CONTEXT`].
pub(crate) fn step_context(context: u32, increase: bool) -> u32 {
    if increase {
        CONTEXT_STEPS
            .iter()
            .copied()
            .find(|&step| step > context)
            .unwrap_or(MAX_CONTEXT)
    } else {
        CONTEXT_STEPS
            .iter()
            .copied()
            .rfind(|&step| step < context)
            .unwrap_or(0)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DiffTool {
    Sl,
    Git,
}

fn repo_kind(start: &Path) -> ArcResult<DiffTool> {
    Ok(RepoMeta::discover_in(start)?.tool())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use crate::repo::repo::diff_command_in;

    fn sl_argv() -> Vec<String> {
        crate::repo::sl::command::sl_diff_command(crate::repo::repo::DEFAULT_CONTEXT, None)
    }

    fn git_argv() -> Vec<String> {
        crate::repo::git::git_diff_command(crate::repo::repo::DEFAULT_CONTEXT, None)
    }

    #[test]
    fn test_step_context_clamps() {
        assert_eq!(0, crate::repo::repo::step_context(0, false));
        assert_eq!(1, crate::repo::repo::step_context(0, true));
        assert_eq!(2, crate::repo::repo::step_context(3, false));
        assert_eq!(4, crate::repo::repo::step_context(3, true));
        assert_eq!(6, crate::repo::repo::step_context(4, true));
        assert_eq!(8, crate::repo::repo::step_context(6, true));
        assert_eq!(10, crate::repo::repo::step_context(8, true));
        assert_eq!(12, crate::repo::repo::step_context(10, true));
        assert_eq!(16, crate::repo::repo::step_context(12, true));
        assert_eq!(20, crate::repo::repo::step_context(16, true));
        assert_eq!(24, crate::repo::repo::step_context(20, true));
        // Off-ladder values snap to the nearest neighbor in the requested direction.
        assert_eq!(6, crate::repo::repo::step_context(7, false));
        assert_eq!(8, crate::repo::repo::step_context(7, true));
        assert_eq!(12, crate::repo::repo::step_context(15, false));
        assert_eq!(16, crate::repo::repo::step_context(15, true));
        assert_eq!(
            crate::repo::repo::MAX_CONTEXT,
            crate::repo::repo::step_context(crate::repo::repo::MAX_CONTEXT, true)
        );
        assert_eq!(
            5_000,
            crate::repo::repo::step_context(crate::repo::repo::MAX_CONTEXT, false)
        );
        // Stepping up then down is an exact round-trip along the full ladder.
        let mut cur = 0;
        let mut visited = vec![cur];
        while cur < crate::repo::repo::MAX_CONTEXT {
            cur = crate::repo::repo::step_context(cur, true);
            visited.push(cur);
        }
        assert_eq!(crate::repo::repo::CONTEXT_STEPS, visited.as_slice());
        for &expected in visited.iter().rev().skip(1) {
            cur = crate::repo::repo::step_context(cur, false);
            assert_eq!(expected, cur);
        }
    }

    #[test]
    fn test_parse_untracked_paths_sorts_and_skips_empty() {
        assert_eq!(
            Vec::<String>::new(),
            crate::repo::repo::parse_untracked_paths(b"")
        );
        assert_eq!(
            Vec::<String>::new(),
            crate::repo::repo::parse_untracked_paths(b"\0")
        );
        assert_eq!(
            vec![
                String::from("a/b"),
                String::from("file with space"),
                String::from("z"),
            ],
            crate::repo::repo::parse_untracked_paths(b"z\0a/b\0file with space\0\0z\0")
        );
        // A newline inside a path is preserved because the separator is NUL.
        assert_eq!(
            vec![String::from("a\nb")],
            crate::repo::repo::parse_untracked_paths(b"a\nb\0")
        );
    }

    #[test]
    fn test_git_sl_dir_selects_sl() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join(".git/sl")).unwrap();
        let sub = root.join("src/nested");
        fs::create_dir_all(&sub).unwrap();
        assert_eq!(sl_argv(), diff_command_in(&sub).unwrap());
    }

    #[test]
    fn test_dot_sl_dir_selects_sl() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join(".sl")).unwrap();
        assert_eq!(sl_argv(), diff_command_in(root).unwrap());
    }

    #[test]
    fn test_plain_git_selects_git() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join(".git")).unwrap();
        assert_eq!(git_argv(), diff_command_in(root).unwrap());
    }

    #[test]
    fn test_sl_preferred_over_git_at_same_root() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::create_dir_all(root.join(".sl")).unwrap();
        assert_eq!(sl_argv(), diff_command_in(root).unwrap());
    }

    #[test]
    fn test_worktree_gitfile_with_sl() {
        let tmp = tempfile::tempdir().unwrap();
        let main_git = tmp.path().join("main/.git");
        fs::create_dir_all(main_git.join("sl")).unwrap();
        fs::create_dir_all(main_git.join("worktrees/wt")).unwrap();
        fs::write(main_git.join("worktrees/wt/commondir"), "../..\n").unwrap();
        let wt = tmp.path().join("wt");
        fs::create_dir_all(&wt).unwrap();
        let gitdir = main_git.join("worktrees/wt");
        fs::write(wt.join(".git"), format!("gitdir: {}\n", gitdir.display())).unwrap();
        assert_eq!(sl_argv(), diff_command_in(&wt).unwrap());
    }

    #[test]
    fn test_worktree_gitfile_without_sl_selects_git() {
        let tmp = tempfile::tempdir().unwrap();
        let main_git = tmp.path().join("main/.git");
        fs::create_dir_all(main_git.join("worktrees/wt")).unwrap();
        fs::write(main_git.join("worktrees/wt/commondir"), "../..\n").unwrap();
        let wt = tmp.path().join("wt");
        fs::create_dir_all(&wt).unwrap();
        let gitdir = main_git.join("worktrees/wt");
        fs::write(wt.join(".git"), format!("gitdir: {}\n", gitdir.display())).unwrap();
        assert_eq!(git_argv(), diff_command_in(&wt).unwrap());
    }

    #[test]
    fn test_no_repo_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let err = diff_command_in(tmp.path()).unwrap_err();
        assert_eq!(
            true,
            err.to_string().contains("not an sl or git repository")
        );
    }

    #[test]
    fn test_stops_at_git_root_without_sl() {
        // A plain git repo must not pick up an unrelated .sl above it.
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join(".sl")).unwrap();
        let inner = tmp.path().join("inner");
        fs::create_dir_all(inner.join(".git")).unwrap();
        let nested = inner.join("src");
        fs::create_dir_all(&nested).unwrap();
        assert_eq!(git_argv(), diff_command_in(&nested).unwrap());
    }
}
