use std::cmp;

use crate::render::frame::FrameRow;
use crate::render::lines_with_wrapped_row_count::LinesWithWrappedRowCount;
use crate::render::renderer::LinePos;
use crate::render::wrapped_row::WrappedRow;
use crate::terminal::line::Line;
use crate::terminal::span::Span;
use crate::terminal::width::Width;
use crate::terminal_bg::TerminalBg;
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

pub(crate) fn wrapped_row_of_pos_at(
    lines: &[Line],
    width: Width,
    row_counts: &[WrappedRow],
    pos: LinePos,
) -> WrappedRow {
    if lines.is_empty() {
        return WrappedRow(0);
    }
    let line_idx = cmp::min(pos.line, lines.len() - 1);
    let base = visual_row_of_line(row_counts, line_idx);
    let offset = visual_row_offset_for_byte(&lines[line_idx], width, pos.offset);
    base.saturating_add(offset)
}

pub(crate) fn pos_of_wrapped_row_at(
    lines: &[Line],
    width: Width,
    row_counts: &[WrappedRow],
    total: usize,
    row: WrappedRow,
) -> LinePos {
    if lines.is_empty() {
        return LinePos::default();
    }
    if total == 0 {
        return LinePos::default();
    }
    let last = WrappedRow::try_from(total - 1).unwrap_or(WrappedRow::MAX);
    let row = cmp::min(row, last);
    let line = line_at_visual_row(row_counts, row);
    let base = visual_row_of_line(row_counts, line);
    let within = row.saturating_sub(base);
    let offset = byte_offset_at_wrap_row(&lines[line], width, within);
    LinePos { line, offset }
}

pub(crate) fn visual_row_of_line(row_counts: &[WrappedRow], line_idx: usize) -> WrappedRow {
    let mut acc = WrappedRow(0);
    let end = cmp::min(line_idx, row_counts.len());
    for &n in &row_counts[..end] {
        acc = acc.saturating_add(n);
    }
    acc
}

pub(crate) fn line_at_visual_row(row_counts: &[WrappedRow], visual_row: WrappedRow) -> usize {
    let mut acc = WrappedRow(0);
    for (i, &n) in row_counts.iter().enumerate() {
        // A blank line still occupies one visual row, so n is at least 1
        // unless the terminal width is 0 (every count is then 0).
        let n = cmp::max(n, WrappedRow(1));
        if visual_row < acc.saturating_add(n) {
            return i;
        }
        acc = acc.saturating_add(n);
    }
    row_counts.len().saturating_sub(1)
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
    lines: &LinesWithWrappedRowCount,
    highlight: Option<&Highlight>,
    terminal_bg: TerminalBg,
    start: WrappedRow,
    end: WrappedRow,
) -> Vec<FrameRow> {
    let mut rows = Vec::new();
    let terminal_width = lines.width();
    if terminal_width == 0 || start >= end {
        return rows;
    }
    let mut acc = WrappedRow(0);
    for (line_idx, line) in lines.lines().iter().enumerate() {
        let n = lines.row_counts()[line_idx];
        if n == WrappedRow(0) {
            continue;
        }
        let line_end = acc.saturating_add(n);
        if line_end <= start {
            acc = line_end;
            continue;
        }
        if acc >= end {
            break;
        }
        // Rows of this line before `start`, and how many of its rows
        // fall in `start..end`.
        let skip = start.saturating_sub(acc);
        let keep = cmp::min(line_end, end).saturating_sub(cmp::max(acc, start));
        let built = line_visual_rows(line, terminal_width, highlight, line_idx, terminal_bg);
        for part in built
            .into_iter()
            .skip(skip.as_usize())
            .take(keep.as_usize())
        {
            rows.push(part);
        }
        acc = line_end;
        if acc >= end {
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
    terminal_bg: TerminalBg,
) -> Vec<FrameRow> {
    let mut rows = Vec::new();
    if terminal_width == 0 {
        return rows;
    }
    let ranges = match highlight {
        Some(highlight) => line.match_ranges(&highlight.regex),
        None => Vec::new(),
    };
    let current_byte = match highlight {
        Some(highlight) => match highlight.current {
            Some((cur_line, byte)) if cur_line == line_idx => Some(byte),
            _ => None,
        },
        None => None,
    };
    let mut spans: Vec<Span> = Vec::new();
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
                    spans,
                    wraps_to_next: col == terminal_width,
                    fill_eol: line.fill_eol,
                });
                spans = Vec::new();
                col = Width(0);
            }
            let link = span_link.clone();
            match spans.last_mut() {
                Some(last) if last.style == style && last.link == link => {
                    last.content.push_str(ch_str);
                }
                _ => {
                    spans.push(Span {
                        style,
                        content: ch_str.to_owned(),
                        link,
                    });
                }
            }
            col += w;
        }
    }
    if !spans.is_empty() || rows.is_empty() {
        rows.push(FrameRow {
            spans,
            wraps_to_next: false,
            fill_eol: line.fill_eol,
        });
    }
    rows
}

#[cfg(test)]
mod tests {
    use std::cmp;

    use crate::render::lines_with_wrapped_row_count::LinesWithWrappedRowCount;
    use crate::render::lines_with_wrapped_row_count::line_visual_row_count;
    use crate::render::wrap::line_visual_rows;
    use crate::render::wrap::visual_rows_in_range;
    use crate::render::wrapped_row::WrappedRow;
    use crate::terminal::parse::parse_command_output;
    use crate::terminal::width::Width;
    use crate::terminal_bg::TerminalBg;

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
                    let built =
                        line_visual_rows(line, terminal_width, None, line_idx, TerminalBg::Dark)
                            .len();
                    assert_eq!(
                        built,
                        line_visual_row_count(line, terminal_width).as_usize()
                    );
                    built_total = built_total.saturating_add(built);
                }
                let counted = LinesWithWrappedRowCount::new(lines.clone(), terminal_width);
                assert_eq!(built_total, counted.total());
                // A window that starts and ends mid-buffer, including a
                // window that splits a wrapped line, matches a full build.
                let total = built_total;
                if total == 0 {
                    continue;
                }
                let mut full = Vec::new();
                for (line_idx, line) in lines.iter().enumerate() {
                    for part in
                        line_visual_rows(line, terminal_width, None, line_idx, TerminalBg::Dark)
                    {
                        full.push(part);
                    }
                }
                let start = total / 3;
                let end = cmp::min(total, start.saturating_add(cmp::max(1, total / 2)));
                let sliced = visual_rows_in_range(
                    &counted,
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
                    assert_eq!(expected.spans, got.spans);
                }
            }
        }
    }
}
