use std::cmp;
use std::io::Write;

use crate::arc_error::ArcResult;
use crate::diff::model::DiffOutput;
use crate::diff::view::DiffView;
use crate::diff::view::FileHeaderSpan;
use crate::diff::view::FileKey;
use crate::diff::view::file_header_index;
use crate::render::anchor::LinePos;
use crate::render::anchor::ScrollAnchor;
use crate::render::bar::StatusBar;
use crate::render::bar::compose_screen;
use crate::render::layout::ViewLayout;
use crate::render::layout::content_capacity;
use crate::render::layout::content_height;
use crate::render::layout::viewport_ruler;
use crate::render::pin::PinLayout;
use crate::render::wrap::Highlight;
use crate::render::wrap::line_byte_len;
use crate::render::wrap::pos_of_wrapped_row;
use crate::render::wrap::visual_row_offset_for_byte;
use crate::render::wrap::visual_rows_in_range;
use crate::render::wrap::wrapped_row_of_pos;
use crate::render::wrapped_row::WrappedRow;
use crate::search::find::compile_search;
use crate::term::bg::TerminalBg;
use crate::term::color::TerminalColor;
use crate::term::fullscreen::frame::Frame;
use crate::term::fullscreen::frame::FrameRow;
use crate::term::fullscreen::frame_renderer::FrameRenderer;
use crate::term::fullscreen::wrapped_lines::WrappedLines;
use crate::term::line::Line;
use crate::term::size::Size;

/// Scrollable styled view of parsed lines.
pub(crate) struct Renderer {
    /// Top of the viewport in original-line coordinates.
    pos: LinePos,
    lines: WrappedLines,
    terminal_bg: TerminalBg,
    /// Compiled search regex whose matches are drawn with a search highlight.
    highlight: Option<Highlight>,
    /// Terminal size last given to [`Renderer::update_size`] (or `new`).
    size: Size,
    /// File-header spans in the projected diff view. Empty when `lines`
    /// were set directly (help text, or a non-diff test buffer).
    file_headers: Vec<FileHeaderSpan>,
    /// File identity for each entry in `file_headers`.
    file_keys: Vec<FileKey>,
    /// Inclusive line range whose visual rows fill to end-of-line with a
    /// background color (used for selected smartlog commit rows).
    fill_eol: Option<(usize, usize, TerminalColor)>,
}

impl Renderer {
    pub(crate) fn new(terminal_bg: TerminalBg, size: Size) -> Renderer {
        Renderer {
            pos: LinePos::default(),
            lines: WrappedLines::new(Vec::new(), size.width),
            terminal_bg,
            highlight: None,
            size,
            file_headers: Vec::new(),
            file_keys: Vec::new(),
            fill_eol: None,
        }
    }

    /// Store a new terminal size. Recomputes wrap counts when the width
    /// changes and keeps the same text at the top of the viewport.
    pub(crate) fn update_size(&mut self, size: Size) {
        if self.size == size {
            return;
        }
        self.size = size;
        self.lines.update_width(size.width);
        let top = self.viewport_top_row();
        self.set_top_row(top);
    }

    pub(crate) fn set_highlight(
        &mut self,
        pattern: Option<String>,
        current: Option<(usize, usize)>,
        ignore_case: bool,
    ) {
        self.highlight = match pattern {
            Some(pattern) if !pattern.is_empty() => match compile_search(&pattern, ignore_case) {
                Ok(regex) => Some(Highlight { regex, current }),
                Err(_) => None,
            },
            _ => None,
        };
    }

    pub(crate) fn lines(&self) -> &[Line] {
        self.lines.lines()
    }

    pub(crate) fn terminal_bg(&self) -> TerminalBg {
        self.terminal_bg
    }

    pub(crate) fn set_fill_eol(&mut self, fill_eol: Option<(usize, usize, TerminalColor)>) {
        self.fill_eol = fill_eol;
    }

