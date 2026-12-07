use crate::render::cursor::FrameCursor;
use crate::terminal::size::Size;
use crate::terminal::span::Span;
use crate::terminal::width::Width;

/// One visual screen row in a [`Frame`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct FrameRow {
    pub(crate) spans: Vec<Span>,
    /// True when this row auto-wraps directly into the following row
    /// without a newline.
    pub(crate) wraps_to_next: bool,
    /// Erase to the end of this screen row with the active background.
    pub(crate) fill_eol: bool,
}

impl FrameRow {
    pub(crate) fn empty() -> FrameRow {
        FrameRow {
            spans: Vec::new(),
            wraps_to_next: false,
            fill_eol: false,
        }
    }

    pub(crate) fn width(&self) -> Width {
        self.spans.iter().map(Span::width).sum()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.spans.is_empty() && !self.fill_eol
    }
}

/// A finished terminal frame: dimensions, screen rows, and the cursor that follows.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Frame {
    pub(crate) size: Size,
    pub(crate) rows: Vec<FrameRow>,
    pub(crate) cursor: FrameCursor,
}
