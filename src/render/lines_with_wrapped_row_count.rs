use std::cmp;

use crate::render::wrapped_row::WrappedRow;
use crate::terminal::line::Line;
use crate::terminal::width::Width;

/// Original lines and the cumulative wrapped-row offsets of each line at one width.
///
/// Offsets are computed once for `width` and reused by scroll, the ruler,
/// and draw. Call [`LinesWithWrappedRowCount::update_width`] when the width
/// changes; replace the value when the lines change.
pub(crate) struct LinesWithWrappedRowCount {
    lines: Vec<Line>,
    /// Width `row_offsets` was computed for.
    width: Width,
    /// Prefix sums of wrapped row counts: `row_offsets.len() == lines.len() + 1`,
    /// `row_offsets[0] == 0`, and line `i` occupies `row_offsets[i]..row_offsets[i + 1]`.
    row_offsets: Vec<usize>,
}

impl LinesWithWrappedRowCount {
    pub(crate) fn new(lines: Vec<Line>, width: Width) -> LinesWithWrappedRowCount {
        let row_offsets = count_wrapped_row_offsets(&lines, width);
        LinesWithWrappedRowCount {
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
        *self.row_offsets.last().unwrap_or(&0)
    }

    pub(crate) fn row_count(&self, line_idx: usize) -> WrappedRow {
        let count = self.row_offsets[line_idx + 1] - self.row_offsets[line_idx];
        WrappedRow::try_from(count).unwrap_or(WrappedRow::MAX)
    }

    /// 0-based wrapped row where `line_idx` starts, or `total` when
    /// `line_idx >= self.len()`.
    pub(crate) fn visual_row_of_line(&self, line_idx: usize) -> WrappedRow {
        let idx = cmp::min(line_idx, self.lines.len());
        WrappedRow::try_from(self.row_offsets[idx]).unwrap_or(WrappedRow::MAX)
    }

    /// Index of the original line covering `visual_row`, clamped to the
    /// last line when `visual_row >= total`.
    pub(crate) fn line_at_visual_row(&self, visual_row: WrappedRow) -> usize {
        if self.lines.is_empty() {
            return 0;
        }
        if self.width == 0 {
            return cmp::min(visual_row.as_usize(), self.lines.len() - 1);
        }
        let target = visual_row.as_usize();
        let idx = self.row_offsets[1..].partition_point(|&end| end <= target);
        cmp::min(idx, self.lines.len() - 1)
    }
}

fn count_wrapped_row_offsets(lines: &[Line], width: Width) -> Vec<usize> {
    let mut offsets = Vec::with_capacity(lines.len() + 1);
    offsets.push(0);
    let mut total = 0usize;
    for line in lines {
        let n = line_visual_row_count(line, width);
        total = total.saturating_add(n.as_usize());
        offsets.push(total);
    }
    offsets
}

/// Wrapped rows `line` occupies at `terminal_width`.
/// Matches building the line's visual rows and taking their length,
/// without allocating those rows.
/// A line with no placeable glyph still occupies one row, unless the
/// terminal width is 0.
pub(crate) fn line_visual_row_count(line: &Line, terminal_width: Width) -> WrappedRow {
    if terminal_width == 0 {
        return WrappedRow(0);
    }
    let mut col = Width(0);
    let mut rows = WrappedRow(1);
    for span in &line.spans {
        for ch in span.content.as_ref().chars() {
            let w = ch.width();
            if w > terminal_width {
                continue;
            }
            if col + w > terminal_width {
                rows = rows.saturating_add(WrappedRow(1));
                col = Width(0);
            }
            col += w;
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use crate::render::lines_with_wrapped_row_count::LinesWithWrappedRowCount;
    use crate::render::wrapped_row::WrappedRow;
    use crate::terminal::line::Line;
    use crate::terminal::style::Style;
    use crate::terminal::width::Width;

    fn plain_line(text: &str) -> Line {
        Line::from_styled(text, Style::default())
    }

    #[test]
    fn test_prefix_sum_offsets_and_binary_search() {
        let lines = vec![
            plain_line("abcdef"),
            plain_line(""),
            plain_line("0123456789"),
        ];
        // At width 4: line 0 -> 2 rows, line 1 -> 1 row, line 2 -> 3 rows (total 6).
        let mut counted = LinesWithWrappedRowCount::new(lines, Width(4));
        assert_eq!(6, counted.total());
        assert_eq!(WrappedRow(2), counted.row_count(0));
        assert_eq!(WrappedRow(1), counted.row_count(1));
        assert_eq!(WrappedRow(3), counted.row_count(2));

        assert_eq!(WrappedRow(0), counted.visual_row_of_line(0));
        assert_eq!(WrappedRow(2), counted.visual_row_of_line(1));
        assert_eq!(WrappedRow(3), counted.visual_row_of_line(2));
        assert_eq!(WrappedRow(6), counted.visual_row_of_line(3));
        assert_eq!(WrappedRow(6), counted.visual_row_of_line(99));

        assert_eq!(0, counted.line_at_visual_row(WrappedRow(0)));
        assert_eq!(0, counted.line_at_visual_row(WrappedRow(1)));
        assert_eq!(1, counted.line_at_visual_row(WrappedRow(2)));
        assert_eq!(2, counted.line_at_visual_row(WrappedRow(3)));
        assert_eq!(2, counted.line_at_visual_row(WrappedRow(5)));
        assert_eq!(2, counted.line_at_visual_row(WrappedRow(6)));
        assert_eq!(2, counted.line_at_visual_row(WrappedRow(99)));

        // Re-wrapping to width 10 puts every line on 1 row.
        counted.update_width(Width(10));
        assert_eq!(3, counted.total());
        assert_eq!(WrappedRow(0), counted.visual_row_of_line(0));
        assert_eq!(WrappedRow(1), counted.visual_row_of_line(1));
        assert_eq!(WrappedRow(2), counted.visual_row_of_line(2));
        assert_eq!(0, counted.line_at_visual_row(WrappedRow(0)));
        assert_eq!(1, counted.line_at_visual_row(WrappedRow(1)));
        assert_eq!(2, counted.line_at_visual_row(WrappedRow(2)));
    }

    #[test]
    fn test_prefix_sum_empty_and_zero_width() {
        let empty = LinesWithWrappedRowCount::new(Vec::new(), Width(10));
        assert_eq!(0, empty.total());
        assert_eq!(WrappedRow(0), empty.visual_row_of_line(0));
        assert_eq!(0, empty.line_at_visual_row(WrappedRow(0)));

        let zero_w =
            LinesWithWrappedRowCount::new(vec![plain_line("a"), plain_line("b")], Width(0));
        assert_eq!(0, zero_w.total());
        assert_eq!(WrappedRow(0), zero_w.visual_row_of_line(1));
        assert_eq!(0, zero_w.line_at_visual_row(WrappedRow(0)));
        assert_eq!(1, zero_w.line_at_visual_row(WrappedRow(1)));
        assert_eq!(1, zero_w.line_at_visual_row(WrappedRow(5)));
    }
}
