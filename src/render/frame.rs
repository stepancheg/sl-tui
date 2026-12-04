use crate::render::cursor::FrameCursor;
use crate::terminal::size::Size;
use crate::terminal::style::Style;
use crate::terminal::width::Width;

/// A styled run of text (and optional OSC 8 hyperlink) within a [`FrameRow`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct FramePiece {
    pub(crate) style: Style,
    pub(crate) text: String,
    pub(crate) link: Option<String>,
}

/// One visual screen row in a [`Frame`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct FrameRow {
    pub(crate) pieces: Vec<FramePiece>,
    pub(crate) width: Width,
    /// True when this row auto-wraps directly into the following row
    /// without a newline.
    pub(crate) wraps_to_next: bool,
    /// Erase to the end of this screen row with the active background.
    pub(crate) fill_eol: bool,
}

impl FrameRow {
    pub(crate) fn empty() -> FrameRow {
        FrameRow {
            pieces: Vec::new(),
            width: Width(0),
            wraps_to_next: false,
            fill_eol: false,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.pieces.is_empty() && !self.fill_eol
    }
}

/// A finished terminal frame: dimensions, screen rows, and the cursor that follows.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Frame {
    pub(crate) size: Size,
    pub(crate) rows: Vec<FrameRow>,
    pub(crate) cursor: FrameCursor,
}
