use std::cmp;

use crate::diff::view::FileHeaderSpan;
use crate::render::wrapped_row::WrappedRow;
use crate::terminal::height::Height;

/// Rows available for command output. The last terminal row is the status bar.
pub(crate) fn content_height(terminal_height: Height) -> u32 {
    terminal_height.0.saturating_sub(1)
}

/// Content rows left in the body after a pinned header of `pin_rows`.
pub(crate) fn content_capacity(body_height: u32, pin_rows: u32) -> u32 {
    body_height.saturating_sub(pin_rows)
}

/// How many of a header's visual rows may be pinned. At least one body
/// row is kept for content when the body has more than one row.
pub(crate) fn pin_row_budget(header_rows: u32, body_height: u32) -> u32 {
    if body_height <= 1 || header_rows == 0 {
        return 0;
    }
    cmp::min(header_rows, body_height - 1)
}

/// Where the viewport's content rows start, and which file header (if
/// any) is pinned above them.
pub(crate) struct ViewLayout {
    pub(crate) content_start: WrappedRow,
    /// Capacity of the content area, in wrapped rows. The drawn slice
    /// may be shorter at the end of the buffer.
    pub(crate) content_rows: u32,
    pub(crate) pin_rows: u32,
    pub(crate) pin_header: Option<FileHeaderSpan>,
}

/// Nvim-style ruler for the viewport: `Top`, `Bot`, or a percent.
/// Always three columns (`Top`, `Bot`, ` 5%`, `50%`) so the mode
/// label to its left does not shift while scrolling.
/// `top` is the first visible row, `end` is one past the last visible
/// row, and `total` is the number of wrapped rows.
pub(crate) fn viewport_ruler(top: usize, end: usize, total: usize) -> String {
    if total == 0 || end >= total {
        return String::from("Bot");
    }
    if top == 0 {
        return String::from("Top");
    }
    let pct = (end as u64 * 100 / total as u64) as u32;
    let pct = cmp::min(cmp::max(pct, 1), 99);
    format!("{pct:>2}%")
}

#[cfg(test)]
mod tests {
    use crate::render::layout::viewport_ruler;

    #[test]
    fn test_viewport_ruler_is_three_columns() {
        assert_eq!("Top", viewport_ruler(0, 1, 10));
        assert_eq!("Bot", viewport_ruler(0, 10, 10));
        assert_eq!("Bot", viewport_ruler(9, 10, 10));
        assert_eq!(" 1%", viewport_ruler(1, 1, 100));
        assert_eq!(" 9%", viewport_ruler(1, 9, 100));
        assert_eq!("50%", viewport_ruler(1, 50, 100));
        assert_eq!("99%", viewport_ruler(1, 99, 100));
    }
}
