use crate::diff::model::DiffOutput;
use crate::diff::model::FileDiff;
use crate::diff::model::Hunk;
use crate::diff::model::HunkLineKind;
use crate::diff::model::Segment;
use crate::diff::model::file_header_text;
use crate::terminal::line::Line;
use crate::terminal::parse::parse_command_output;
use crate::terminal::style::Style;
use crate::terminal::width::Width;
use crate::theme::diff_delete_style;
use crate::theme::diff_file_header_style;
use crate::theme::diff_hunk_header_style;
use crate::theme::diff_insert_style;
use crate::theme::diff_note_style;

/// Line range of a file header in the projected view. `start..end` are
/// indices into the view's lines. Derived from [`FileDiff`], not from
/// scanning styled rows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FileHeaderSpan {
    pub(crate) start: usize,
    pub(crate) end: usize,
}

/// Identity of a diff file, used to restore the viewport across refreshes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct FileKey {
    pub(crate) old: Option<String>,
    pub(crate) new: Option<String>,
}

impl FileKey {
    pub(crate) fn of(file: &FileDiff) -> FileKey {
        FileKey {
            old: file.old.clone(),
            new: file.new.clone(),
        }
    }
}

/// Display lines built from a [`DiffOutput`], plus the header span of
/// each file in those lines.
pub(crate) struct DiffView {
    pub(crate) lines: Vec<Line>,
    pub(crate) headers: Vec<FileHeaderSpan>,
    /// Parallel to `headers`.
    pub(crate) keys: Vec<FileKey>,
}

impl DiffView {
    /// Project a snapshot to styled lines. Diff content is drawn from
    /// the [`FileDiff`] fields; non-diff text is drawn from its original
    /// bytes.
    pub(crate) fn from_output(output: &DiffOutput) -> DiffView {
        let mut lines = Vec::new();
        let mut headers = Vec::new();
        let mut keys = Vec::new();
        let segments = output.segments();
        let mut i = 0;
        while i < segments.len() {
            match &segments[i] {
                Segment::Text(_) => {
                    // Parse a run of non-diff lines as one stream so SGR
                    // state carries across lines, as the command emitted it.
                    let mut raw = String::new();
                    while i < segments.len() {
                        match &segments[i] {
                            Segment::Text(line) => {
                                raw.push_str(line);
                                raw.push('\n');
                                i += 1;
                            }
                            Segment::File(_) => break,
                        }
                    }
                    lines.extend(parse_command_output(raw.as_bytes()));
                }
                Segment::File(file) => {
                    let start = lines.len();
                    lines.push(Line::from_styled(
                        &file_header_text(file),
                        diff_file_header_style(),
                    ));
                    let end = lines.len();
                    headers.push(FileHeaderSpan { start, end });
                    keys.push(FileKey::of(file));
                    push_file_body(file, &mut lines);
                    i += 1;
                }
            }
        }
        if lines.is_empty() {
            // A clean empty diff would otherwise be a blank screen.
            lines.push(Line::from_styled("(no changes)", diff_note_style()));
        }
        DiffView {
            lines,
            headers,
            keys,
        }
    }
}

/// Index of the header span whose file section contains `line`.
///
/// A section runs from `headers[i].start` to `headers[i + 1].start`
/// (or the end of the view). Returns `None` when `line` is before the
/// first header.
pub(crate) fn file_header_index(headers: &[FileHeaderSpan], line: usize) -> Option<usize> {
    let i = headers.partition_point(|header| header.start <= line);
    if i == 0 {
        return None;
    }
    Some(i - 1)
}

