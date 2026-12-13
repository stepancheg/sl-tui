use std::cmp;

use crate::diff::view::FileHeaderSpan;
use crate::diff::view::file_header_index;
use crate::render::layout::ViewLayout;
use crate::render::layout::content_capacity;
use crate::render::layout::pin_row_budget;
use crate::render::wrapped_row::WrappedRow;
use crate::term::fullscreen::wrapped_lines::WrappedLines;

/// Pinned file-header geometry and scroll-stop math for a wrapped buffer.
pub(crate) struct PinLayout<'a> {
    lines: &'a WrappedLines,
    file_headers: &'a [FileHeaderSpan],
    body_height: u32,
}

impl<'a> PinLayout<'a> {
    pub(crate) fn new(
        lines: &'a WrappedLines,
        file_headers: &'a [FileHeaderSpan],
        body_height: u32,
    ) -> PinLayout<'a> {
        PinLayout {
            lines,
            file_headers,
            body_height,
        }
    }

    fn visual_row_of_line(&self, line_idx: usize) -> WrappedRow {
        WrappedRow::try_from(self.lines.visual_row_of_line(line_idx)).unwrap_or(WrappedRow::MAX)
    }

    fn line_at_visual_row(&self, visual_row: WrappedRow) -> usize {
        self.lines.line_at_row(visual_row.as_usize())
    }

    /// Content window and optional pinned file header for `raw_top`.
    ///
    /// The file header is pinned for the whole time that file is on
    /// screen. Header rows are scroll stops. Landing on a header keeps
    /// the *previous* file pinned (that file may then have zero diff
    /// lines on screen) and draws this header in flow, so the two
    /// paths stack and the view shifts by one line.
    pub(crate) fn view_layout(&self, raw_top: WrappedRow) -> ViewLayout {
        let content_start = self.clamp_top_row(raw_top);
        let pin_header = self.pin_header_for_content_start(content_start);
        let pin_rows = match pin_header {
            Some(header) => self.pin_visual_rows_for_header(header),
            None => 0,
        };
        let pin_header = if pin_rows == 0 { None } else { pin_header };
        ViewLayout {
            content_start,
            content_rows: content_capacity(self.body_height, pin_rows),
            pin_rows,
            pin_header,
        }
    }

    pub(crate) fn clamp_top_row(&self, desired: WrappedRow) -> WrappedRow {
        let min = self.min_top_row();
        let max = self.bottom_top_row();
        let max = cmp::max(max, min);
        cmp::min(cmp::max(desired, min), max)
    }

    /// First body visual row of file `index`, if it has body lines after
    /// its header.
    pub(crate) fn file_body_start_row(&self, index: usize) -> Option<WrappedRow> {
        let header = self.file_headers.get(index).copied()?;
        let body = self.header_end_row(header);
        if body.as_usize() < self.lines.total() {
            let line = self.line_at_visual_row(body);
            if file_header_index(self.file_headers, line) == Some(index)
                && !self.row_is_in_header(body)
            {
                return Some(body);
            }
        }
        None
    }

    /// Move `row` off the first file's header when that header is not a
    /// real scroll stop. `forward` continues toward the file body;
    /// otherwise toward the lines above the header.
    pub(crate) fn skip_first_header_stop(&self, row: WrappedRow, forward: bool) -> WrappedRow {
        let total = self.lines.total();
        if total == 0 {
            return row;
        }
        let mut row = row;
        loop {
            if row.as_usize() >= total {
                return row;
            }
            if !self.row_is_skippable_first_header(row) {
                return row;
            }
            if forward {
                row = row.saturating_add(WrappedRow(1));
            } else {
                if row == WrappedRow(0) {
                    return row;
                }
                row = row.saturating_sub(WrappedRow(1));
            }
        }
    }

    pub(crate) fn step_content_row_back_from_header(
        &self,
        start: WrappedRow,
    ) -> Option<WrappedRow> {
        if start == WrappedRow(0) {
            return None;
        }
        let mut row = start.saturating_sub(WrappedRow(1));
        loop {
            if !self.row_is_in_header(row) {
                return Some(row);
            }
            if row == WrappedRow(0) {
                return None;
            }
            row = row.saturating_sub(WrappedRow(1));
        }
    }

    /// Visual rows to pin for the file that contains `content_row`.
    /// The header is pinned whenever that file is the one on screen,
    /// including when `content_row` still lies inside the header.
    pub(crate) fn pin_visual_rows_for_content_row(&self, content_row: WrappedRow) -> u32 {
        match self.pin_header_for_content_start(content_row) {
            Some(header) => self.pin_visual_rows_for_header(header),
            None => 0,
        }
    }

    pub(crate) fn row_visible(&self, layout: &ViewLayout, row: WrappedRow) -> bool {
        if layout.pin_rows > 0 {
            if let Some(header) = layout.pin_header {
                let start = self.visual_row_of_line(header.start);
                let end = start.saturating_add(WrappedRow(layout.pin_rows));
                if row >= start && row < end {
                    return true;
                }
            }
        }
        // Content is a flat slice. In-flow headers of files that start
        // below the pin are part of that slice. The pinned header itself
        // sits above content_start and was handled above.
        let content_end = layout
            .content_start
            .saturating_add(WrappedRow(layout.content_rows));
        row >= layout.content_start && row < content_end
    }

    /// First scroll stop. A leading file header that has a body is not
    /// a stop, so the opening view is the pin plus hunks with no blank
    /// slot. A leading header with no body is a stop, so that file is
    /// still shown.
    fn min_top_row(&self) -> WrappedRow {
        let total = self.lines.total();
        if total == 0 || !self.row_is_in_header(WrappedRow(0)) {
            return WrappedRow(0);
        }
        let Some(header) = self.file_header_at_row(WrappedRow(0)) else {
            return WrappedRow(0);
        };
        let body = self.header_end_row(header);
        if body.as_usize() >= total || self.row_is_in_header(body) {
            // No body lines in this file.
            return WrappedRow(0);
        }
        let line = self.line_at_visual_row(body);
        if file_header_index(self.file_headers, line) != Some(0) {
            return WrappedRow(0);
        }
        body
    }

    /// Largest content-start row that still shows the last row.
    ///
    /// The content window is a flat slice of `capacity` document rows.
    /// Pinned-header rows inside that slice are drawn blank but still
    /// occupy their slot, so the window length is the flat distance.
    fn bottom_top_row(&self) -> WrappedRow {
        let total = self.lines.total();
        let body = self.body_height;
        let min = self.min_top_row();
        if total == 0 || body == 0 {
            return min;
        }
        let last = WrappedRow::try_from(total - 1).unwrap_or(WrappedRow::MAX);
        let pin = self.pin_visual_rows_for_content_row(last);
        let capacity = cmp::max(content_capacity(body, pin), 1) as usize;
        let start = bottom_start_for_capacity(total, capacity, min);
        let pin_at_start = self.pin_visual_rows_for_content_row(start);
        let capacity_at_start = cmp::max(content_capacity(body, pin_at_start), 1) as usize;
        if capacity_at_start == capacity {
            return start;
        }
        bottom_start_for_capacity(total, capacity_at_start, min)
    }

    /// The first file's header, when the file has a body and something
    /// precedes the header. Stopping there draws the same path line as
    /// the pinned-header view of the body, with no previous file above
    /// it, so Up/Down must step over it.
    fn row_is_skippable_first_header(&self, row: WrappedRow) -> bool {
        if !self.row_is_in_header(row) {
            return false;
        }
        let Some(header) = self.file_header_at_row(row) else {
            return false;
        };
        let line = self.line_at_visual_row(row);
        let Some(0) = file_header_index(self.file_headers, line) else {
            return false;
        };
        let body = self.header_end_row(header);
        if body.as_usize() >= self.lines.total() {
            return false;
        }
        if self.row_is_in_header(body) {
            return false;
        }
        let body_line = self.line_at_visual_row(body);
        file_header_index(self.file_headers, body_line) == Some(0)
    }

    fn row_is_in_header(&self, row: WrappedRow) -> bool {
        let total = self.lines.total();
        if total == 0 || row.as_usize() >= total || self.file_headers.is_empty() {
            return false;
        }
        let line = self.line_at_visual_row(row);
        self.file_headers
            .iter()
            .any(|header| line >= header.start && line < header.end)
    }

    fn header_end_row(&self, header: FileHeaderSpan) -> WrappedRow {
        self.visual_row_of_line(header.end)
    }

    fn pin_visual_rows_for_header(&self, header: FileHeaderSpan) -> u32 {
        if self.body_height <= 1 || self.lines.total() == 0 {
            return 0;
        }
        let header_start_row = self.visual_row_of_line(header.start);
        let header_end_row = self.header_end_row(header);
        let header_rows = header_end_row.saturating_sub(header_start_row).0;
        pin_row_budget(header_rows, self.body_height)
    }

    fn file_header_at_row(&self, content_row: WrappedRow) -> Option<FileHeaderSpan> {
        let total = self.lines.total();
        if total == 0 || self.file_headers.is_empty() {
            return None;
        }
        let row = cmp::min(
            content_row,
            WrappedRow::try_from(total - 1).unwrap_or(WrappedRow::MAX),
        );
        let line = self.line_at_visual_row(row);
        let index = file_header_index(self.file_headers, line)?;
        Some(self.file_headers[index])
    }

    /// Header to pin above a content window that starts at `content_start`.
    ///
    /// A body row pins its own file. A header row pins the previous
    /// file, so this header is drawn in flow under that pin. With no
    /// previous file there is no pin.
    fn pin_header_for_content_start(&self, content_start: WrappedRow) -> Option<FileHeaderSpan> {
        let total = self.lines.total();
        if total == 0 || self.file_headers.is_empty() {
            return None;
        }
        if content_start.as_usize() >= total {
            return self
                .file_header_at_row(WrappedRow::try_from(total - 1).unwrap_or(WrappedRow::MAX));
        }
        if self.row_is_in_header(content_start) {
            let line = self.line_at_visual_row(content_start);
            let idx = file_header_index(self.file_headers, line)?;
            if idx == 0 {
                return None;
            }
            return Some(self.file_headers[idx - 1]);
        }
        self.file_header_at_row(content_start)
    }
}

fn bottom_start_for_capacity(total: usize, capacity: usize, min: WrappedRow) -> WrappedRow {
    let min_usize = min.as_usize();
    if total.saturating_sub(min_usize) <= capacity {
        return min;
    }
    let start = total - capacity;
    cmp::max(WrappedRow::try_from(start).unwrap_or(WrappedRow::MAX), min)
}
