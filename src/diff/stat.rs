use std::cmp;

use unicode_width::UnicodeWidthChar;
use unicode_width::UnicodeWidthStr;

use crate::diff::model::FileDiff;
use crate::diff::model::HunkLineKind;
use crate::diff::model::file_header_text;
use crate::diff::preamble::CommitPreamble;
use crate::terminal::bg::TerminalBg;
use crate::terminal::line::Line;
use crate::terminal::style::Style;
use crate::terminal::width::Width;
use crate::theme::diff_file_header_style;
use crate::theme::diff_note_style;
use crate::theme::diffstat_delete_style;
use crate::theme::diffstat_insert_style;
use crate::theme::row_highlight;

const MIN_STAT_GRAPH_WIDTH: usize = 10;
const UNTRACKED_TAG: &str = "untracked";
const UNTRACKED_TAG_WIDTH: usize = 9;

/// One row per file for the file-list mode, in `git diff --stat` form:
/// a path column, `|`, the change count, and a `+`/`-` bar.
/// `selected` is drawn with a grey / dark-grey background.
pub(crate) fn file_list_lines(
    files: &[&FileDiff],
    untracked: &[String],
    selected: usize,
    terminal_bg: TerminalBg,
    width: Width,
    commit: &CommitPreamble,
) -> Vec<Line> {
    let mut lines = Vec::new();
    for text in &commit.header {
        lines.push(Line::from_styled(text, Style::default()));
    }
    if !commit.header.is_empty() && !commit.description.is_empty() {
        lines.push(Line::from_styled("", Style::default()));
    }
    for (i, text) in commit.description.iter().enumerate() {
        let style = if i == 0 {
            diff_file_header_style()
        } else {
            Style::default()
        };
        lines.push(Line::from_styled(text, style));
    }
    if !commit.is_empty() {
        lines.push(Line::from_styled("", Style::default()));
    }
    if files.is_empty() {
        if untracked.is_empty() {
            lines.push(Line::from_styled("(no files)", diff_note_style()));
            return lines;
        }
    }
    let cols = usize::try_from(width.0).unwrap_or(0);
    let names: Vec<String> = files.iter().map(|file| file_header_text(file)).collect();
    let counts: Vec<(u32, u32)> = files.iter().map(|file| file_change_counts(file)).collect();
    let max_change = counts
        .iter()
        .map(|(ins, del)| ins.saturating_add(*del))
        .max()
        .unwrap_or(0);
    let any_binary = files.iter().any(|file| file.binary);
    // "Bin" needs 3 columns; otherwise the decimal width of max_change.
    let num_w = cmp::max(decimal_width(max_change), if any_binary { 3 } else { 1 });
    // "> " / "  " plus " | " plus the count plus a space before the bar.
    let cursor_w = 2usize;
    // The count column is `num_w` plus a space. Untracked rows put the
    // tag in that right-hand area, so reserve the tag width when any
    // are present and the bar will sit in whatever is left.
    let right_w = if untracked.is_empty() {
        num_w + 1
    } else {
        let stat_right = num_w + 1;
        if stat_right < UNTRACKED_TAG_WIDTH {
            UNTRACKED_TAG_WIDTH
        } else {
            stat_right
        }
    };
    let fixed = cursor_w + 3 + right_w;
    let remain = cols.saturating_sub(fixed);
    let max_name = names
        .iter()
        .map(|name| UnicodeWidthStr::width(name.as_str()))
        .chain(
            untracked
                .iter()
                .map(|name| UnicodeWidthStr::width(name.as_str())),
        )
        .max()
        .unwrap_or(0);
    // Reserve up to MIN_STAT_GRAPH_WIDTH columns for the bar (capped by
    // max_change and remain / 3) so long paths get the rest; when paths
    // fit with room to spare, let the bar expand into the leftover space.
    let max_bar = usize::try_from(max_change).unwrap_or(usize::MAX);
    let min_graph = cmp::min(cmp::min(max_bar, MIN_STAT_GRAPH_WIDTH), remain / 3);
    let (name_w, graph_w) = if max_name.saturating_add(min_graph) <= remain {
        (max_name, remain - max_name)
    } else {
        (remain - min_graph, min_graph)
    };

    for (i, file) in files.iter().enumerate() {
        let selected_row = i == selected;
        let mut name_style = diff_file_header_style();
        let mut plain_style = Style::default();
        let mut ins_style = diffstat_insert_style();
        let mut del_style = diffstat_delete_style();
        if selected_row {
            let bg = Some(row_highlight(terminal_bg));
            name_style.bg = bg;
            plain_style.bg = bg;
            ins_style.bg = bg;
            del_style.bg = bg;
        }
        let mut line = Line::new();
        line.push_styled(if selected_row { "> " } else { "  " }, name_style);
        let shown = fit_name(&names[i], name_w);
        line.push_styled(&shown, name_style);
        let pad = name_w.saturating_sub(UnicodeWidthStr::width(shown.as_str()));
        if pad > 0 {
            line.push_styled(&" ".repeat(pad), name_style);
        }
        line.push_styled(" | ", plain_style);
        if file.binary {
            line.push_styled(&format!("{:>width$}", "Bin", width = num_w), plain_style);
        } else {
            let (ins, del) = counts[i];
            let total = ins.saturating_add(del);
            line.push_styled(&format!("{total:>num_w$}"), plain_style);
            line.push_styled(" ", plain_style);
            let (plus, minus) = stat_graph(ins, del, max_change, graph_w);
            if plus > 0 {
                line.push_styled(&"+".repeat(plus), ins_style);
            }
            if minus > 0 {
                line.push_styled(&"-".repeat(minus), del_style);
            }
        }
        if selected_row {
            let used = usize::try_from(line.width().0).unwrap_or(0);
            if used < cols {
                line.push_styled(&" ".repeat(cols - used), plain_style);
            }
        }
        lines.push(line);
    }
    // Untracked rows follow the stat and share its name column so `|`
    // lines up.
    for (j, path) in untracked.iter().enumerate() {
        let selected_row = files.len().saturating_add(j) == selected;
        push_untracked_list_row(&mut lines, path, selected_row, name_w, cols, terminal_bg);
    }
    lines
}