fn push_file_body(file: &FileDiff, lines: &mut Vec<Line>) {
    if file.binary {
        lines.push(Line::from_styled("Binary files differ", diff_note_style()));
    }
    for hunk in &file.hunks {
        if hunk.old_len == 0
            && hunk.new_len == 0
            && hunk.section.is_empty()
            && hunk_is_notes_only(hunk)
        {
            for line in &hunk.lines {
                lines.push(Line::from_styled(
                    &expand_tabs(&line.text),
                    diff_note_style(),
                ));
            }
            continue;
        }
        lines.push(Line::from_styled(
            &expand_tabs(&hunk_header_text(hunk)),
            diff_hunk_header_style(),
        ));
        for line in &hunk.lines {
            let (text, style) = match line.kind {
                HunkLineKind::Context => (
                    expand_tabs(&format!(" {text}", text = line.text)),
                    Style::plain(),
                ),
                HunkLineKind::Delete => (
                    expand_tabs(&format!("-{text}", text = line.text)),
                    diff_delete_style(),
                ),
                HunkLineKind::Insert => (
                    expand_tabs(&format!("+{text}", text = line.text)),
                    diff_insert_style(),
                ),
                HunkLineKind::Note => (expand_tabs(&line.text), diff_note_style()),
            };
            lines.push(Line::from_styled(&text, style));
        }
    }
}

fn hunk_is_notes_only(hunk: &Hunk) -> bool {
    !hunk.lines.is_empty()
        && hunk
            .lines
            .iter()
            .all(|line| line.kind == HunkLineKind::Note)
}

fn hunk_header_text(hunk: &Hunk) -> String {
    let mut s = String::from("@@ -");
    s.push_str(&hunk.old_start.to_string());
    if hunk.old_len != 1 {
        s.push(',');
        s.push_str(&hunk.old_len.to_string());
    }
    s.push_str(" +");
    s.push_str(&hunk.new_start.to_string());
    if hunk.new_len != 1 {
        s.push(',');
        s.push_str(&hunk.new_len.to_string());
    }
    s.push_str(" @@");
    if !hunk.section.is_empty() {
        s.push(' ');
        s.push_str(&hunk.section);
    }
    s
}

fn expand_tabs(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut col = 0u32;
    for c in s.chars() {
        if c == '\t' {
            let spaces = 8 - (col % 8);
            for _ in 0..spaces {
                out.push(' ');
            }
            col = col.saturating_add(spaces);
            continue;
        }
        out.push(c);
        col = col.saturating_add(Width::of_char(c).0);
    }
    out
}

#[cfg(test)]
mod tests {
    use crate::diff::parse::parse_diff;
    use crate::diff::view::DiffView;
    use crate::diff::view::FileHeaderSpan;
    use crate::diff::view::file_header_index;

    #[test]
    fn test_view_header_is_path_and_hunk_is_prefixed() {
        let input = b"\
diff --git a/src/foo.rs b/src/foo.rs
--- a/src/foo.rs
+++ b/src/foo.rs
@@ -1,2 +1,2 @@
-old
+new
";
        let view = DiffView::from_output(&parse_diff(input));
        let text: Vec<String> = view.lines.iter().map(|l| l.plain_text()).collect();
        assert_eq!(
            vec![
                String::from("src/foo.rs"),
                String::from("@@ -1,2 +1,2 @@"),
                String::from("-old"),
                String::from("+new"),
            ],
            text
        );
        assert_eq!(vec![FileHeaderSpan { start: 0, end: 1 }], view.headers);
    }

    #[test]
    fn test_view_new_and_rename_headers() {
        let input = b"\
diff --git a/foo b/foo
new file mode 100644
--- /dev/null
+++ b/foo
@@ -0,0 +1 @@
+x
diff --git a/old b/new
similarity index 100%
rename from old
rename to new
";
        let view = DiffView::from_output(&parse_diff(input));
        assert_eq!("foo (new)", view.lines[0].plain_text());
        assert_eq!("old -> new", view.lines[3].plain_text());
    }

    #[test]
    fn test_header_index_selects_section() {
        let headers = vec![
            FileHeaderSpan { start: 2, end: 3 },
            FileHeaderSpan { start: 10, end: 11 },
        ];
        assert_eq!(None, file_header_index(&headers, 0));
        assert_eq!(None, file_header_index(&headers, 1));
        assert_eq!(Some(0), file_header_index(&headers, 2));
        assert_eq!(Some(0), file_header_index(&headers, 9));
        assert_eq!(Some(1), file_header_index(&headers, 10));
        assert_eq!(Some(1), file_header_index(&headers, 40));
    }
}