    pub(crate) fn set_lines(&mut self, lines: Vec<Line>) {
        self.file_headers = Vec::new();
        self.file_keys = Vec::new();
        self.fill_eol = None;
        self.lines = WrappedLines::new(lines, self.size.width);
        self.clamp_pos_to_lines();
        let top = self.viewport_top_row();
        self.set_top_row(top);
    }

    /// Replace the buffer with a parsed diff. Display lines and pinned
    /// headers are projected from the file-diff structure. The viewport
    /// is restored by file identity and offset within that file, not by
    /// the previous flat line index.
    pub(crate) fn set_diff(&mut self, output: &DiffOutput, context: u32) {
        let anchor = self.anchor_at(self.top_pos());
        let view = DiffView::from_output(output, context);
        self.file_headers = view.headers;
        self.file_keys = view.keys;
        self.fill_eol = None;
        self.lines = WrappedLines::new(view.lines, self.size.width);
        self.pos = self.pos_for_anchor(&anchor);
        self.clamp_pos_to_lines();
        let top = self.viewport_top_row();
        self.set_top_row(top);
    }

    /// Describe `pos` in file + offset terms against the current buffer.
    pub(crate) fn anchor_at(&self, pos: LinePos) -> ScrollAnchor {
        ScrollAnchor::at(self.lines.lines(), &self.file_headers, &self.file_keys, pos)
    }

    /// Map an anchor onto the current buffer.
    pub(crate) fn pos_for_anchor(&self, anchor: &ScrollAnchor) -> LinePos {
        anchor.resolve(self.lines.lines(), &self.file_headers, &self.file_keys)
    }

    pub(crate) fn scroll_down(&mut self) {
        // One document row, including file headers. A header is its own
        // stop so crossing into the next file shifts the view by one
        // line. A header with no hunks stays visible. The first file's
        // header is not a stop when lines precede it and the file has
        // a body: there is no previous file to pin, so that row is a
        // duplicate of the pinned-header view.
        let top = self.viewport_top_row();
        let next = top.saturating_add(WrappedRow(1));
        let target = self.pin_layout().skip_first_header_stop(next, true);
        self.set_top_row(target);
    }

    pub(crate) fn scroll_up(&mut self) {
        let top = self.viewport_top_row();
        if top == WrappedRow(0) {
            return;
        }
        let prev = top.saturating_sub(WrappedRow(1));
        let target = self.pin_layout().skip_first_header_stop(prev, false);
        self.set_top_row(target);
    }

    pub(crate) fn scroll_top(&mut self) {
        self.pos = LinePos::default();
    }

    pub(crate) fn scroll_bottom(&mut self) {
        self.set_top_row(WrappedRow::MAX);
    }

    pub(crate) fn scroll_page_down(&mut self) {
        let layout = self.view_layout();
        // Each content slot is one document row. A pinned header's own
        // row stays in the slice as a blank, so a page is `content_rows`.
        let step = cmp::max(layout.content_rows, 1);
        let next = layout.content_start.saturating_add(WrappedRow(step));
        let target = self.pin_layout().skip_first_header_stop(next, true);
        self.set_top_row(target);
    }

    pub(crate) fn scroll_page_up(&mut self) {
        let layout = self.view_layout();
        let step = cmp::max(layout.content_rows, 1);
        let prev = layout.content_start.saturating_sub(WrappedRow(step));
        let target = self.pin_layout().skip_first_header_stop(prev, false);
        self.set_top_row(target);
    }

    pub(crate) fn scroll_to_pos(&mut self, pos: LinePos) {
        self.pos = pos;
        self.clamp_pos_to_lines();
        let top = self.viewport_top_row();
        self.set_top_row(top);
    }

    fn visual_row_of_line(&self, line_idx: usize) -> WrappedRow {
        WrappedRow::try_from(self.lines.visual_row_of_line(line_idx)).unwrap_or(WrappedRow::MAX)
    }

    pub(crate) fn scroll_to_line(&mut self, line_idx: usize) {
        if self.lines.is_empty() {
            return;
        }
        let line_idx = cmp::min(line_idx, self.lines.len().saturating_sub(1));
        self.set_top_row(self.visual_row_of_line(line_idx));
    }

