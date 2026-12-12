use bstr::ByteSlice;

use crate::diff::model::DiffOutput;
use crate::diff::model::FileDiff;
use crate::diff::model::Hunk;
use crate::diff::model::HunkLine;
use crate::diff::model::HunkLineKind;
use crate::diff::model::Segment;
use crate::terminal::esc::strip_esc;

impl DiffOutput {
    /// A message that is not a diff (capture error, etc.).
    pub(crate) fn message(text: &str) -> DiffOutput {
        let mut segments = Vec::new();
        for line in split_raw_lines(text.as_bytes()) {
            segments.push(Segment::Text(line.raw));
        }
        DiffOutput::from_segments(segments)
    }
}

/// Parse raw command output into file diffs.
///
/// ANSI escapes are stripped before any structural match. The terminal
/// line parser is not used here.
pub(crate) fn parse_diff(input: &[u8]) -> DiffOutput {
    let raw_lines = split_raw_lines(input);
    let mut segments = Vec::new();
    let mut i = 0;
    while i < raw_lines.len() {
        if let Some((file, next)) = parse_file(&raw_lines, i) {
            segments.push(Segment::File(file));
            i = next;
            continue;
        }
        segments.push(Segment::Text(raw_lines[i].raw.clone()));
        i += 1;
    }
    DiffOutput::from_segments(segments)
}

struct RawLine {
    /// Original line without the trailing newline, ANSI intact.
    raw: String,
    /// `raw` with CSI/OSC/other escapes removed. Used for structure.
    plain: String,
}

fn split_raw_lines(input: &[u8]) -> Vec<RawLine> {
    let mut lines = Vec::new();
    for part in input.lines() {
        let raw = String::from_utf8_lossy(part).into_owned();
        let plain = strip_esc(&raw);
        lines.push(RawLine { raw, plain });
    }
    lines
}

