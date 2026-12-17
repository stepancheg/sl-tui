/// Pending working-copy changes shown as compact flags (`?`, `M`, `?M`)
/// on the smartlog status bar.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct WorkingCopyStatus {
    /// Any tracked working-copy change: modified (`M`), added (`A`),
    /// removed (`R`), or missing/deleted (`!`).
    pub(crate) modified: bool,
    /// Any untracked (`?`) file.
    pub(crate) untracked: bool,
}

impl WorkingCopyStatus {
    /// Compact status-bar indicator (`?`, `M`, or `?M`), or `None` when clean.
    pub(crate) fn status_note(self) -> Option<&'static str> {
        match (self.untracked, self.modified) {
            (true, true) => Some("?M"),
            (true, false) => Some("?"),
            (false, true) => Some("M"),
            (false, false) => None,
        }
    }
}

/// Working-tree or `-r` diff.
///
/// `diff.showfunc=true` puts the enclosing function on the hunk
/// header. The sl default is off; the TUI always wants it.
pub(crate) fn sl_diff_command(context: u32, rev: Option<&str>) -> Vec<String> {
    let mut cmd = vec![
        String::from("sl"),
        String::from("diff"),
        String::from("-U"),
        context.to_string(),
        String::from("--config"),
        String::from("diff.showfunc=true"),
    ];
    if let Some(rev) = rev {
        cmd.push(String::from("-r"));
        cmd.push(rev.to_owned());
    }
    cmd
}

// Newlines in the template are real newlines; sl accepts that.
const SL_COMMIT_HEADER_TEMPLATE: &str = "\
commit:      {node|short}
user:        {author}
date:        {date|isodate}
description:
{desc}

";

/// Commit header and description for one commit, without a patch.
pub(crate) fn sl_commit_header_command(commit: &str) -> Vec<String> {
    vec![
        String::from("sl"),
        String::from("log"),
        String::from("-r"),
        commit.to_owned(),
        String::from("-T"),
        String::from(SL_COMMIT_HEADER_TEMPLATE),
    ]
}

/// Commit message and diff introduced by one commit.
///
/// `sl log -r REV --patch`, not `sl show`: show's header includes a
/// `files:` list. The template keeps a `description:` block (full
/// message) and omits that list. `diff.unified` sets patch context;
/// `log` has no `-U`. `diff.showfunc=true` puts the enclosing
/// function on the hunk header. The sl default is off; the TUI
/// always wants it.
pub(crate) fn sl_commit_diff_command(context: u32, commit: &str) -> Vec<String> {
    vec![
        String::from("sl"),
        String::from("log"),
        String::from("-r"),
        commit.to_owned(),
        String::from("--patch"),
        String::from("--config"),
        format!("diff.unified={context}"),
        String::from("--config"),
        String::from("diff.showfunc=true"),
        String::from("-T"),
        String::from(SL_COMMIT_HEADER_TEMPLATE),
    ]
}

/// List untracked, non-ignored paths. Output is NUL-separated and
/// relative to the repository root.
pub(crate) fn sl_untracked_command() -> Vec<String> {
    vec![
        String::from("sl"),
        String::from("status"),
        String::from("-u"),
        String::from("-n"),
        String::from("-0"),
        String::from("--root-relative"),
    ]
}

/// List pending working-copy changes (modified, added, removed, deleted,
/// untracked). Output is NUL-separated `<CODE> <path>` entries relative
/// to the repository root.
pub(crate) fn sl_working_copy_status_command() -> Vec<String> {
    vec![
        String::from("sl"),
        String::from("--color=never"),
        String::from("--pager=never"),
        String::from("status"),
        String::from("--modified"),
        String::from("--added"),
        String::from("--removed"),
        String::from("--deleted"),
        String::from("--unknown"),
        String::from("--print0"),
        String::from("--root-relative"),
    ]
}