    /// Scroll the diff so file `index` (into the header list) is at the
    /// top. The path header is pinned and its hunks follow. A file with
    /// no hunks lands on the header itself.
    pub(crate) fn scroll_to_file(&mut self, index: usize) {
        let Some(header) = self.file_headers.get(index).copied() else {
            return;
        };
        if let Some(body) = self.pin_layout().file_body_start_row(index) {
            self.set_top_row(body);
            return;
        }
        self.scroll_to_line(header.start);
    }

    /// Index of the file whose body is at the top of the viewport.
    pub(crate) fn current_file_index(&self) -> Option<usize> {
        if self.file_headers.is_empty() || self.lines.is_empty() {
            return None;
        }
        file_header_index(&self.file_headers, self.top_line_index())
    }

    /// Scroll the minimum amount so `line_idx` is inside the viewport.
    pub(crate) fn ensure_line_visible(&mut self, line_idx: usize) {
        self.ensure_lines_visible(line_idx, line_idx);
    }

    /// Scroll the minimum amount so every visual row of `first_line..=last_line`
    /// fits inside the viewport. If the range is taller than the viewport,
    /// `first_line` sits at the top.
    pub(crate) fn ensure_lines_visible(&mut self, first_line: usize, last_line: usize) {
        if self.lines.is_empty() {
            return;
        }
        let max_line = self.lines.len() - 1;
        let first_line = cmp::min(first_line, max_line);
        let last_line = cmp::min(cmp::max(last_line, first_line), max_line);
        let first_row = self.visual_row_of_line(first_line);
        let last_count = WrappedRow::try_from(cmp::max(self.lines.row_count(last_line), 1))
            .unwrap_or(WrappedRow::MAX);
        let last_row = self
            .visual_row_of_line(last_line)
            .saturating_add(last_count.saturating_sub(WrappedRow(1)));
        let layout = self.view_layout();
        let top_row = layout.content_start;
        if layout.content_rows == 0 {
            return;
        }
        let bottom_row = top_row.saturating_add(WrappedRow(layout.content_rows - 1));
        if first_row < top_row {
            self.set_top_row(first_row);
            return;
        }
        if last_row > bottom_row {
            let back = WrappedRow(layout.content_rows - 1);
            let desired = cmp::min(first_row, last_row.saturating_sub(back));
            self.set_top_row(desired);
        }
    }

    pub(crate) fn scroll_to_match(&mut self, line_idx: usize, byte_start: usize) {
        let base = self.visual_row_of_line(line_idx);
        let offset = match self.lines.get(line_idx) {
            Some(line) => visual_row_offset_for_byte(line, self.size.width, byte_start),
            None => WrappedRow(0),
        };
        let match_row = base.saturating_add(offset);
        let body = content_height(self.size.height);
        // Leave the page alone when the hit is already visible. If it is
        // off-screen, center it in the content area, as Neovim does for a
        // jump that moves the cursor outside the window.
        if body == 0 {
            self.set_top_row(match_row);
            return;
        }
        let layout = self.view_layout();
        let pin_layout = self.pin_layout();
        if pin_layout.row_visible(&layout, match_row) {
            return;
        }
        // Center inside the content area that remains under the pin the
        // match's row would show. A hit in a file header has no pin at
        // that row, so the full body height is used.
        let pin = pin_layout.pin_visual_rows_for_content_row(match_row);
        let capacity = cmp::max(content_capacity(body, pin), 1);
        self.set_top_row(match_row.saturating_sub(WrappedRow(capacity / 2)));
    }

    #[cfg_attr(not(test), expect(dead_code))]
    pub(crate) fn top_row(&self) -> WrappedRow {
        self.viewport_top_row()
    }

    pub(crate) fn top_pos(&self) -> LinePos {
        let top = self.viewport_top_row();
        pos_of_wrapped_row(&self.lines, top)
    }

    pub(crate) fn top_line_index(&self) -> usize {
        if self.lines.is_empty() {
            return 0;
        }
        self.top_pos().line
    }

