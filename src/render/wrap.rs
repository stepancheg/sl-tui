use std::cmp;

use crate::render::anchor::LinePos;
use crate::render::wrapped_row::WrappedRow;
use crate::search::find::match_ranges;
use crate::term::bg::TerminalBg;
use crate::term::color::TerminalColor;
use crate::term::fullscreen::frame::FrameRow;
use crate::term::fullscreen::wrapped_lines::WrappedLines;
use crate::term::line::Line;
use crate::term::span::Span;
use crate::term::width::Width;
use crate::theme::search_highlight;

/// Active search highlight. `current` is the selected match's line and byte offset.
pub(crate) struct Highlight {
    pub(crate) regex: regex::Regex,
    pub(crate) current: Option<(usize, usize)>,
}

pub(crate) fn line_byte_len(line: &Line) -> usize {
    let mut n = 0;
    for span in &line.spans {
        n += span.content.as_ref().len();
    }
    n
}

pub(crate) fn wrapped_row_of_pos(lines: &WrappedLines, pos: LinePos) -> WrappedRow {
    if lines.is_empty() {
        return WrappedRow(0);
    }
    let line_idx = cmp::min(pos.line, lines.len() - 1);
    let base = WrappedRow::try_from(lines.visual_row_of_line(line_idx)).unwrap_or(WrappedRow::MAX);
    let offset = visual_row_offset_for_byte(&lines.lines()[line_idx], lines.width(), pos.offset);
    base.saturating_add(offset)
}

pub(crate) fn pos_of_wrapped_row(lines: &WrappedLines, row: WrappedRow) -> LinePos {
    let total = lines.total();
    if lines.is_empty() || total == 0 {
        return LinePos::default();
    }
    let last = WrappedRow::try_from(total - 1).unwrap_or(WrappedRow::MAX);
    let row = cmp::min(row, last);
    let line = lines.line_at_row(row.as_usize());
    let base = WrappedRow::try_from(lines.visual_row_of_line(line)).unwrap_or(WrappedRow::MAX);
    let within = row.saturating_sub(base);
    let offset = byte_offset_at_wrap_row(&lines.lines()[line], lines.width(), within);
    LinePos { line, offset }
}

/// Byte offset of the first character placed on wrap-row `target` of `line`.
fn byte_offset_at_wrap_row(line: &Line, terminal_width: Width, target: WrappedRow) -> usize {
    if terminal_width == 0 || target == WrappedRow(0) {
        return 0;
    }
    let mut col = Width(0);
    let mut row = WrappedRow(0);
    let mut byte_off = 0usize;
    for span in &line.spans {
        for ch in span.content.as_ref().chars() {
            let text = ch.as_str().as_str();
            let w = ch.width();
            if w > terminal_width {
                byte_off += text.len();
                continue;
            }
            if col + w > terminal_width {
                row = row.saturating_add(WrappedRow(1));
                col = Width(0);
                if row == target {
                    return byte_off;
                }
            }
            col += w;
            byte_off += text.len();
        }
    }
    byte_off
}

/// Build the wrapped rows in the half-open range `start..end`.
///
/// `start` and `end` are [`WrappedRow`] indices: positions in the
/// sequence of rows after width-wrapping, not indices into `lines`.
/// Lines entirely outside that range are counted, not built.
/// A line that crosses an edge is built and then trimmed.
pub(crate) fn visual_rows_in_range(
    lines: &WrappedLines,
    highlight: Option<&Highlight>,
    fill_eol: Option<(usize, usize, TerminalColor)>,
    terminal_bg: TerminalBg,
    start: WrappedRow,
    end: WrappedRow,
) -> Vec<FrameRow> {
    let mut rows = Vec::new();
    let terminal_width = lines.width();
    if terminal_width == 0 || start >= end || start.as_usize() >= lines.total() {
        return rows;
    }
    let first_line = lines.line_at_row(start.as_usize());
    for line_idx in first_line..lines.len() {
        let acc =
            WrappedRow::try_from(lines.visual_row_of_line(line_idx)).unwrap_or(WrappedRow::MAX);
        if acc >= end {
            break;
        }
        let line_end =
            WrappedRow::try_from(lines.visual_row_of_line(line_idx + 1)).unwrap_or(WrappedRow::MAX);
        // Rows of this line before `start`, and how many of its rows
        // fall in `start..end`.
        let skip = start.saturating_sub(acc);
        let keep = cmp::min(line_end, end).saturating_sub(cmp::max(acc, start));
        let row_fill_eol = match fill_eol {
            Some((first, last, color)) if line_idx >= first && line_idx <= last => Some(color),
            _ => None,
        };
        let built = line_visual_rows(
            &lines.lines()[line_idx],
            terminal_width,
            highlight,
            line_idx,
            row_fill_eol,
            terminal_bg,
        );
        for part in built
            .into_iter()
            .skip(skip.as_usize())
            .take(keep.as_usize())
        {
            rows.push(part);
        }
        if line_end >= end {
            break;
        }
    }
    if let Some(last) = rows.last_mut() {
        last.wraps_to_next = false;
    }
    rows
}