/// Parse NUL-separated `<CODE> <path>` entries from [`sl_working_copy_status_command`].
///
/// Modified (`M`), added (`A`), removed (`R`), and missing/deleted (`!`) entries
/// count as `modified`; unknown (`?`) entries count as `untracked`.
pub(crate) fn parse_sl_working_copy_status(bytes: &[u8]) -> WorkingCopyStatus {
    let mut status = WorkingCopyStatus::default();
    for entry in bytes.split(|&b| b == 0) {
        let Some(&code) = entry.first() else {
            continue;
        };
        if entry.get(1) != Some(&b' ') {
            continue;
        }
        match code {
            b'M' | b'A' | b'R' | b'!' => status.modified = true,
            b'?' => status.untracked = true,
            _ => {}
        }
        if status.modified && status.untracked {
            break;
        }
    }
    status
}

#[cfg(test)]
mod tests {
    use std::fs;

    use crate::repo::sl::command::WorkingCopyStatus;
    use crate::repo::sl::command::parse_sl_working_copy_status;
    use crate::repo::sl::command::sl_commit_diff_command;
    use crate::repo::sl::command::sl_diff_command;
    use crate::repo::sl::command::sl_working_copy_status_command;
    use crate::repo::test_support::TestRepo;

    /// Raw stdout of `sl_commit_diff_command` in a native `.sl` repo.
    #[test]
    fn test_sl_commit_diff_command_output_sl_mode() {
        check_sl_commit_diff_command_output(&TestRepo::init_sl());
    }

    /// Raw stdout of `sl_commit_diff_command` in a git repo with `.git/sl`.
    #[test]
    fn test_sl_commit_diff_command_output_git_mode() {
        let repo = TestRepo::prepare(true);
        repo.ok("git", &["-c", "init.defaultBranch=master", "init", "-q"]);
        check_sl_commit_diff_command_output(&repo);
        assert_eq!(true, repo.path().join(".git/sl").is_dir());
    }

    /// Raw stdout of `sl_diff_command`. The changed line is outside
    /// `-U3` of `fn target`, so that name is on the @@ line only
    /// because of showfunc.
    #[test]
    fn test_sl_diff_command_output_sl_mode() {
        check_sl_diff_command_output(&TestRepo::init_sl());
    }

    #[test]
    fn test_sl_diff_command_output_git_mode() {
        let repo = TestRepo::prepare(true);
        repo.ok("git", &["-c", "init.defaultBranch=master", "init", "-q"]);
        check_sl_diff_command_output(&repo);
        assert_eq!(true, repo.path().join(".git/sl").is_dir());
    }

    fn check_sl_diff_command_output(repo: &TestRepo) {
        repo.write("lib.rs", FN_BEFORE);
        repo.sl_commit("first");
        repo.write("lib.rs", FN_AFTER);
        let stdout = repo.run_ok(&sl_diff_command(3, None));
        let text = String::from_utf8(stdout).unwrap();
        let expected = "\
diff --git a/lib.rs b/lib.rs
--- a/lib.rs
+++ b/lib.rs
@@ -3,5 +3,5 @@ fn target() {
     let b = 2;
     let c = 3;
     let d = 4;
-    let e = 5;
+    let e = 50;
 }
";
        assert_eq!(expected, text);
    }

    /// Header template and patch. Digests and the date are masked;
    /// everything else, including the function on the @@ line, is
    /// compared exactly. The changed line is outside `-U3` of
    /// `fn target`, so that name is on the header only because of
    /// showfunc.
    fn check_sl_commit_diff_command_output(repo: &TestRepo) {
        repo.write("lib.rs", FN_BEFORE);
        repo.sl_commit("first");
        repo.write("lib.rs", FN_AFTER);
        let c2 = repo.sl_commit_id("second");
        let stdout = repo.run_ok(&sl_commit_diff_command(3, &c2));
        let text = String::from_utf8(stdout).unwrap();
        let expected = "\
commit:      HASH
user:        Live Diff Test <live-diff-test@example.com>
date:        DATE
description:
second

diff --git a/lib.rs b/lib.rs
--- a/lib.rs
+++ b/lib.rs
@@ -3,5 +3,5 @@ fn target() {
     let b = 2;
     let c = 3;
     let d = 4;
-    let e = 5;
+    let e = 50;
 }

";
        assert_eq!(expected, mask_sl_commit_diff_output(&text));
    }