fn parse_file(lines: &[RawLine], start: usize) -> Option<(FileDiff, usize)> {
    let plain = &lines[start].plain;
    let from_diff_cmd = is_diff_command_start(plain);
    let from_pair = is_unified_pair_start(lines, start);
    if !from_diff_cmd && !from_pair {
        return None;
    }

    let mut i = start;
    let mut old_path: Option<String> = None;
    let mut new_path: Option<String> = None;
    let mut old_is_null = false;
    let mut new_is_null = false;
    let mut rename_from: Option<String> = None;
    let mut rename_to: Option<String> = None;
    let mut git_old: Option<String> = None;
    let mut git_new: Option<String> = None;
    let mut rev_path: Option<String> = None;

    if from_diff_cmd {
        if plain.starts_with("diff --git ") {
            let (a, b) = parse_diff_git_paths(plain);
            git_old = a;
            git_new = b;
        } else if plain.starts_with("diff -r ") {
            rev_path = parse_diff_r_path(plain);
        } else if plain.starts_with("diff --cc ") || plain.starts_with("diff --combined ") {
            // Combined diffs: one path.
            let path = plain
                .strip_prefix("diff --cc ")
                .or_else(|| plain.strip_prefix("diff --combined "))
                .map(parse_path_field);
            git_old = path.clone();
            git_new = path;
        }
        i += 1;
    }

    // Metadata lines, including a leading ---/+++ pair.
    while i < lines.len() {
        let text = &lines[i].plain;
        if is_diff_command_start(text) {
            break;
        }
        if is_hunk_header(text) || is_binary_notice(text) || text.starts_with("GIT binary patch") {
            break;
        }
        if !is_header_meta(text) {
            // Blank lines between the header and the first hunk are
            // skipped. Anything else ends the header; leave it for the
            // body/outer parser.
            if text.is_empty() {
                i += 1;
                continue;
            }
            break;
        }
        if is_minus_file_line(text) {
            match path_from_marker(text) {
                None => old_is_null = true,
                Some(path) => {
                    old_path = Some(path);
                    old_is_null = false;
                }
            }
        } else if is_plus_file_line(text) {
            match path_from_marker(text) {
                None => new_is_null = true,
                Some(path) => {
                    new_path = Some(path);
                    new_is_null = false;
                }
            }
        } else if let Some(path) = text.strip_prefix("rename from ") {
            rename_from = Some(parse_path_field(path));
        } else if let Some(path) = text.strip_prefix("rename to ") {
            rename_to = Some(parse_path_field(path));
        } else if let Some(path) = text.strip_prefix("copy from ") {
            rename_from = Some(parse_path_field(path));
        } else if let Some(path) = text.strip_prefix("copy to ") {
            rename_to = Some(parse_path_field(path));
        }
        i += 1;
    }

    let mut binary = false;
    let mut hunks = Vec::new();
    let combined = lines[start].plain.starts_with("diff --cc ")
        || lines[start].plain.starts_with("diff --combined ");

    // Skip blanks before the body.
    while i < lines.len() && lines[i].plain.is_empty() {
        i += 1;
    }

    if i < lines.len() && is_binary_notice(&lines[i].plain) {
        binary = true;
        i += 1;
    } else if i < lines.len() && lines[i].plain.starts_with("GIT binary patch") {
        binary = true;
        i += 1;
        while i < lines.len() && !is_file_start(lines, i) {
            i += 1;
        }
    } else if combined {
        // Keep combined-diff body lines as notes inside one hunk so the
        // text is not dropped, and stop at the next file.
        let mut body = Vec::new();
        while i < lines.len() && !is_file_start(lines, i) {
            if is_hunk_header(&lines[i].plain) || lines[i].plain.starts_with("@@@") {
                // Fall through: store the line as a note.
            }
            body.push(HunkLine {
                kind: HunkLineKind::Note,
                text: lines[i].plain.clone(),
            });
            i += 1;
        }
        if !body.is_empty() {
            hunks.push(Hunk {
                old_start: 0,
                old_len: 0,
                new_start: 0,
                new_len: 0,
                section: String::new(),
                lines: body,
            });
        }
    } else {
        while i < lines.len() && is_hunk_header(&lines[i].plain) {
            let Some(hunk_header) = parse_hunk_header(&lines[i].plain) else {
                break;
            };
            i += 1;
            let (hunk_lines, next) =
                parse_hunk_lines(lines, i, hunk_header.old_len, hunk_header.new_len);
            i = next;
            hunks.push(Hunk {
                old_start: hunk_header.old_start,
                old_len: hunk_header.old_len,
                new_start: hunk_header.new_start,
                new_len: hunk_header.new_len,
                section: hunk_header.section,
                lines: hunk_lines,
            });
            while i < lines.len() && lines[i].plain.is_empty() {
                // A blank line is not part of the hunk (counts are done).
                // Leave it if the next non-blank is not another hunk, so
                // it stays visible; if another hunk follows, skip it.
                if i + 1 < lines.len() && is_hunk_header(&lines[i + 1].plain) {
                    i += 1;
                } else {
                    break;
                }
            }
        }
    }

    let old = if old_is_null {
        None
    } else {
        rename_from
            .or(old_path)
            .or(git_old)
            .or_else(|| rev_path.clone())
    };
    let new = if new_is_null {
        None
    } else {
        rename_to.or(new_path).or(git_new).or(rev_path)
    };

    // A diff command with no paths and no body is still a file, but a
    // bare ---/+++ pair that we entered must have been a real pair.
    Some((
        FileDiff {
            old,
            new,
            binary,
            hunks,
        },
        i,
    ))
}

struct HunkHeader {
    old_start: u32,
    old_len: u32,
    new_start: u32,
    new_len: u32,
    section: String,
}

