use std::fs;
use std::path::Path;
use std::path::PathBuf;

use crate::arc_error;
use crate::arc_error::ArcResult;

/// Metadata directories for a Git repository (`git rev-parse --git-dir`
/// and `--git-common-dir`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct GitDirs {
    /// Per-worktree metadata directory (`HEAD`, index, worktree-local `sl/`).
    /// For a linked worktree this is `<main>/.git/worktrees/<name>`; otherwise
    /// it equals [`common_dir`](Self::common_dir).
    pub(crate) git_dir: PathBuf,
    /// Shared repository directory holding `objects/`, `refs/`, `packed-refs`,
    /// and shared `sl/` metadata (resolved from `<git_dir>/commondir` when present).
    pub(crate) common_dir: PathBuf,
}

/// Parse a `.git` file (worktree or submodule) into its gitdir and commondir.
pub(crate) fn resolve_gitfile(gitfile: &Path) -> ArcResult<GitDirs> {
    let text = fs::read_to_string(gitfile)?;
    let Some(line) = text.lines().next() else {
        return Err(arc_error!("empty .git file"));
    };
    let Some(rest) = line.strip_prefix("gitdir:") else {
        return Err(arc_error!("malformed .git file"));
    };
    let gitdir_raw = Path::new(rest.trim());
    let git_dir = if gitdir_raw.is_absolute() {
        gitdir_raw.to_path_buf()
    } else {
        let Some(parent) = gitfile.parent() else {
            return Err(arc_error!("gitdir path has no parent"));
        };
        parent.join(gitdir_raw)
    };
    let common_dir = match fs::read_to_string(git_dir.join("commondir")) {
        Ok(rel) if !rel.trim().is_empty() => git_dir.join(rel.trim()),
        _ => git_dir.clone(),
    };
    Ok(GitDirs {
        git_dir,
        common_dir,
    })
}

/// Commit header and message for one commit, without a patch.
pub(crate) fn git_commit_header_command(commit: &str) -> Vec<String> {
    vec![
        String::from("git"),
        String::from("log"),
        String::from("-1"),
        String::from("--no-patch"),
        commit.to_owned(),
    ]
}

/// Commit message and diff introduced by one commit (`git log -1 -p`).
///
/// Same patch as `git show`: the message, then the diff, including a
/// root commit against the empty tree. `git diff REV^!` is only the
/// patch, and for a root commit `REV^!` is just `REV`, so `git diff
/// REV` compares that tree to the work tree.
pub(crate) fn git_commit_diff_command(context: u32, commit: &str) -> Vec<String> {
    vec![
        String::from("git"),
        String::from("log"),
        String::from("-1"),
        String::from("-p"),
        String::from("--no-ext-diff"),
        format!("--unified={context}"),
        commit.to_owned(),
    ]
}

pub(crate) fn git_diff_command(context: u32, rev: Option<&str>) -> Vec<String> {
    // One argv element. `git diff -U N` is two arguments; git 2.55 treats
    // `-U` like `-u` (a synonym for `-p`) and then reads `N` as a revision.
    // `--unified=N` is accepted on both old and new git.
    let mut cmd = vec![
        String::from("git"),
        String::from("diff"),
        String::from("--no-ext-diff"),
        format!("--unified={context}"),
    ];
    if let Some(rev) = rev {
        cmd.push(rev.to_owned());
    }
    cmd
}

/// List untracked, non-ignored paths. Output is NUL-separated and
/// relative to the repository root.
pub(crate) fn git_untracked_command() -> Vec<String> {
    vec![
        String::from("git"),
        String::from("ls-files"),
        String::from("--others"),
        String::from("--exclude-standard"),
        String::from("--full-name"),
        String::from("-z"),
    ]
}