fn file_change_counts(file: &FileDiff) -> (u32, u32) {
    let mut ins = 0u32;
    let mut del = 0u32;
    for hunk in &file.hunks {
        for line in &hunk.lines {
            match line.kind {
                HunkLineKind::Insert => ins = ins.saturating_add(1),
                HunkLineKind::Delete => del = del.saturating_add(1),
                HunkLineKind::Context | HunkLineKind::Note => {}
            }
        }
    }
    (ins, del)
}

fn push_untracked_list_row(
    lines: &mut Vec<Line>,
    path: &str,
    selected_row: bool,
    name_w: usize,
    cols: usize,
    terminal_bg: TerminalBg,
) {
    let cursor_w = 2usize;
    let pipe_w = 3usize;
    let overhead = cursor_w
        .saturating_add(pipe_w)
        .saturating_add(UNTRACKED_TAG_WIDTH);
    let mut name_style = diff_file_header_style();
    let mut plain_style = Style::default();
    let mut tag_style = diff_note_style();
    if selected_row {
        let bg = Some(row_highlight(terminal_bg));
        name_style.bg = bg;
        plain_style.bg = bg;
        tag_style.bg = bg;
    }
    let mut line = Line::new();
    line.push_styled(if selected_row { "> " } else { "  " }, name_style);
    // Keep the tag when the row can hold cursor + pipe + tag.
    // Shrink the name column if the aligned width would overflow.
    if overhead <= cols {
        let mut budget = name_w;
        if overhead.saturating_add(budget) > cols {
            budget = cols.saturating_sub(overhead);
        }
        let shown = fit_name(path, budget);
        line.push_styled(&shown, name_style);
        let pad = budget.saturating_sub(UnicodeWidthStr::width(shown.as_str()));
        if pad > 0 {
            line.push_styled(&" ".repeat(pad), name_style);
        }
        line.push_styled(" | ", plain_style);
        line.push_styled(UNTRACKED_TAG, tag_style);
    } else {
        let budget = cols.saturating_sub(cursor_w);
        let shown = fit_name(path, budget);
        line.push_styled(&shown, name_style);
    }
    if selected_row {
        let used = usize::try_from(line.width().0).unwrap_or(0);
        if used < cols {
            line.push_styled(&" ".repeat(cols - used), plain_style);
        }
    }
    lines.push(line);
}