fn parse_hunk_lines(
    lines: &[RawLine],
    start: usize,
    old_len: u32,
    new_len: u32,
) -> (Vec<HunkLine>, usize) {
    let mut out = Vec::new();
    let mut i = start;
    let mut old_left = old_len;
    let mut new_left = new_len;
    while (old_left > 0 || new_left > 0) && i < lines.len() {
        let text = &lines[i].plain;
        if let Some(rest) = strip_hunk_prefix(text, ' ') {
            if old_left == 0 || new_left == 0 {
                break;
            }
            out.push(HunkLine {
                kind: HunkLineKind::Context,
                text: rest,
            });
            old_left -= 1;
            new_left -= 1;
            i += 1;
        } else if let Some(rest) = strip_hunk_prefix(text, '-') {
            if old_left == 0 {
                break;
            }
            out.push(HunkLine {
                kind: HunkLineKind::Delete,
                text: rest,
            });
            old_left -= 1;
            i += 1;
        } else if let Some(rest) = strip_hunk_prefix(text, '+') {
            if new_left == 0 {
                break;
            }
            out.push(HunkLine {
                kind: HunkLineKind::Insert,
                text: rest,
            });
            new_left -= 1;
            i += 1;
        } else if text.starts_with('\\') {
            out.push(HunkLine {
                kind: HunkLineKind::Note,
                text: text.clone(),
            });
            i += 1;
        } else {
            break;
        }
    }
    // Counts do not include the marker, so it can sit after the last
    // counted line, once old_left and new_left are already 0.
    while i < lines.len() && lines[i].plain.starts_with('\\') {
        out.push(HunkLine {
            kind: HunkLineKind::Note,
            text: lines[i].plain.clone(),
        });
        i += 1;
    }
    (out, i)
}

/// Strip a one-character diff prefix. The prefix must be present; the
/// rest of the line (possibly empty) is the file text.
fn strip_hunk_prefix(text: &str, prefix: char) -> Option<String> {
    let mut chars = text.chars();
    if chars.next() == Some(prefix) {
        Some(chars.as_str().to_owned())
    } else {
        None
    }
}

fn parse_hunk_header(line: &str) -> Option<HunkHeader> {
    let mut s = line.strip_prefix("@@ ")?;
    s = s.strip_prefix('-')?;
    let (old_start, rest) = parse_u32_prefix(s)?;
    s = rest;
    let (old_len, rest) = match s.strip_prefix(',') {
        Some(rest) => parse_u32_prefix(rest)?,
        None => (1, s),
    };
    s = rest;
    s = s.strip_prefix(' ')?;
    s = s.strip_prefix('+')?;
    let (new_start, rest) = parse_u32_prefix(s)?;
    s = rest;
    let (new_len, rest) = match s.strip_prefix(',') {
        Some(rest) => parse_u32_prefix(rest)?,
        None => (1, s),
    };
    s = rest;
    s = s.strip_prefix(" @@")?;
    let section = match s.strip_prefix(' ') {
        Some(rest) => rest.trim_end().to_owned(),
        None => s.trim_end().to_owned(),
    };
    Some(HunkHeader {
        old_start,
        old_len,
        new_start,
        new_len,
        section,
    })
}

fn parse_u32_prefix(s: &str) -> Option<(u32, &str)> {
    let end = s
        .char_indices()
        .find(|(_, c)| !c.is_ascii_digit())
        .map(|(i, _)| i)
        .unwrap_or(s.len());
    if end == 0 {
        return None;
    }
    let n = s[..end].parse::<u32>().ok()?;
    Some((n, &s[end..]))
}

fn is_file_start(lines: &[RawLine], index: usize) -> bool {
    is_diff_command_start(&lines[index].plain) || is_unified_pair_start(lines, index)
}

fn is_diff_command_start(text: &str) -> bool {
    text.starts_with("diff --git ")
        || text.starts_with("diff --cc ")
        || text.starts_with("diff --combined ")
        || text.starts_with("diff -r ")
}