    pub(crate) fn bottom_line_index(&self) -> usize {
        if self.lines.is_empty() {
            return 0;
        }
        let total = self.lines.total();
        if total == 0 {
            return 0;
        }
        let layout = self.view_layout();
        let start = cmp::min(layout.content_start.as_usize(), total);
        let end = cmp::min(start.saturating_add(layout.content_rows as usize), total);
        if end == 0 {
            return self.lines.line_at_row(layout.content_start.as_usize());
        }
        self.lines.line_at_row(end - 1)
    }

    #[cfg_attr(not(test), expect(dead_code))]
    pub(crate) fn draw(&self, out: &mut impl Write, frames: &mut FrameRenderer) -> ArcResult<()> {
        self.draw_with(out, frames, StatusBar::EMPTY, &[])
    }

    #[cfg_attr(not(test), expect(dead_code))]
    pub(crate) fn draw_with(
        &self,
        out: &mut impl Write,
        frames: &mut FrameRenderer,
        bar: StatusBar<'_>,
        overlay: &[FrameRow],
    ) -> ArcResult<()> {
        let frame = self.compose_frame(bar, overlay);
        frames.render(out, frame)
    }

    pub(crate) fn compose_frame(&self, bar: StatusBar<'_>, overlay: &[FrameRow]) -> Frame {
        let total = self.lines.total();
        let layout = self.view_layout();
        let start = cmp::min(layout.content_start.as_usize(), total);
        let end = cmp::min(
            layout
                .content_start
                .as_usize()
                .saturating_add(layout.content_rows as usize),
            total,
        );
        // Header rows sit above the first body row but are not a scroll
        // offset, so the ruler still reads Top at the start of the buffer.
        let ruler_top = match self
            .pin_layout()
            .step_content_row_back_from_header(layout.content_start)
        {
            None => 0,
            Some(_) => start,
        };
        let ruler = viewport_ruler(ruler_top, end, total);
        let body_rows = if self.size.height.0 > 0 {
            self.visible_rows(&layout)
        } else {
            Vec::new()
        };
        compose_screen(self.size, self.terminal_bg, body_rows, overlay, bar, &ruler)
    }

    fn pin_layout(&self) -> PinLayout<'_> {
        PinLayout::new(
            &self.lines,
            &self.file_headers,
            content_height(self.size.height),
        )
    }

    fn view_layout(&self) -> ViewLayout {
        let raw = wrapped_row_of_pos(&self.lines, self.pos);
        self.pin_layout().view_layout(raw)
    }

    fn viewport_top_row(&self) -> WrappedRow {
        self.view_layout().content_start
    }

    fn set_top_row(&mut self, row: WrappedRow) {
        let row = self.pin_layout().clamp_top_row(row);
        self.pos = pos_of_wrapped_row(&self.lines, row);
    }

    fn visible_rows(&self, layout: &ViewLayout) -> Vec<FrameRow> {
        let mut rows = Vec::new();
        if layout.pin_rows > 0 {
            if let Some(header) = layout.pin_header {
                let header_start = self.visual_row_of_line(header.start);
                let header_end = header_start.saturating_add(WrappedRow(layout.pin_rows));
                rows = visual_rows_in_range(
                    &self.lines,
                    self.highlight.as_ref(),
                    self.fill_eol,
                    self.terminal_bg,
                    header_start,
                    header_end,
                );
            }
        }
        let content_end = layout
            .content_start
            .saturating_add(WrappedRow(layout.content_rows));
        let content = visual_rows_in_range(
            &self.lines,
            self.highlight.as_ref(),
            self.fill_eol,
            self.terminal_bg,
            layout.content_start,
            content_end,
        );
        rows.extend(content);
        rows
    }

    fn clamp_pos_to_lines(&mut self) {
        if self.lines.is_empty() {
            self.pos = LinePos::default();
            return;
        }
        if self.pos.line >= self.lines.len() {
            self.pos.line = self.lines.len() - 1;
        }
        let len = line_byte_len(&self.lines.lines()[self.pos.line]);
        if self.pos.offset > len {
            self.pos.offset = len;
        }
    }
}