fn decimal_width(n: u32) -> usize {
    if n == 0 {
        return 1;
    }
    let mut n = n;
    let mut w = 0;
    while n > 0 {
        w += 1;
        n /= 10;
    }
    w
}

/// Keep the right-hand side of `name` (the file name) when it must shrink.
fn fit_name(name: &str, max_w: usize) -> String {
    let w = UnicodeWidthStr::width(name);
    if w <= max_w {
        return name.to_owned();
    }
    if max_w == 0 {
        return String::new();
    }
    if max_w < 4 {
        return take_suffix_width(name, max_w);
    }
    let mut out = String::from("...");
    out.push_str(&take_suffix_width(name, max_w - 3));
    out
}

fn take_suffix_width(name: &str, max_w: usize) -> String {
    let mut cols = 0usize;
    let mut start = name.len();
    for (i, ch) in name.char_indices().rev() {
        let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
        if cols + cw > max_w {
            break;
        }
        cols += cw;
        start = i;
    }
    name[start..].to_owned()
}

/// Split a `+`/`-` bar of at most `graph_w` columns between inserts and
/// deletes, scaled so the largest file fills the bar.
fn stat_graph(ins: u32, del: u32, max_change: u32, graph_w: usize) -> (usize, usize) {
    let total = ins.saturating_add(del);
    if total == 0 || graph_w == 0 || max_change == 0 {
        return (0, 0);
    }
    let total_us = usize::try_from(total).unwrap_or(usize::MAX);
    let max_us = usize::try_from(max_change).unwrap_or(usize::MAX);
    let marks = if max_us <= graph_w {
        total_us
    } else {
        cmp::max((total_us.saturating_mul(graph_w)) / max_us, 1)
    };
    if del == 0 {
        return (marks, 0);
    }
    if ins == 0 {
        return (0, marks);
    }
    let ins_us = usize::try_from(ins).unwrap_or(usize::MAX);
    let mut plus = ins_us.saturating_mul(marks) / total_us;
    let mut minus = marks.saturating_sub(plus);
    if plus == 0 {
        plus = 1;
        minus = marks.saturating_sub(1);
    } else if minus == 0 {
        minus = 1;
        plus = marks.saturating_sub(1);
    }
    (plus, minus)
}

#[cfg(test)]
mod tests {
    use crate::diff::model::FileDiff;
    use crate::diff::model::Hunk;
    use crate::diff::model::HunkLine;
    use crate::diff::model::HunkLineKind;
    use crate::diff::parse::parse_diff;
    use crate::diff::preamble::CommitPreamble;
    use crate::diff::stat::file_list_lines;
    use crate::terminal::bg::TerminalBg;
    use crate::terminal::color::TerminalColor;
    use crate::terminal::width::Width;

    fn owned_lines(lines: &[&str]) -> Vec<String> {
        lines.iter().map(|line| String::from(*line)).collect()
    }

    fn line(kind: HunkLineKind, text: &str) -> HunkLine {
        HunkLine {
            kind,
            text: text.to_owned(),
        }
    }