fn is_unified_pair_start(lines: &[RawLine], index: usize) -> bool {
    let Some(next) = lines.get(index + 1) else {
        return false;
    };
    is_minus_file_line(&lines[index].plain) && is_plus_file_line(&next.plain)
}

fn is_hunk_header(text: &str) -> bool {
    text.starts_with("@@ ") || text.starts_with("@@\t")
}

fn is_binary_notice(text: &str) -> bool {
    text.starts_with("Binary files ") || text.starts_with("Binary file ")
}

fn is_header_meta(text: &str) -> bool {
    is_minus_file_line(text)
        || is_plus_file_line(text)
        || text.starts_with("old mode ")
        || text.starts_with("new mode ")
        || text.starts_with("deleted file mode ")
        || text.starts_with("new file mode ")
        || text.starts_with("copy from ")
        || text.starts_with("copy to ")
        || text.starts_with("rename from ")
        || text.starts_with("rename to ")
        || text.starts_with("similarity index ")
        || text.starts_with("dissimilarity index ")
        || text.starts_with("index ")
}

fn is_minus_file_line(text: &str) -> bool {
    // `--- ` / `---\t` are file markers. A marker with no space (`---`)
    // is not used by git or sl.
    text.starts_with("--- ") || text.starts_with("---\t")
}

fn is_plus_file_line(text: &str) -> bool {
    text.starts_with("+++ ") || text.starts_with("+++\t")
}

/// Path from a `---` / `+++` line. `None` means `/dev/null`.
fn path_from_marker(line: &str) -> Option<String> {
    let rest = line
        .strip_prefix("--- ")
        .or_else(|| line.strip_prefix("---\t"))
        .or_else(|| line.strip_prefix("+++ "))
        .or_else(|| line.strip_prefix("+++\t"))?;
    let path = parse_path_field(rest);
    if path == "/dev/null" {
        None
    } else {
        Some(strip_ab_prefix(&path).to_owned())
    }
}

fn parse_path_field(s: &str) -> String {
    let s = s.trim_end();
    let s = match s.split_once('\t') {
        Some((path, _)) => path,
        None => s,
    };
    let s = s.trim();
    if s.starts_with('"') {
        let (path, _) = take_quoted(s);
        return path;
    }
    s.to_owned()
}

fn take_quoted(s: &str) -> (String, &str) {
    let Some(rest) = s.strip_prefix('"') else {
        return (s.to_owned(), "");
    };
    let mut out = String::new();
    let mut chars = rest.char_indices();
    while let Some((idx, c)) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some((_, escaped)) => out.push(match escaped {
                    'n' => '\n',
                    't' => '\t',
                    'r' => '\r',
                    other => other,
                }),
                None => {
                    out.push('\\');
                    return (out, "");
                }
            }
            continue;
        }
        if c == '"' {
            let next = idx + 1;
            return (out, &rest[next..]);
        }
        out.push(c);
    }
    (out, "")
}

fn parse_diff_git_paths(line: &str) -> (Option<String>, Option<String>) {
    let Some(rest) = line.strip_prefix("diff --git ") else {
        return (None, None);
    };
    let (old, new) = parse_two_paths(rest);
    (normalize_side(&old), normalize_side(&new))
}

fn parse_two_paths(s: &str) -> (String, String) {
    let s = s.trim();
    if s.starts_with('"') {
        let (first, rest) = take_quoted(s);
        let rest = rest.trim_start();
        let second = if rest.starts_with('"') {
            take_quoted(rest).0
        } else {
            rest.to_owned()
        };
        return (first, second);
    }
    if s.starts_with("a/") {
        if let Some(pos) = s.find(" b/") {
            return (s[..pos].to_owned(), s[pos + 1..].to_owned());
        }
    }
    match s.rsplit_once(' ') {
        Some((old, new)) => (old.to_owned(), new.to_owned()),
        None => (s.to_owned(), s.to_owned()),
    }
}

