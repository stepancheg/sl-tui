use std::cmp;

use crate::render::cursor::FrameCursor;
use crate::render::frame::Frame;
use crate::render::frame::FrameRow;
use crate::terminal::bg::TerminalBg;
use crate::terminal::size::Size;
use crate::terminal::span::Span;
use crate::terminal::style::Style;
use crate::terminal::terminal_str::string::TerminalString;
use crate::terminal::width::Width;
use crate::theme::row_highlight;

/// Caller-supplied content for the bottom bar. The pager fills in the
/// viewport ruler (`Top` / `Bot` / `NN%`) on the right.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct StatusBar<'a> {
    pub(crate) left: &'a str,
    /// When `Some`, shows the terminal cursor at this column in `left`.
    pub(crate) caret: Option<u32>,
    pub(crate) mode: &'a str,
    pub(crate) note: &'a str,
}

impl StatusBar<'static> {
    pub(crate) const EMPTY: StatusBar<'static> = StatusBar {
        left: "",
        caret: None,
        mode: "",
        note: "",
    };
}

/// Assemble a complete [`Frame`] from body rows, an optional overlay anchored
/// directly above the bottom bar, and the bottom bar itself.
pub(crate) fn compose_screen(
    size: Size,
    terminal_bg: TerminalBg,
    mut body_rows: Vec<FrameRow>,
    overlay: &[FrameRow],
    bar: StatusBar<'_>,
    ruler: &str,
) -> Frame {
    let right = compose_status_right(bar.mode, bar.note, ruler, size.width);
    let right_cols = cmp::min(display_width(&right).0, size.width.0);
    // Keep one column between the left label and the right-hand cluster.
    let label_cols = if right_cols == 0 {
        size.width.0
    } else {
        size.width.0.saturating_sub(right_cols).saturating_sub(1)
    };
    let show_cursor = bar.caret.is_some();
    let (label, caret) = if bar.left.is_empty() && !show_cursor {
        (String::new(), 0)
    } else {
        let caret = bar.caret.unwrap_or_else(|| display_width(bar.left).0);
        fit_label_to_caret(bar.left, Width(label_cols), caret)
    };

    let mut rows = Vec::new();
    if size.height.0 > 0 {
        let body_height = usize::try_from(size.height.0.saturating_sub(1)).unwrap_or(0);
        body_rows.truncate(body_height);
        if let Some(last) = body_rows.last_mut() {
            last.wraps_to_next = false;
        }
        while body_rows.len() < body_height {
            body_rows.push(FrameRow::empty());
        }
        let overlay_count = cmp::min(overlay.len(), body_height);
        if overlay_count > 0 {
            let overlay_start = body_height - overlay_count;
            if overlay_start > 0 {
                body_rows[overlay_start - 1].wraps_to_next = false;
            }
            for (dst, src) in body_rows[overlay_start..body_height]
                .iter_mut()
                .zip(overlay.iter().take(overlay_count))
            {
                *dst = src.clone();
            }
        }
        rows = body_rows;
        rows.push(bottom_bar_row(terminal_bg, size.width, &label, &right));
    }
    let cursor = frame_cursor_at(size, caret, show_cursor);
    Frame { size, rows, cursor }
}

/// `mode` and `note` sit just left of `ruler` when they fit in `width`.
/// Parts are separated by spaces. If the full cluster is too wide, the
/// note is omitted first, then the mode.
fn compose_status_right(mode: &str, note: &str, ruler: &str, width: Width) -> String {
    let ruler_cols = display_width(ruler).0;
    if ruler_cols >= width.0 {
        return take_prefix_cols(ruler, width);
    }
    let both = join_status_parts(mode, note, ruler);
    if display_width(&both).0 <= width.0 {
        return both;
    }
    if !mode.is_empty() {
        let mode_ruler = join_status_parts(mode, "", ruler);
        if display_width(&mode_ruler).0 <= width.0 {
            return mode_ruler;
        }
    }
    if !note.is_empty() {
        let note_ruler = join_status_parts("", note, ruler);
        if display_width(&note_ruler).0 <= width.0 {
            return note_ruler;
        }
    }
    ruler.to_owned()
}

