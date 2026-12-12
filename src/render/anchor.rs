use std::cmp;

use crate::diff::view::FileHeaderSpan;
use crate::diff::view::FileKey;
use crate::diff::view::file_header_index;
use crate::terminal::line::Line;

/// Place in the original `\n`-separated lines, before wrapping.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LinePos {
    /// Index of the original `\n`-separated line.
    pub(crate) line: usize,
    /// Byte offset into that line. The viewport starts on the wrapped
    /// row that contains this byte, so a width change keeps the same
    /// text at the top.
    pub(crate) offset: usize,
}

/// Stable viewport location across diff refreshes.
///
/// A flat line index moves when a file above is inserted or removed.
/// This anchor names the file and the offset inside it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ScrollAnchor {
    /// Plain buffer with no file headers (help text, a message).
    Line {
        line: usize,
        offset: usize,
        text: String,
    },
    /// Text before the first file header.
    Preamble {
        line: usize,
        offset: usize,
        text: String,
    },
    File {
        key: FileKey,
        /// Index of the file when the anchor was taken. Used when that
        /// file has disappeared, so we stay in the same slot.
        index: usize,
        /// Projected lines from this file's header line. 0 is the header.
        line_offset: usize,
        offset: usize,
        text: String,
    },
}

impl ScrollAnchor {
    /// Describe `pos` in file + offset terms against a buffer.
    pub(crate) fn at(
        lines: &[Line],
        file_headers: &[FileHeaderSpan],
        file_keys: &[FileKey],
        pos: LinePos,
    ) -> ScrollAnchor {
        let text = line_text(lines, pos.line);
        if file_headers.is_empty() || file_keys.len() != file_headers.len() {
            return ScrollAnchor::Line {
                line: pos.line,
                offset: pos.offset,
                text,
            };
        }
        match file_header_index(file_headers, pos.line) {
            None => ScrollAnchor::Preamble {
                line: pos.line,
                offset: pos.offset,
                text,
            },
            Some(index) => {
                let start = file_headers[index].start;
                ScrollAnchor::File {
                    key: file_keys[index].clone(),
                    index,
                    line_offset: pos.line.saturating_sub(start),
                    offset: pos.offset,
                    text,
                }
            }
        }
    }

    /// Map this anchor onto a buffer.
    pub(crate) fn resolve(
        &self,
        lines: &[Line],
        file_headers: &[FileHeaderSpan],
        file_keys: &[FileKey],
    ) -> LinePos {
        match self {
            ScrollAnchor::Line { line, offset, text } => {
                let line = line_near(lines, *line, text);
                LinePos {
                    line,
                    offset: *offset,
                }
            }
            ScrollAnchor::Preamble { line, offset, text } => {
                let limit = file_headers.first().map(|h| h.start).unwrap_or(lines.len());
                let line = if limit == 0 {
                    0
                } else {
                    let hint = cmp::min(*line, limit - 1);
                    line_near_in(lines, hint, 0, limit, text)
                };
                LinePos {
                    line,
                    offset: *offset,
                }
            }
            ScrollAnchor::File {
                key,
                index,
                line_offset,
                offset,
                text,
            } => {
                let Some((file_index, key_matched)) = find_file(file_keys, key, *index) else {
                    return LinePos { line: 0, offset: 0 };
                };
                let (start, end) = file_section(file_headers, lines.len(), file_index);
                if start >= end {
                    return LinePos {
                        line: cmp::min(start, lines.len().saturating_sub(1)),
                        offset: 0,
                    };
                }
                // The file we were in is gone: stay in that slot, at the
                // replacement file's header.
                if !key_matched {
                    return LinePos {
                        line: start,
                        offset: 0,
                    };
                }
                let hint = cmp::min(start.saturating_add(*line_offset), end - 1);
                let line = if text.is_empty() {
                    hint
                } else {
                    line_near_in(lines, hint, start, end, text)
                };
                LinePos {
                    line,
                    offset: *offset,
                }
            }
        }
    }
}

/// `(file index, true)` when `key` is still present. If the file
/// was deleted, `(slot, false)` where slot is the old index clamped
/// into the new file list.
fn find_file(file_keys: &[FileKey], key: &FileKey, index: usize) -> Option<(usize, bool)> {
    let mut found: Option<usize> = None;
    for (i, candidate) in file_keys.iter().enumerate() {
        if candidate != key {
            continue;
        }
        found = Some(match found {
            None => i,
            Some(prev) => {
                if i.abs_diff(index) < prev.abs_diff(index) {
                    i
                } else {
                    prev
                }
            }
        });
    }
    if let Some(i) = found {
        return Some((i, true));
    }
    if file_keys.is_empty() {
        None
    } else {
        Some((cmp::min(index, file_keys.len() - 1), false))
    }
}

/// Half-open projected-line range covered by file `index`, from its
/// header through the line before the next header (or EOF).
fn file_section(file_headers: &[FileHeaderSpan], lines_len: usize, index: usize) -> (usize, usize) {
    let Some(header) = file_headers.get(index) else {
        return (0, 0);
    };
    let end = file_headers
        .get(index + 1)
        .map(|h| h.start)
        .unwrap_or(lines_len);
    (header.start, end)
}

fn line_text(lines: &[Line], line: usize) -> String {
    match lines.get(line) {
        Some(line) => line.plain_text(),
        None => String::new(),
    }
}

fn line_near(lines: &[Line], hint: usize, text: &str) -> usize {
    let len = lines.len();
    if len == 0 {
        return 0;
    }
    let hint = cmp::min(hint, len - 1);
    if text.is_empty() {
        return hint;
    }
    line_near_in(lines, hint, 0, len, text)
}

fn line_near_in(lines: &[Line], hint: usize, start: usize, end: usize, text: &str) -> usize {
    if start >= end || lines.is_empty() {
        return cmp::min(start, lines.len().saturating_sub(1));
    }
    let hint = hint.clamp(start, end - 1);
    if line_text(lines, hint) == text {
        return hint;
    }
    let mut dist = 1usize;
    while dist < end - start {
        if hint >= start + dist && line_text(lines, hint - dist) == text {
            return hint - dist;
        }
        if hint + dist < end && line_text(lines, hint + dist) == text {
            return hint + dist;
        }
        dist += 1;
    }
    hint
}
