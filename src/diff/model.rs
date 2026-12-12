/// One file in a diff. `old` / `new` are `None` when that side is
/// `/dev/null` (a new or deleted file).
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct FileDiff {
    pub(crate) old: Option<String>,
    pub(crate) new: Option<String>,
    pub(crate) binary: bool,
    pub(crate) hunks: Vec<Hunk>,
}

/// A single `@@` hunk.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Hunk {
    pub(crate) old_start: u32,
    pub(crate) old_len: u32,
    pub(crate) new_start: u32,
    pub(crate) new_len: u32,
    /// Text after the closing `@@`, usually a function name. Empty if absent.
    pub(crate) section: String,
    pub(crate) lines: Vec<HunkLine>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct HunkLine {
    pub(crate) kind: HunkLineKind,
    /// Line text without the diff prefix (` `, `-`, `+`). For
    /// [`HunkLineKind::Note`] this is the full plain line.
    pub(crate) text: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HunkLineKind {
    Context,
    Delete,
    Insert,
    /// Not a context/delete/insert line (`\ No newline at end of file`,
    /// or a combined-diff body line).
    Note,
}

/// Command output as structured file diffs plus any non-diff lines,
/// in the order they appeared.
///
/// `untracked` is filled in by the capture loop (not by `parse_diff`):
/// working-copy paths that are not tracked and not ignored.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DiffOutput {
    segments: Vec<Segment>,
    untracked: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Segment {
    /// A non-diff line, still carrying any original ANSI so it can be
    /// drawn as the command printed it.
    Text(String),
    File(FileDiff),
}

impl DiffOutput {
    pub(crate) fn from_segments(segments: Vec<Segment>) -> DiffOutput {
        DiffOutput {
            segments,
            untracked: Vec::new(),
        }
    }

    /// A message that is not a diff (capture error, etc.).
    pub(crate) fn message(text: &str) -> DiffOutput {
        let mut segments = Vec::new();
        for line in text.lines() {
            segments.push(Segment::Text(line.to_owned()));
        }
        DiffOutput::from_segments(segments)
    }

    pub(crate) fn segments(&self) -> &[Segment] {
        &self.segments
    }

    pub(crate) fn set_untracked(&mut self, untracked: Vec<String>) {
        self.untracked = untracked;
    }

    pub(crate) fn untracked(&self) -> &[String] {
        &self.untracked
    }

    /// Rows on the diff-stat page: changed files, then untracked paths.
    pub(crate) fn stat_row_count(&self) -> usize {
        self.files().len().saturating_add(self.untracked.len())
    }

    /// Non-diff lines before the first file (the `git show` / `sl show`
    /// header when viewing one commit).
    pub(crate) fn preamble_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for segment in &self.segments {
            match segment {
                Segment::Text(line) => lines.push(line.clone()),
                Segment::File(_) => break,
            }
        }
        lines
    }

    pub(crate) fn files(&self) -> Vec<&FileDiff> {
        let mut files = Vec::new();
        for segment in &self.segments {
            if let Segment::File(file) = segment {
                files.push(file);
            }
        }
        files
    }
}

pub(crate) fn file_header_text(file: &FileDiff) -> String {
    match (&file.old, &file.new) {
        (Some(old), Some(new)) if old == new => old.clone(),
        (Some(old), Some(new)) => format!("{old} -> {new}"),
        (None, Some(new)) => format!("{new} (new)"),
        (Some(old), None) => format!("{old} (deleted)"),
        (None, None) => String::from("(unknown)"),
    }
}