pub(crate) fn visual_row_offset_for_byte(
    line: &Line,
    terminal_width: Width,
    byte_start: usize,
) -> WrappedRow {
    if terminal_width == 0 {
        return WrappedRow(0);
    }
    let mut col = Width(0);
    let mut row = WrappedRow(0);
    let mut byte_off = 0usize;
    for span in &line.spans {
        for ch in span.content.as_ref().chars() {
            let text = ch.as_str().as_str();
            let w = ch.width();
            if byte_off >= byte_start {
                // The char at byte_start may itself open the next wrap row.
                if w <= terminal_width && col + w > terminal_width {
                    row = row.saturating_add(WrappedRow(1));
                }
                return row;
            }
            byte_off += text.len();
            if w > terminal_width {
                continue;
            }
            if col + w > terminal_width {
                row = row.saturating_add(WrappedRow(1));
                col = Width(0);
            }
            col += w;
        }
    }
    row
}

fn line_visual_rows(
    line: &Line,
    terminal_width: Width,
    highlight: Option<&Highlight>,
    line_idx: usize,
    fill_eol: Option<TerminalColor>,
    terminal_bg: TerminalBg,
) -> Vec<FrameRow> {
    let mut rows = Vec::new();
    if terminal_width == 0 {
        return rows;
    }
    let ranges = match highlight {
        Some(highlight) => match_ranges(line, &highlight.regex),
        None => Vec::new(),
    };
    let current_byte = match highlight {
        Some(highlight) => match highlight.current {
            Some((cur_line, byte)) if cur_line == line_idx => Some(byte),
            _ => None,
        },
        None => None,
    };
    let mut current = Line::new();
    let mut col = Width(0);
    let mut byte_off = 0usize;
    for span in &line.spans {
        let plain_style = span.style;
        let highlight_style = search_highlight(span.style, terminal_bg, false);
        let current_style = search_highlight(span.style, terminal_bg, true);
        let span_link = span.link.clone();
        for ch in span.content.as_ref().chars() {
            let ch_str = ch.as_str();
            let ch_end = byte_off + ch_str.as_str().len();
            let in_match = ranges
                .iter()
                .find(|&&(start, end)| byte_off < end && ch_end > start);
            let style = match in_match {
                Some(&(start, _)) if current_byte == Some(start) => current_style,
                Some(_) => highlight_style,
                None => plain_style,
            };
            byte_off = ch_end;
            let w = ch_str.width();
            if w > terminal_width {
                continue;
            }
            if col + w > terminal_width {
                rows.push(FrameRow {
                    line: current,
                    wraps_to_next: col == terminal_width,
                    fill_eol,
                });
                current = Line::new();
                col = Width(0);
            }
            current.push(Span {
                style,
                content: ch_str.to_owned(),
                link: span_link.clone(),
            });
            col += w;
        }
    }
    if !current.spans.is_empty() || rows.is_empty() {
        rows.push(FrameRow {
            line: current,
            wraps_to_next: false,
            fill_eol,
        });
    }
    rows
}

#[cfg(test)]
mod tests {
    use std::cmp;

    use crate::render::wrap::line_visual_rows;
    use crate::render::wrap::visual_rows_in_range;
    use crate::render::wrapped_row::WrappedRow;
    use crate::term::bg::TerminalBg;
    use crate::term::fullscreen::wrapped_lines::WrappedLines;
    use crate::term::fullscreen::wrapped_lines::line_visual_row_count;
    use crate::term::parse::parse_command_output;
    use crate::term::width::Width;

    #[test]
    fn test_visual_row_count_matches_built_rows() {
        // Width 1 drops every double-width glyph; the line still takes a row.
        let inputs: [&[u8]; 8] = [
            b"",
            b"\n",
            b"a",
            b"abcdef\ngh\n",
            b"\n\n\n",
            b"\x1b[31mhello world\x1b[0m\n",
            "宽宽宽\n".as_bytes(),
            b"0123456789abcdefghij\n",
        ];
        for input in inputs {
            let lines = parse_command_output(input);
            for width in [0_u32, 1, 2, 3, 5, 8, 10, 80] {
                let terminal_width = Width(width);
                let mut built_total = 0usize;
                for (line_idx, line) in lines.iter().enumerate() {
                    let built = line_visual_rows(
                        line,
                        terminal_width,
                        None,
                        line_idx,
                        None,
                        TerminalBg::Dark,
                    )
                    .len();
                    assert_eq!(built, line_visual_row_count(line, terminal_width));
                    built_total = built_total.saturating_add(built);
                }
                let counted = WrappedLines::new(lines.clone(), terminal_width);
                assert_eq!(built_total, counted.total());
                // A window that starts and ends mid-buffer, including a
                // window that splits a wrapped line, matches a full build.
                let total = built_total;
                if total == 0 {
                    continue;
                }
                let mut full = Vec::new();
                for (line_idx, line) in lines.iter().enumerate() {
                    for part in line_visual_rows(
                        line,
                        terminal_width,
                        None,
                        line_idx,
                        None,
                        TerminalBg::Dark,
                    ) {
                        full.push(part);
                    }
                }
                let start = total / 3;
                let end = cmp::min(total, start.saturating_add(cmp::max(1, total / 2)));
                let sliced = visual_rows_in_range(
                    &counted,
                    None,
                    None,
                    TerminalBg::Dark,
                    WrappedRow::try_from(start).unwrap(),
                    WrappedRow::try_from(end).unwrap(),
                );
                assert_eq!(end - start, sliced.len());
                for (i, (got, expected)) in sliced.iter().zip(full[start..end].iter()).enumerate() {
                    assert_eq!(expected.width(), got.width());
                    let expected_wraps = i + 1 < sliced.len() && expected.wraps_to_next;
                    assert_eq!(expected_wraps, got.wraps_to_next);
                    assert_eq!(expected.line, got.line);
                }
            }
        }
    }
}