    fn synthetic_insert_file(path: &str, inserts: u32) -> FileDiff {
        let mut lines = Vec::new();
        for _ in 0..inserts {
            lines.push(line(HunkLineKind::Insert, "x"));
        }
        FileDiff {
            old: Some(path.to_owned()),
            new: Some(path.to_owned()),
            binary: false,
            hunks: vec![Hunk {
                old_start: 1,
                old_len: 0,
                new_start: 1,
                new_len: inserts,
                section: String::new(),
                lines,
            }],
        }
    }

    #[test]
    fn test_file_list_lines_marks_selection_and_counts() {
        let input = b"\
diff --git a/foo b/foo
--- a/foo
+++ b/foo
@@ -1 +1,2 @@
-old
+new
+extra
diff --git a/bar b/bar
--- a/bar
+++ b/bar
@@ -1 +1 @@
-a
+b
";
        let output = parse_diff(input);
        let files = output.files();
        let lines = file_list_lines(
            &files,
            &[],
            1,
            TerminalBg::Dark,
            Width(40),
            &CommitPreamble::empty(),
        );
        assert_eq!(2, lines.len());
        // git --stat: paths padded so `|` aligns, then the change count
        // and a +/- bar. foo is +2-1 (total 3); bar is +1-1 (total 2).
        let a = lines[0].plain_text();
        let b = lines[1].plain_text();
        assert_eq!(true, a.starts_with("  foo"));
        assert_eq!(true, b.starts_with("> bar"));
        let pipe_a = a.find(" | ").unwrap();
        let pipe_b = b.find(" | ").unwrap();
        assert_eq!(pipe_a, pipe_b);
        assert_eq!(true, a[pipe_a..].starts_with(" | 3 "));
        assert_eq!(true, b[pipe_b..].starts_with(" | 2 "));
        assert_eq!(
            true,
            lines[1]
                .spans
                .iter()
                .all(|s| s.style.bg == Some(TerminalColor::Ansi256(8)))
        );
        assert_eq!(true, lines[0].spans.iter().all(|s| s.style.bg.is_none()));
        assert_eq!(false, lines[1].spans.iter().any(|s| s.style.reverse));
        let ins = lines[0]
            .spans
            .iter()
            .find(|s| {
                let t = s.content.as_ref().as_str();
                !t.is_empty() && t.chars().all(|c| c == '+')
            })
            .unwrap();
        let del = lines[0]
            .spans
            .iter()
            .find(|s| {
                let t = s.content.as_ref().as_str();
                !t.is_empty() && t.chars().all(|c| c == '-')
            })
            .unwrap();
        // max change is 3 and the bar is wide, so marks are unscaled:
        // two inserts and one delete.
        assert_eq!("++", ins.content.as_ref().as_str());
        assert_eq!("-", del.content.as_ref().as_str());
        assert_eq!(Some(TerminalColor::Green), ins.style.fg);
        assert_eq!(Some(TerminalColor::Red), del.style.fg);
    }

    #[test]
    fn test_file_list_stat_aligns_unequal_names() {
        let input = b"\
diff --git a/x b/x
--- a/x
+++ b/x
@@ -1 +1 @@
-a
+b
diff --git a/much/longer/path.rs b/much/longer/path.rs
--- a/much/longer/path.rs
+++ b/much/longer/path.rs
@@ -1,4 +1,4 @@
-a
-b
-c
-d
+w
+x
+y
+z
";
        let output = parse_diff(input);
        let files = output.files();
        let lines = file_list_lines(
            &files,
            &[],
            0,
            TerminalBg::Dark,
            Width(60),
            &CommitPreamble::empty(),
        );
        let a = lines[0].plain_text();
        let b = lines[1].plain_text();
        assert_eq!(a.find(" | "), b.find(" | "));
        // 4 deletes + 4 inserts on the long path; 1 and 1 on x.
        assert_eq!(true, b.contains(" | 8 "));
        assert_eq!(true, a.contains(" | 2 "));
    }