    /// Change on `let e` is four body lines below `fn target`.
    const FN_BEFORE: &str = "\
fn target() {
    let a = 1;
    let b = 2;
    let c = 3;
    let d = 4;
    let e = 5;
}
";
    const FN_AFTER: &str = "\
fn target() {
    let a = 1;
    let b = 2;
    let c = 3;
    let d = 4;
    let e = 50;
}
";

    /// `label` + spaces stay; the field value is replaced.
    fn mask_field_value(line: &str, placeholder: &str) -> String {
        let Some(colon) = line.find(':') else {
            return String::from(line);
        };
        let after = &line[colon + 1..];
        let pad = after.len() - after.trim_start().len();
        let mut out = String::from(&line[..=colon]);
        out.push_str(&after[..pad]);
        out.push_str(placeholder);
        out
    }

    fn mask_sl_commit_diff_output(text: &str) -> String {
        let mut out = String::new();
        for line in text.lines() {
            if line.starts_with("commit:") {
                // Keep the label and spacing; mask only the digest.
                out.push_str(&mask_field_value(line, "HASH"));
                out.push('\n');
            } else if line.starts_with("date:") {
                // Keep the label and spacing; mask only the timestamp.
                out.push_str(&mask_field_value(line, "DATE"));
                out.push('\n');
            } else {
                out.push_str(line);
                out.push('\n');
            }
        }
        out
    }

    #[test]
    fn test_working_copy_status_parsing_and_note() {
        let clean = parse_sl_working_copy_status(b"");
        assert_eq!(WorkingCopyStatus::default(), clean);
        assert_eq!(None, clean.status_note());

        for code in [b"M a.rs\0", b"A b.rs\0", b"R c.rs\0", b"! d.rs\0"] {
            let status = parse_sl_working_copy_status(code);
            assert_eq!(
                WorkingCopyStatus {
                    modified: true,
                    untracked: false,
                },
                status
            );
            assert_eq!(Some("M"), status.status_note());
        }

        let untracked = parse_sl_working_copy_status(b"? new file\nline.txt\0");
        assert_eq!(
            WorkingCopyStatus {
                modified: false,
                untracked: true,
            },
            untracked
        );
        assert_eq!(Some("?"), untracked.status_note());

        let both = parse_sl_working_copy_status(b"A added.rs\0? untracked.rs\0");
        assert_eq!(
            WorkingCopyStatus {
                modified: true,
                untracked: true,
            },
            both
        );
        assert_eq!(Some("?M"), both.status_note());
    }

    #[test]
    fn test_sl_working_copy_status_command_tracks_added_deleted_modified_and_untracked() {
        let repo = TestRepo::init_sl();
        repo.write("a.txt", "one\n");
        repo.write("b.txt", "two\n");
        repo.sl_commit("init");

        // Clean repo.
        let clean = parse_sl_working_copy_status(&repo.run_ok(&sl_working_copy_status_command()));
        assert_eq!(None, clean.status_note());

        // Untracked only -> ?.
        repo.write("new.txt", "u\n");
        let u = parse_sl_working_copy_status(&repo.run_ok(&sl_working_copy_status_command()));
        assert_eq!(Some("?"), u.status_note());

        // Untracked + added -> ?M.
        repo.write("added.txt", "a\n");
        repo.ok("sl", &["add", "added.txt"]);
        let um = parse_sl_working_copy_status(&repo.run_ok(&sl_working_copy_status_command()));
        assert_eq!(Some("?M"), um.status_note());

        // Remove untracked and added; delete tracked file on disk (`!`) -> M.
        fs::remove_file(repo.path().join("new.txt")).unwrap();
        repo.ok("sl", &["forget", "added.txt"]);
        fs::remove_file(repo.path().join("added.txt")).unwrap();
        fs::remove_file(repo.path().join("b.txt")).unwrap();
        let del = parse_sl_working_copy_status(&repo.run_ok(&sl_working_copy_status_command()));
        assert_eq!(Some("M"), del.status_note());
    }
}