fn join_status_parts(mode: &str, note: &str, ruler: &str) -> String {
    let mut s = String::new();
    if !mode.is_empty() {
        s.push_str(mode);
    }
    if !note.is_empty() {
        if !s.is_empty() {
            s.push(' ');
        }
        s.push_str(note);
    }
    if !ruler.is_empty() {
        if !s.is_empty() {
            // Two spaces between the mode and the ruler when they are
            // adjacent. The untracked note keeps a single space.
            if !mode.is_empty() {
                if note.is_empty() {
                    s.push_str("  ");
                } else {
                    s.push(' ');
                }
            } else {
                s.push(' ');
            }
        }
        s.push_str(ruler);
    }
    s
}

/// Bottom bar row: left-aligned status message or active prompt (`/` / `?` / `:`),
/// right-aligned status cluster (mode, untracked note, and ruler).
fn bottom_bar_row(terminal_bg: TerminalBg, width: Width, left: &str, right: &str) -> FrameRow {
    if width == 0 {
        return FrameRow::empty();
    }
    let mut text = String::new();
    let right_cols = cmp::min(display_width(right).0, width.0);
    let right = if display_width(right).0 > width.0 {
        take_prefix_cols(right, width)
    } else {
        right.to_owned()
    };
    let left_cols = display_width(left).0;
    let mut cols = Width(0);
    if left_cols + right_cols <= width.0 {
        text.push_str(left);
        cols += Width(left_cols);
    } else if right_cols < width.0 {
        let room = width.0 - right_cols - 1;
        let fitted = take_prefix_cols(left, Width(room));
        text.push_str(&fitted);
        cols += display_width(&fitted);
    }
    let pad_until = Width(width.0.saturating_sub(right_cols));
    while cols < pad_until {
        text.push(' ');
        cols += Width(1);
    }
    text.push_str(&right);
    let mut style = Style::default();
    style.bg = Some(row_highlight(terminal_bg));
    let mut spans = Vec::new();
    spans.push(Span {
        style,
        content: TerminalString::sanitize(text),
        link: None,
    });
    FrameRow {
        spans,
        wraps_to_next: false,
        fill_eol: false,
    }
}

fn frame_cursor_at(size: Size, caret: u32, show_cursor: bool) -> FrameCursor {
    if !show_cursor {
        return FrameCursor::Hidden;
    }
    if size.height.0 == 0 || size.width == 0 {
        return FrameCursor::Hidden;
    }
    let Ok(row) = u16::try_from(size.height.0 - 1) else {
        return FrameCursor::Hidden;
    };
    let col = if caret < size.width.0 {
        caret
    } else {
        size.width.0.saturating_sub(1)
    };
    let Ok(col) = u16::try_from(col) else {
        return FrameCursor::Hidden;
    };
    FrameCursor::At { col, row }
}

fn display_width(s: &str) -> Width {
    let mut cols = 0u32;
    for c in s.chars() {
        cols = cols.saturating_add(Width::of_char(c).0);
    }
    Width(cols)
}

fn take_prefix_cols(s: &str, width: Width) -> String {
    let mut out = String::new();
    let mut cols = Width(0);
    for c in s.chars() {
        let w = Width::of_char(c);
        if cols + w > width {
            break;
        }
        out.push(c);
        cols += w;
    }
    out
}

/// Visible slice of `label` that keeps the caret on screen, and the caret
/// column within that slice.
fn fit_label_to_caret(label: &str, width: Width, caret_cols: u32) -> (String, u32) {
    let total = display_width(label).0;
    if width == 0 {
        return (String::new(), 0);
    }
    if total <= width.0 {
        return (label.to_owned(), cmp::min(caret_cols, total));
    }
    let caret = cmp::min(caret_cols, total);
    // Keep the caret inside a `width`-column window. Prefer showing the
    // text before the caret (caret near the right edge).
    let mut start = caret.saturating_sub(width.0.saturating_sub(1));
    if start + width.0 > total {
        start = total - width.0;
    }
    let visible = slice_cols(label, start, width.0);
    (visible, caret - start)
}

fn slice_cols(s: &str, skip_cols: u32, max_cols: u32) -> String {
    let mut out = String::new();
    let mut skipped = 0u32;
    let mut taken = 0u32;
    for c in s.chars() {
        let w = Width::of_char(c).0;
        if skipped < skip_cols {
            // Drop whole characters until we have skipped enough columns.
            // A double-width char that would overshoot the skip is dropped too
            // so the window stays on a character boundary.
            skipped = skipped.saturating_add(w);
            continue;
        }
        if taken + w > max_cols {
            break;
        }
        out.push(c);
        taken += w;
    }
    out
}