    #[test]
    fn test_file_list_lines_appends_untracked() {
        let input = b"\
diff --git a/foo b/foo
--- a/foo
+++ b/foo
@@ -1 +1 @@
-a
+b
";
        let output = parse_diff(input);
        let files = output.files();
        let untracked = vec![String::from("notes.txt"), String::from("tmp/scratch")];
        let lines = file_list_lines(
            &files,
            &untracked,
            2,
            TerminalBg::Dark,
            Width(48),
            &CommitPreamble::empty(),
        );
        assert_eq!(3, lines.len());
        let stat = lines[0].plain_text();
        let first_u = lines[1].plain_text();
        let second_u = lines[2].plain_text();
        assert_eq!(true, stat.starts_with("  foo"));
        assert_eq!(true, stat.contains(" | "));
        assert_eq!(true, first_u.starts_with("  notes.txt"));
        assert_eq!(true, first_u.contains(" | untracked"));
        assert_eq!(true, second_u.starts_with("> tmp/scratch"));
        assert_eq!(true, second_u.contains(" | untracked"));
        // Pipe column matches the stat row.
        assert_eq!(stat.find(" | "), first_u.find(" | "));
        assert_eq!(stat.find(" | "), second_u.find(" | "));
        assert_eq!(
            true,
            lines[2]
                .spans
                .iter()
                .all(|s| s.style.bg == Some(TerminalColor::Ansi256(8)))
        );
        assert_eq!(true, lines[1].spans.iter().all(|s| s.style.bg.is_none()));
    }

    #[test]
    fn test_file_list_lines_are_stable() {
        // The stat page skips a repaint when a refresh rebuilds equal
        // lines. That equality is what keeps a text selection alive.
        let input = b"\
diff --git a/foo b/foo
--- a/foo
+++ b/foo
@@ -1 +1,2 @@
-old
+new
+extra
";
        let output = parse_diff(input);
        let files = output.files();
        let untracked = vec![String::from("notes.txt")];
        let a = file_list_lines(
            &files,
            &untracked,
            1,
            TerminalBg::Dark,
            Width(40),
            &CommitPreamble::empty(),
        );
        let b = file_list_lines(
            &files,
            &untracked,
            1,
            TerminalBg::Dark,
            Width(40),
            &CommitPreamble::empty(),
        );
        assert_eq!(a, b);
    }

    #[test]
    fn test_file_list_lines_untracked_only() {
        let lines = file_list_lines(
            &[],
            &[String::from("a.txt"), String::from("dir/b.txt")],
            0,
            TerminalBg::Dark,
            Width(40),
            &CommitPreamble::empty(),
        );
        assert_eq!(2, lines.len());
        assert_eq!(true, lines[0].plain_text().starts_with("> a.txt"));
        assert_eq!(true, lines[0].plain_text().contains(" | untracked"));
        assert_eq!(true, lines[1].plain_text().starts_with("  dir/b.txt"));
        assert_eq!(true, lines[1].plain_text().contains(" | untracked"));
        assert_eq!(
            lines[0].plain_text().find(" | "),
            lines[1].plain_text().find(" | ")
        );
        let empty = file_list_lines(
            &[],
            &[],
            0,
            TerminalBg::Dark,
            Width(40),
            &CommitPreamble::empty(),
        );
        assert_eq!(1, empty.len());
        assert_eq!("(no files)", empty[0].plain_text());
    }

    #[test]
    fn test_file_list_stat_caps_reserved_bar_for_long_paths() {
        let path = "a/".repeat(42) + "file.rs"; // 91 cols
        let file = synthetic_insert_file(&path, 64);
        let lines = file_list_lines(
            &[&file],
            &[],
            0,
            TerminalBg::Dark,
            Width(95),
            &CommitPreamble::empty(),
        );
        let text = lines[0].plain_text();
        let pipe = text.find(" | ").unwrap();
        // fixed = 2 (cursor) + 3 (" | ") + 3 ("64 ") = 8, remain = 87.
        // Bar reserves 10 cols, leaving 77 cols for the path.
        assert_eq!(77, pipe - 2);
        assert_eq!(" | 64 ++++++++++", &text[pipe..]);
        assert_eq!(95, text.len());
    }