fn parse_diff_r_path(line: &str) -> Option<String> {
    let mut rest = line.strip_prefix("diff -r ")?;
    // First revision token.
    let space = rest.find(' ')?;
    rest = &rest[space + 1..];
    if let Some(after) = rest.strip_prefix("-r ") {
        let space = after.find(' ')?;
        rest = &after[space + 1..];
    }
    let path = parse_path_field(rest);
    if path.is_empty() {
        None
    } else {
        Some(strip_ab_prefix(&path).to_owned())
    }
}

fn normalize_side(path: &str) -> Option<String> {
    let path = parse_path_field(path);
    if path == "/dev/null" {
        None
    } else {
        Some(strip_ab_prefix(&path).to_owned())
    }
}

fn strip_ab_prefix(path: &str) -> &str {
    if let Some(rest) = path.strip_prefix("a/") {
        rest
    } else if let Some(rest) = path.strip_prefix("b/") {
        rest
    } else {
        path
    }
}

#[cfg(test)]
mod tests {
    use crate::diff::model::FileDiff;
    use crate::diff::model::Hunk;
    use crate::diff::model::HunkLine;
    use crate::diff::model::HunkLineKind;
    use crate::diff::parse::parse_diff;
    use crate::diff::view::file_header_index;

    fn files_of(input: &[u8]) -> Vec<FileDiff> {
        parse_diff(input).files().into_iter().cloned().collect()
    }

    fn line(kind: HunkLineKind, text: &str) -> HunkLine {
        HunkLine {
            kind,
            text: text.to_owned(),
        }
    }

    #[test]
    fn test_git_extended_two_files() {
        let input = b"\
diff --git a/foo.rs b/foo.rs
index 1111111..2222222 100644
--- a/foo.rs
+++ b/foo.rs
@@ -1,2 +1,2 @@
-old
+new
diff --git a/bar.rs b/bar.rs
new file mode 100644
--- /dev/null
+++ b/bar.rs
@@ -0,0 +1 @@
+hello
";
        assert_eq!(
            vec![
                FileDiff {
                    old: Some(String::from("foo.rs")),
                    new: Some(String::from("foo.rs")),
                    binary: false,
                    hunks: vec![Hunk {
                        old_start: 1,
                        old_len: 2,
                        new_start: 1,
                        new_len: 2,
                        section: String::new(),
                        lines: vec![
                            line(HunkLineKind::Delete, "old"),
                            line(HunkLineKind::Insert, "new"),
                        ],
                    }],
                },
                FileDiff {
                    old: None,
                    new: Some(String::from("bar.rs")),
                    binary: false,
                    hunks: vec![Hunk {
                        old_start: 0,
                        old_len: 0,
                        new_start: 1,
                        new_len: 1,
                        section: String::new(),
                        lines: vec![line(HunkLineKind::Insert, "hello")],
                    }],
                },
            ],
            files_of(input)
        );
    }

