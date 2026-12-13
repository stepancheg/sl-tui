use std::cmp;
use std::ops::Range;

use crate::term::fullscreen::frame::FrameRow;
use crate::term::line::Line;
use crate::term::span::Span;
use crate::term::width::Width;

/// Logical lines paired with their cumulative wrapped-row offsets at one width.
///
/// Offsets are computed once for `width` without allocating wrapped rows.
/// Call [`WrappedLines::update_width`] when the width changes; replace the
/// value when the lines change. Only lines intersecting a requested viewport
/// slice are split into [`FrameRow`]s.
pub(crate) struct WrappedLines {
    lines: Vec<Line>,
    /// Width `row_offsets` was computed for.
    width: Width,
    /// Prefix sums of wrapped row counts: `row_offsets.len() == lines.len() + 1`,
    /// `row_offsets[0] == 0`, and line `i` occupies `row_offsets[i]..row_offsets[i + 1]`.
    row_offsets: Vec<usize>,
}

impl WrappedLines {
    pub(crate) fn new(lines: Vec<Line>, width: Width) -> WrappedLines {
        let row_offsets = count_wrapped_row_offsets(&lines, width);
        WrappedLines {
            lines,
            width,
            row_offsets,
        }
    }

    /// Recompute offsets when `width` differs from the width they were built for.
    pub(crate) fn update_width(&mut self, width: Width) {
        if self.width == width {
            return;
        }
        self.row_offsets = count_wrapped_row_offsets(&self.lines, width);
        self.width = width;
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub(crate) fn len(&self) -> usize {
        self.lines.len()
    }

    pub(crate) fn get(&self, index: usize) -> Option<&Line> {
        self.lines.get(index)
    }

    pub(crate) fn lines(&self) -> &[Line] {
        &self.lines
    }

    pub(crate) fn width(&self) -> Width {
        self.width
    }

    pub(crate) fn total(&self) -> usize {
        self.row_offsets.last().copied().unwrap_or(0)
    }

    /// Wrapped-row range occupied by logical line `line_idx`.
    #[cfg_attr(not(test), expect(dead_code))]
    pub(crate) fn row_range(&self, line_idx: usize) -> Range<usize> {
        let start = self.row_offsets[line_idx];
        let end = self.row_offsets[line_idx + 1];
        start..end
    }

    /// Number of wrapped rows occupied by logical line `line_idx`.
    pub(crate) fn row_count(&self, line_idx: usize) -> usize {
        self.row_offsets[line_idx + 1] - self.row_offsets[line_idx]
    }

    /// 0-based wrapped row where `line_idx` starts, or `total` when
    /// `line_idx >= self.len()`.
    pub(crate) fn visual_row_of_line(&self, line_idx: usize) -> usize {
        let idx = cmp::min(line_idx, self.lines.len());
        self.row_offsets[idx]
    }

    /// Logical line covering `visual_row`, clamped to the last line when out of range.
    pub(crate) fn line_at_row(&self, visual_row: usize) -> usize {
        if self.lines.is_empty() {
            return 0;
        }
        if self.width == Width(0) {
            return cmp::min(visual_row, self.lines.len() - 1);
        }
        let idx = self.row_offsets[1..].partition_point(|&end| end <= visual_row);
        cmp::min(idx, self.lines.len() - 1)
    }

    /// Build the visual rows in the half-open wrapped-row range `start..end`.
    ///
    /// Interior wrap boundaries keep `wraps_to_next == true` so the terminal
    /// soft-wraps them continuously. The last returned row always clears
    /// `wraps_to_next` so the slice never wraps into whatever follows it.
    #[cfg_attr(not(test), expect(dead_code))]
    pub(crate) fn slice(&self, start: usize, end: usize) -> Vec<FrameRow> {
        let mut rows = Vec::new();
        let total = self.total();
        if self.width == Width(0) || start >= end || start >= total {
            return rows;
        }
        let first_line = self.line_at_row(start);
        for line_idx in first_line..self.lines.len() {
            let line_start = self.row_offsets[line_idx];
            if line_start >= end {
                break;
            }
            let line_end = self.row_offsets[line_idx + 1];
            let skip = start.saturating_sub(line_start);
            let keep = cmp::min(line_end, end).saturating_sub(cmp::max(line_start, start));
            let built = line_visual_rows(&self.lines[line_idx], self.width);
            for part in built.into_iter().skip(skip).take(keep) {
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
}

fn count_wrapped_row_offsets(lines: &[Line], width: Width) -> Vec<usize> {
    let mut row_offsets = Vec::with_capacity(lines.len() + 1);
    row_offsets.push(0);
    let mut total = 0usize;
    for line in lines {
        total = total.saturating_add(line_visual_row_count(line, width));
        row_offsets.push(total);
    }
    row_offsets
}

/// Visual rows `line` occupies when soft-wrapped to `width`.
/// Matches `line_visual_rows(line, width).len()` without allocating rows.
/// An empty line (or one with no placeable glyphs) occupies 1 row unless `width == 0`.
pub(crate) fn line_visual_row_count(line: &Line, width: Width) -> usize {
    if width == Width(0) {
        return 0;
    }
    let mut col = Width(0);
    let mut rows = 1usize;
    for span in &line.spans {
        for ch in span.content.as_ref().chars() {
            let w = ch.width();
            if w > width {
                continue;
            }
            if col + w > width {
                rows = rows.saturating_add(1);
                col = Width(0);
            }
            col += w;
        }
    }
    rows
}

/// Split one logical `line` into visual [`FrameRow`]s at `width`.
///
/// Every non-final row that fills `width` columns sets `wraps_to_next = true`
/// so [`FrameRenderer`](crate::term::fullscreen::frame_renderer::FrameRenderer)
/// writes the full logical line continuously without hard newlines between rows.
#[cfg_attr(not(test), expect(dead_code))]
pub(crate) fn line_visual_rows(line: &Line, width: Width) -> Vec<FrameRow> {
    let mut rows = Vec::new();
    if width == Width(0) {
        return rows;
    }
    let mut current = Line::default();
    let mut col = Width(0);
    for span in &line.spans {
        let style = span.style;
        let link = &span.link;
        for ch in span.content.as_ref().chars() {
            let w = ch.width();
            if w > width {
                continue;
            }
            if col + w > width {
                rows.push(FrameRow {
                    line: current,
                    wraps_to_next: col == width,
                    fill_eol: None,
                });
                current = Line::default();
                col = Width(0);
            }
            current.push(Span {
                style,
                content: ch.as_str().to_owned(),
                link: link.clone(),
            });
            col += w;
        }
    }
    if !current.spans.is_empty() || rows.is_empty() {
        rows.push(FrameRow {
            line: current,
            wraps_to_next: false,
            fill_eol: None,
        });
    }
    rows
}

#[cfg(test)]
mod tests {
    use std::cmp;

    use crate::term::fullscreen::wrapped_lines::WrappedLines;
    use crate::term::fullscreen::wrapped_lines::line_visual_row_count;
    use crate::term::fullscreen::wrapped_lines::line_visual_rows;
    use crate::term::line::Line;
    use crate::term::style::Style;
    use crate::term::width::Width;

    #[test]
    fn test_visual_row_count_and_slice_match_full_build() {
        let mut styled_line = Line::default();
        styled_line.push_styled("bold ", Style::BOLD);
        styled_line.push_styled("plain text that wraps across rows", Style::PLAIN);

        let line_sets: Vec<Vec<Line>> = Vec::from([
            Vec::new(),
            Vec::from([Line::default()]),
            Vec::from([Line::sanitize("a")]),
            Vec::from([Line::sanitize("abcdef"), Line::sanitize("gh")]),
            Vec::from([Line::default(), Line::default(), Line::default()]),
            Vec::from([styled_line]),
            Vec::from([Line::sanitize("宽宽宽")]),
            Vec::from([Line::sanitize("0123456789abcdefghij")]),
        ]);

        for lines in line_sets {
            for width in [0_u32, 1, 2, 3, 5, 8, 10, 80] {
                let terminal_width = Width(width);
                let mut full = Vec::new();
                for line in &lines {
                    let built = line_visual_rows(line, terminal_width);
                    assert_eq!(built.len(), line_visual_row_count(line, terminal_width));
                    full.extend(built);
                }
                let wrapped = WrappedLines::new(lines.clone(), terminal_width);
                assert_eq!(full.len(), wrapped.total());
                if full.is_empty() {
                    continue;
                }
                let start = full.len() / 3;
                let end = cmp::min(full.len(), start + cmp::max(1, full.len() / 2));
                let sliced = wrapped.slice(start, end);
                assert_eq!(end - start, sliced.len());
                for (i, (got, expected)) in sliced.iter().zip(full[start..end].iter()).enumerate() {
                    let expected_wraps = i + 1 < sliced.len() && expected.wraps_to_next;
                    assert_eq!(expected_wraps, got.wraps_to_next);
                    assert_eq!(expected.line, got.line);
                }
            }
        }
    }

    #[test]
    fn test_prefix_sums_and_line_lookup() {
        let lines = Vec::from([
            Line::sanitize("abcdef"),
            Line::default(),
            Line::sanitize("0123456789"),
        ]);
        // Width 4: line 0 -> 2 rows, line 1 -> 1 row, line 2 -> 3 rows (total 6).
        let mut wrapped = WrappedLines::new(lines, Width(4));
        assert_eq!(6, wrapped.total());
        assert_eq!(2, wrapped.row_count(0));
        assert_eq!(1, wrapped.row_count(1));
        assert_eq!(3, wrapped.row_count(2));
        assert_eq!(0..2, wrapped.row_range(0));
        assert_eq!(2..3, wrapped.row_range(1));
        assert_eq!(3..6, wrapped.row_range(2));
        assert_eq!(0, wrapped.visual_row_of_line(0));
        assert_eq!(2, wrapped.visual_row_of_line(1));
        assert_eq!(3, wrapped.visual_row_of_line(2));
        assert_eq!(6, wrapped.visual_row_of_line(3));
        assert_eq!(6, wrapped.visual_row_of_line(99));
        assert_eq!(0, wrapped.line_at_row(0));
        assert_eq!(0, wrapped.line_at_row(1));
        assert_eq!(1, wrapped.line_at_row(2));
        assert_eq!(2, wrapped.line_at_row(3));
        assert_eq!(2, wrapped.line_at_row(5));
        assert_eq!(2, wrapped.line_at_row(6));
        assert_eq!(2, wrapped.line_at_row(99));

        // Re-wrapping to width 10 puts every line on 1 row.
        wrapped.update_width(Width(10));
        assert_eq!(3, wrapped.total());
        assert_eq!(0, wrapped.visual_row_of_line(0));
        assert_eq!(1, wrapped.visual_row_of_line(1));
        assert_eq!(2, wrapped.visual_row_of_line(2));
        assert_eq!(0, wrapped.line_at_row(0));
        assert_eq!(1, wrapped.line_at_row(1));
        assert_eq!(2, wrapped.line_at_row(2));
    }

    #[test]
    fn test_prefix_sum_empty_and_zero_width() {
        let empty = WrappedLines::new(Vec::new(), Width(10));
        assert_eq!(0, empty.total());
        assert_eq!(0, empty.visual_row_of_line(0));
        assert_eq!(0, empty.line_at_row(0));

        let zero_w = WrappedLines::new(
            Vec::from([Line::sanitize("a"), Line::sanitize("b")]),
            Width(0),
        );
        assert_eq!(0, zero_w.total());
        assert_eq!(0, zero_w.visual_row_of_line(1));
        assert_eq!(0, zero_w.line_at_row(0));
        assert_eq!(1, zero_w.line_at_row(1));
        assert_eq!(1, zero_w.line_at_row(5));
    }
}