    #[test]
    fn test_file_list_stat_small_change_reserves_only_max_change() {
        let path = "a/".repeat(39) + "file.rs"; // 85 cols
        let file = synthetic_insert_file(&path, 3);
        let lines = file_list_lines(
            &[&file],
            &[],
            0,
            TerminalBg::Dark,
            Width(95),
            &CommitPreamble::empty(),
        );
        let text = lines[0].plain_text();
        let pipe = text.find(" | ").unwrap();
        // fixed = 2 + 3 + 2 ("3 ") = 7, remain = 88.
        // min_graph = 3, and 85 + 3 <= 88, so the full path fits untruncated.
        assert_eq!(path, &text[2..pipe]);
        assert_eq!(" | 3 +++", &text[pipe..]);
    }

    #[test]
    fn test_file_list_stat_short_path_expands_bar() {
        let file = synthetic_insert_file("a.rs", 30);
        let lines = file_list_lines(
            &[&file],
            &[],
            0,
            TerminalBg::Dark,
            Width(60),
            &CommitPreamble::empty(),
        );
        let text = lines[0].plain_text();
        let pipe = text.find(" | ").unwrap();
        assert_eq!("a.rs", &text[2..pipe]);
        let bar = "+".repeat(30);
        assert_eq!(true, text[pipe..].starts_with(&format!(" | 30 {bar}")));
    }

    #[test]
    fn test_file_list_stat_narrow_width_does_not_overflow() {
        let path = "very/long/nested/directory/path/file.rs";
        let file = synthetic_insert_file(path, 50);
        for cols in 0u32..=25 {
            let lines = file_list_lines(
                &[&file],
                &[],
                0,
                TerminalBg::Dark,
                Width(cols),
                &CommitPreamble::empty(),
            );
            assert_eq!(1, lines.len());
            if cols >= 8 {
                assert_eq!(true, lines[0].width().0 <= cols);
            }
        }
    }

    #[test]
    fn test_file_list_lines_prepends_commit_description() {
        let input = b"\
diff --git a/foo b/foo
--- a/foo
+++ b/foo
@@ -1 +1 @@
-a
+b
";
        let output = parse_diff(input);
        let files = output.files();
        let preamble = owned_lines(&[
            "commit:      c4f82db4495f",
            "user:        T <t@e>",
            "date:        Tue Nov 17 20:17:16 2026 +0000",
            "description:",
            "subject line",
            "body paragraph",
        ]);
        let commit = CommitPreamble::from_preamble(&preamble);
        assert_eq!(
            owned_lines(&[
                "commit:      c4f82db4495f",
                "user:        T <t@e>",
                "date:        Tue Nov 17 20:17:16 2026 +0000",
            ]),
            commit.header
        );
        let lines = file_list_lines(&files, &[], 0, TerminalBg::Dark, Width(40), &commit);
        assert_eq!(commit.row_count() + 1, lines.len());
        assert_eq!("commit:      c4f82db4495f", lines[0].plain_text());
        assert_eq!("user:        T <t@e>", lines[1].plain_text());
        assert_eq!(
            "date:        Tue Nov 17 20:17:16 2026 +0000",
            lines[2].plain_text()
        );
        assert_eq!("", lines[3].plain_text());
        assert_eq!("subject line", lines[4].plain_text());
        assert_eq!("body paragraph", lines[5].plain_text());
        assert_eq!("", lines[6].plain_text());
        assert_eq!(true, lines[7].plain_text().starts_with("> foo"));
    }
}