    #[test]
    fn test_colored_git_header_matches_plain() {
        let plain = b"\
diff --git a/foo b/foo
new file mode 100644
--- /dev/null
+++ b/foo
@@ -0,0 +1 @@
+x
";
        let colored = b"\
\x1b[1mdiff --git a/foo b/foo\x1b[0m
\x1b[1m\x1b[36mnew file mode 100644\x1b[0m
\x1b[1m\x1b[31m--- /dev/null\x1b[0m
\x1b[1m\x1b[32m+++ b/foo\x1b[0m
\x1b[35m@@ -0,0 +1 @@\x1b[39m
\x1b[32m+x\x1b[39m
";
        assert_eq!(files_of(plain), files_of(colored));
        assert_eq!(
            vec![FileDiff {
                old: None,
                new: Some(String::from("foo")),
                binary: false,
                hunks: vec![Hunk {
                    old_start: 0,
                    old_len: 0,
                    new_start: 1,
                    new_len: 1,
                    section: String::new(),
                    lines: vec![line(HunkLineKind::Insert, "x")],
                }],
            }],
            files_of(colored)
        );
    }

    #[test]
    fn test_sl_unified_header() {
        let input = b"\
diff -r 84ed658d4664 foo.rs
--- a/foo.rs\tThu Jan 01 00:00:00 1970 +0000
+++ b/foo.rs\tMon Nov 16 02:57:15 2026 +0000
@@ -1 +1 @@
-old
+new
";
        assert_eq!(
            vec![FileDiff {
                old: Some(String::from("foo.rs")),
                new: Some(String::from("foo.rs")),
                binary: false,
                hunks: vec![Hunk {
                    old_start: 1,
                    old_len: 1,
                    new_start: 1,
                    new_len: 1,
                    section: String::new(),
                    lines: vec![
                        line(HunkLineKind::Delete, "old"),
                        line(HunkLineKind::Insert, "new"),
                    ],
                }],
            }],
            files_of(input)
        );
    }

    #[test]
    fn test_rename_paths() {
        let input = b"\
diff --git a/old b/new
similarity index 95%
rename from old
rename to new
index abcdef0..1234567 100644
--- a/old
+++ b/new
@@ -1 +1 @@
-a
+b
";
        let files = files_of(input);
        assert_eq!(1, files.len());
        assert_eq!(Some(String::from("old")), files[0].old);
        assert_eq!(Some(String::from("new")), files[0].new);
        assert_eq!(1, files[0].hunks.len());
    }

    #[test]
    fn test_binary_file() {
        let input = b"\
diff --git a/foo.bin b/foo.bin
index 1111111..2222222 100644
Binary files a/foo.bin and b/foo.bin differ
diff --git a/bar b/bar
--- a/bar
+++ b/bar
@@ -1 +1 @@
-a
+b
";
        let files = files_of(input);
        assert_eq!(2, files.len());
        assert_eq!(true, files[0].binary);
        assert_eq!(true, files[0].hunks.is_empty());
        assert_eq!(Some(String::from("foo.bin")), files[0].old);
        assert_eq!(false, files[1].binary);
        assert_eq!(Some(String::from("bar")), files[1].new);
    }

    #[test]
    fn test_classic_unified_pair() {
        let input = b"\
--- a/foo
+++ b/foo
@@ -1 +1 @@
-a
+b
";
        assert_eq!(
            vec![FileDiff {
                old: Some(String::from("foo")),
                new: Some(String::from("foo")),
                binary: false,
                hunks: vec![Hunk {
                    old_start: 1,
                    old_len: 1,
                    new_start: 1,
                    new_len: 1,
                    section: String::new(),
                    lines: vec![
                        line(HunkLineKind::Delete, "a"),
                        line(HunkLineKind::Insert, "b"),
                    ],
                }],
            }],
            files_of(input)
        );
    }

    #[test]
    fn test_deleted_file() {
        let input = b"\
diff --git a/gone.rs b/gone.rs
deleted file mode 100644
--- a/gone.rs
+++ /dev/null
@@ -1 +0,0 @@
-bye
";
        let files = files_of(input);
        assert_eq!(1, files.len());
        assert_eq!(Some(String::from("gone.rs")), files[0].old);
        assert_eq!(None, files[0].new);
        assert_eq!(
            vec![line(HunkLineKind::Delete, "bye")],
            files[0].hunks[0].lines
        );
    }

    #[test]
    fn test_preamble_and_exit_status_are_not_files() {
        let input = b"\
exit status: 1
diff --git a/foo b/foo
--- a/foo
+++ b/foo
@@ -1 +1 @@
-a
+b
exit status: 3
";
        let output = parse_diff(input);
        assert_eq!(1, output.files().len());
        assert_eq!(Some(String::from("foo")), output.files()[0].new);
        let view = output.view();
        let text: Vec<String> = view.lines.iter().map(|l| l.plain_text()).collect();
        assert_eq!("exit status: 1", text[0]);
        assert_eq!("foo", text[1]);
        assert_eq!(true, text.iter().any(|l| l == "exit status: 3"));
        assert_eq!(None, file_header_index(&view.headers, 0));
        assert_eq!(Some(0), file_header_index(&view.headers, 1));
    }

    #[test]
    fn test_non_diff_has_no_files() {
        let output = parse_diff(b"hello\nworld\n");
        assert_eq!(true, output.files().is_empty());
        let view = output.view();
        assert_eq!(2, view.lines.len());
        assert_eq!("hello", view.lines[0].plain_text());
        assert_eq!("world", view.lines[1].plain_text());
        assert_eq!(true, view.headers.is_empty());
    }

    #[test]
    fn test_hunk_body_does_not_start_a_file() {
        let input = b"\
diff --git a/foo b/foo
--- a/foo
+++ b/foo
@@ -1,3 +1,3 @@
-diff --git a/x b/x
+diff --git a/y b/y
 context diff --git a/z b/z
";
        let files = files_of(input);
        assert_eq!(1, files.len());
        assert_eq!(
            vec![
                line(HunkLineKind::Delete, "diff --git a/x b/x"),
                line(HunkLineKind::Insert, "diff --git a/y b/y"),
                line(HunkLineKind::Context, "context diff --git a/z b/z"),
            ],
            files[0].hunks[0].lines
        );
    }

    #[test]
    fn test_hunk_counts_keep_minus_marker_lookalike() {
        // A removed line whose text is `-- a/bar` is written as `--- a/bar`.
        // The hunk count must keep it inside the hunk, not start a new file.
        let input = b"\
diff --git a/foo b/foo
--- a/foo
+++ b/foo
@@ -2,2 +1 @@
--- a/bar
-x
+y
--- a/next
+++ b/next
@@ -1 +1 @@
-p
+q
";
        let files = files_of(input);
        assert_eq!(2, files.len());
        assert_eq!(
            vec![
                line(HunkLineKind::Delete, "-- a/bar"),
                line(HunkLineKind::Delete, "x"),
                line(HunkLineKind::Insert, "y"),
            ],
            files[0].hunks[0].lines
        );
        assert_eq!(Some(String::from("next")), files[1].new);
    }

    #[test]
    fn test_context_and_section() {
        let input = b"\
diff --git a/foo b/foo
--- a/foo
+++ b/foo
@@ -10,4 +10,4 @@ fn foo()
 keep
-old
+new
 keep2
";
        let files = files_of(input);
        assert_eq!("fn foo()", files[0].hunks[0].section);
        assert_eq!(10, files[0].hunks[0].old_start);
        assert_eq!(
            vec![
                line(HunkLineKind::Context, "keep"),
                line(HunkLineKind::Delete, "old"),
                line(HunkLineKind::Insert, "new"),
                line(HunkLineKind::Context, "keep2"),
            ],
            files[0].hunks[0].lines
        );
    }

    #[test]
    fn test_no_newline_marker() {
        let input = b"\
diff --git a/foo b/foo
--- a/foo
+++ b/foo
@@ -1 +1 @@
-old
\\ No newline at end of file
+new
\\ No newline at end of file
";
        let files = files_of(input);
        assert_eq!(
            vec![
                line(HunkLineKind::Delete, "old"),
                line(HunkLineKind::Note, "\\ No newline at end of file"),
                line(HunkLineKind::Insert, "new"),
                line(HunkLineKind::Note, "\\ No newline at end of file"),
            ],
            files[0].hunks[0].lines
        );
    }

    #[test]
    fn test_empty_input() {
        let output = parse_diff(b"");
        assert_eq!(true, output.files().is_empty());
        let view = output.view();
        assert_eq!(1, view.lines.len());
        assert_eq!("(no changes)", view.lines[0].plain_text());
        assert_eq!(true, view.headers.is_empty());
    }
}
