use crate::term::color::TerminalColor;
use crate::term::line::Line;
use crate::term::size::Size;
use crate::term::width::Width;

/// Where the terminal cursor sits after a full-screen frame is painted.
/// Always applied after the frame contents.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FrameCursor {
    Hidden,
    /// 0-based column and row. `col` may equal `size.width.0` for pending-wrap.
    At {
        col: u16,
        row: u16,
    },
}

/// One visual screen row in a [`Frame`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct FrameRow {
    pub(crate) line: Line,
    /// True when this row auto-wraps directly into the following row
    /// without a newline or cursor move.
    pub(crate) wraps_to_next: bool,
    /// Erase to the end of this screen row with this background color.
    pub(crate) fill_eol: Option<TerminalColor>,
}

impl FrameRow {
    pub(crate) fn empty() -> FrameRow {
        FrameRow {
            line: Line::default(),
            wraps_to_next: false,
            fill_eol: None,
        }
    }

    pub(crate) fn plain(line: Line) -> FrameRow {
        FrameRow {
            line,
            wraps_to_next: false,
            fill_eol: None,
        }
    }

    pub(crate) fn width(&self) -> Width {
        self.line.width()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.line.spans.is_empty() && self.fill_eol.is_none()
    }

    /// Highlight this row with `bg` across its spans and to the end of the row.
    #[cfg_attr(not(test), expect(dead_code))]
    pub(crate) fn highlight(&mut self, bg: TerminalColor) {
        for span in &mut self.line.spans {
            span.style.bg = Some(bg);
        }
        self.fill_eol = Some(bg);
    }
}

/// A finished full-screen terminal frame: dimensions, screen rows, and cursor.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Frame {
    pub(crate) size: Size,
    pub(crate) rows: Vec<FrameRow>,
    pub(crate) cursor: FrameCursor,
}
