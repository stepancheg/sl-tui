use std::io;
use std::io::Write;

use crossterm::cursor::Hide;
use crossterm::cursor::MoveTo;
use crossterm::cursor::Show;
use crossterm::queue;
use crossterm::terminal::Clear;
use crossterm::terminal::ClearType;

use crate::arc_error::ArcResult;
use crate::term::fullscreen::frame::Frame;
use crate::term::fullscreen::frame::FrameCursor;
use crate::term::fullscreen::frame::FrameRow;
use crate::term::span::OSC8_CLOSE;
use crate::term::span::OSC8_OPEN_PREFIX;
use crate::term::span::OSC8_ST;
use crate::term::style::Style;
use crate::term::width::Width;

/// Stateful full-screen frame output.
///
/// Keeps the previous [`Frame`], skips terminal writes when unchanged,
/// and updates only dirty wrap groups when the terminal size is unchanged.
/// Consecutive rows linked by `wraps_to_next` are written as one continuous
/// stream so the terminal soft-wraps them (preserving triple-click selection,
/// copy/paste without hard newlines, and reflow).
pub(crate) struct FrameRenderer {
    prev: Option<Frame>,
}

impl FrameRenderer {
    pub(crate) fn new() -> FrameRenderer {
        FrameRenderer { prev: None }
    }

    /// Drop the cached frame so the next render performs a full clear and repaint.
    pub(crate) fn invalidate(&mut self) {
        self.prev = None;
    }

    pub(crate) fn render(&mut self, out: &mut dyn Write, frame: Frame) -> ArcResult<()> {
        let mut buf = Vec::new();
        match &self.prev {
            Some(prev) if *prev == frame => {
                return Ok(());
            }
            Some(prev) if prev.size == frame.size && prev.rows == frame.rows => {
                write_cursor(&mut buf, &frame)?;
            }
            Some(prev) if prev.size == frame.size => {
                let wrote = write_rows_incremental(&mut buf, prev, &frame)?;
                if wrote || prev.cursor != frame.cursor {
                    write_cursor(&mut buf, &frame)?;
                }
            }
            _ => {
                // Reset SGR, home the cursor, and clear, then paint rows.
                buf.write_all(b"\x1b[0m")?;
                queue!(buf, MoveTo(0, 0), Clear(ClearType::All))?;
                write_rows_full(&mut buf, &frame)?;
                write_cursor(&mut buf, &frame)?;
            }
        }
        if !buf.is_empty() {
            out.write_all(&buf)?;
            out.flush()?;
        }
        self.prev = Some(frame);
        Ok(())
    }
}

fn write_cursor(out: &mut Vec<u8>, frame: &Frame) -> io::Result<()> {
    match frame.cursor {
        FrameCursor::Hidden => {
            queue!(out, Hide)?;
        }
        FrameCursor::At { col, row } => {
            if frame.size.width.0 > 0 && u32::from(col) == frame.size.width.0 {
                if let Some(target) = frame.rows.get(usize::from(row)) {
                    if target.width() == frame.size.width {
                        queue!(out, MoveTo(0, row))?;
                        let mut last_style = Style::PLAIN;
                        let mut open_link: Option<&str> = None;
                        for span in &target.line.spans {
                            write_link_transition(out, &mut open_link, span.link.as_deref())?;
                            write_style_transition(out, &mut last_style, span.style)?;
                            out.write_all(span.content.as_ref().as_str().as_bytes())?;
                        }
                        write_link_transition(out, &mut open_link, None)?;
                        write_style_transition(out, &mut last_style, Style::PLAIN)?;
                        queue!(out, Show)?;
                        return Ok(());
                    }
                }
            }
            queue!(out, MoveTo(col, row), Show)?;
        }
    }
    Ok(())
}

fn rows_equal_at(prev: &[FrameRow], next: &[FrameRow], idx: usize) -> bool {
    match (prev.get(idx), next.get(idx)) {
        (Some(a), Some(b)) => a == b,
        (Some(a), None) => a.is_empty() && !a.wraps_to_next,
        (None, Some(b)) => b.is_empty() && !b.wraps_to_next,
        (None, None) => true,
    }
}

fn write_rows_full(out: &mut Vec<u8>, frame: &Frame) -> io::Result<()> {
    let rows = &frame.rows;
    let mut row_idx = 0usize;
    while row_idx < rows.len() {
        let group_start = row_idx;
        let mut group_end = row_idx;
        while group_end + 1 < rows.len() && rows[group_end].wraps_to_next {
            group_end += 1;
        }
        row_idx = group_end + 1;

        let group = &rows[group_start..=group_end];
        if group.len() == 1 && group[0].is_empty() {
            continue;
        }
        let Ok(y) = u16::try_from(group_start) else {
            break;
        };
        if group_start > 0 {
            queue!(out, MoveTo(0, y))?;
        }
        write_wrap_group(out, group, frame.size.width, false)?;
    }
    Ok(())
}

fn write_rows_incremental(out: &mut Vec<u8>, prev: &Frame, frame: &Frame) -> io::Result<bool> {
    let mut wrote = false;
    let mut row_idx = 0usize;
    while row_idx < frame.rows.len() {
        let group_start = row_idx;
        let mut group_end = row_idx;
        while group_end + 1 < frame.rows.len() && frame.rows[group_end].wraps_to_next {
            group_end += 1;
        }
        row_idx = group_end + 1;

        let dirty = (group_start..=group_end).any(|r| !rows_equal_at(&prev.rows, &frame.rows, r));
        if !dirty {
            continue;
        }

        let group = &frame.rows[group_start..=group_end];
        let Ok(start_y) = u16::try_from(group_start) else {
            break;
        };
        wrote = true;
        if group.len() == 1 && group[0].is_empty() {
            queue!(out, MoveTo(0, start_y))?;
            out.write_all(b"\x1b[0m\x1b[K")?;
            continue;
        }

        // Overwriting a full-width row does not clear an existing terminal
        // wrap flag. Clear the last row of the group first when it was
        // previously wrapped so copy/paste will not join it to the row below.
        let prev_end_wrapped = prev
            .rows
            .get(group_end)
            .map(|row| row.wraps_to_next)
            .unwrap_or(false);
        if prev_end_wrapped {
            if let Ok(end_y) = u16::try_from(group_end) {
                queue!(out, MoveTo(0, end_y))?;
                out.write_all(b"\x1b[0m\x1b[K")?;
            }
            if group_start < group_end {
                queue!(out, MoveTo(0, start_y))?;
            }
        } else {
            queue!(out, MoveTo(0, start_y))?;
        }
        write_wrap_group(out, group, frame.size.width, !prev_end_wrapped)?;
    }

    for r in frame.rows.len()..prev.rows.len() {
        if prev.rows[r].is_empty() && !prev.rows[r].wraps_to_next {
            continue;
        }
        let Ok(y) = u16::try_from(r) else {
            break;
        };
        wrote = true;
        queue!(out, MoveTo(0, y))?;
        out.write_all(b"\x1b[0m\x1b[K")?;
    }
    Ok(wrote)
}

fn write_style_transition(
    out: &mut Vec<u8>,
    last_style: &mut Style,
    next_style: Style,
) -> io::Result<()> {
    if *last_style == next_style {
        return Ok(());
    }
    if next_style == Style::PLAIN {
        out.write_all(b"\x1b[0m")?;
    } else {
        out.write_all(next_style.sgr_sequence().as_bytes())?;
    }
    *last_style = next_style;
    Ok(())
}

fn write_link_transition<'a>(
    out: &mut Vec<u8>,
    open_link: &mut Option<&'a str>,
    next_link: Option<&'a str>,
) -> io::Result<()> {
    if *open_link == next_link {
        return Ok(());
    }
    if open_link.is_some() {
        out.write_all(OSC8_CLOSE)?;
    }
    if let Some(url) = next_link {
        out.write_all(OSC8_OPEN_PREFIX)?;
        out.write_all(url.as_bytes())?;
        out.write_all(OSC8_ST)?;
    }
    *open_link = next_link;
    Ok(())
}

fn write_wrap_group(
    out: &mut Vec<u8>,
    group: &[FrameRow],
    terminal_width: Width,
    erase_eol: bool,
) -> io::Result<()> {
    let mut last_style = Style::PLAIN;
    let mut open_link: Option<&str> = None;
    for row in group {
        for span in &row.line.spans {
            write_link_transition(out, &mut open_link, span.link.as_deref())?;
            write_style_transition(out, &mut last_style, span.style)?;
            out.write_all(span.content.as_ref().as_str().as_bytes())?;
        }
    }
    write_link_transition(out, &mut open_link, None)?;
    let Some(last) = group.last() else {
        return Ok(());
    };
    if let Some(bg) = last.fill_eol {
        if last.width() < terminal_width {
            let fill_style = Style {
                bg: Some(bg),
                ..Style::PLAIN
            };
            write_style_transition(out, &mut last_style, fill_style)?;
            out.write_all(b"\x1b[K")?;
        }
        write_style_transition(out, &mut last_style, Style::PLAIN)?;
    } else {
        write_style_transition(out, &mut last_style, Style::PLAIN)?;
        if erase_eol && last.width() < terminal_width {
            out.write_all(b"\x1b[K")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU16;

    use crate::term::color::TerminalColor;
    use crate::term::fullscreen::frame::Frame;
    use crate::term::fullscreen::frame::FrameCursor;
    use crate::term::fullscreen::frame::FrameRow;
    use crate::term::fullscreen::frame_renderer::FrameRenderer;
    use crate::term::height::Height;
    use crate::term::line::Line;
    use crate::term::size::Size;
    use crate::term::style::Style;
    use crate::term::test_vt::new_parser;
    use crate::term::width::Width;

    fn size(width: u32, height: u32) -> Size {
        Size {
            width: Width(width),
            height: Height(height),
        }
    }

    fn plain_row(text: &str) -> FrameRow {
        FrameRow::plain(Line::sanitize(text))
    }

    fn styled_row(style: Style, text: &str) -> FrameRow {
        FrameRow::plain(Line::from_styled(text, style))
    }

    fn has_clear_all(buf: &[u8]) -> bool {
        buf.windows(4).any(|w| w == b"\x1b[2J")
    }

    fn render_into(
        renderer: &mut FrameRenderer,
        parser: &mut vt100::Parser,
        frame: Frame,
    ) -> Vec<u8> {
        let mut buf = Vec::new();
        renderer.render(&mut buf, frame).unwrap();
        parser.process(&buf);
        buf
    }

    #[test]
    fn test_render_paints_frame_and_hides_cursor() {
        let mut renderer = FrameRenderer::new();
        let mut parser = new_parser(4, 16, 0);
        parser.process(b"stale content\r\nsecond line");

        let frame = Frame {
            size: size(16, 4),
            rows: Vec::from([plain_row("hello"), plain_row("world")]),
            cursor: FrameCursor::Hidden,
        };
        let out = render_into(&mut renderer, &mut parser, frame);

        assert!(!out.is_empty());
        assert!(has_clear_all(&out));
        assert_eq!("hello\nworld", parser.screen().contents());
        assert!(parser.screen().hide_cursor());
    }

    #[test]
    fn test_render_places_visible_cursor_after_contents() {
        let mut renderer = FrameRenderer::new();
        let mut parser = new_parser(4, 16, 0);

        let frame = Frame {
            size: size(16, 4),
            rows: Vec::from([plain_row("line 1"), plain_row("line 2")]),
            cursor: FrameCursor::At { col: 3, row: 1 },
        };
        render_into(&mut renderer, &mut parser, frame);

        assert_eq!("line 1\nline 2", parser.screen().contents());
        assert!(!parser.screen().hide_cursor());
        assert_eq!((1, 3), parser.screen().cursor_position());
    }

    #[test]
    fn test_render_cursor_only_change_preserves_screen() {
        let mut renderer = FrameRenderer::new();
        let mut parser = new_parser(4, 16, 0);
        let rows = Vec::from([plain_row("hello"), plain_row("world")]);

        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(16, 4),
                rows: rows.clone(),
                cursor: FrameCursor::Hidden,
            },
        );
        assert_eq!("hello\nworld", parser.screen().contents());
        assert!(parser.screen().hide_cursor());

        // Add a marker directly to the terminal to verify a cursor-only update
        // does not clear or repaint the screen body.
        parser.process(b"\x1b[4;1Hkeep");

        let show = render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(16, 4),
                rows: rows.clone(),
                cursor: FrameCursor::At { col: 4, row: 1 },
            },
        );
        assert!(!show.is_empty());
        assert_eq!("hello\nworld\n\nkeep", parser.screen().contents());
        assert!(!parser.screen().hide_cursor());
        assert_eq!((1, 4), parser.screen().cursor_position());

        let moved = render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(16, 4),
                rows: rows.clone(),
                cursor: FrameCursor::At { col: 1, row: 0 },
            },
        );
        assert!(!moved.is_empty());
        assert_eq!("hello\nworld\n\nkeep", parser.screen().contents());
        assert!(!parser.screen().hide_cursor());
        assert_eq!((0, 1), parser.screen().cursor_position());

        let hidden = render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(16, 4),
                rows,
                cursor: FrameCursor::Hidden,
            },
        );
        assert!(!hidden.is_empty());
        assert_eq!("hello\nworld\n\nkeep", parser.screen().contents());
        assert!(parser.screen().hide_cursor());
    }

    #[test]
    fn test_render_clears_previous_frame_on_content_change() {
        let mut renderer = FrameRenderer::new();
        let mut parser = new_parser(4, 16, 0);

        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(16, 4),
                rows: Vec::from([
                    plain_row("row zero"),
                    plain_row("row one"),
                    plain_row("row two"),
                ]),
                cursor: FrameCursor::At { col: 7, row: 2 },
            },
        );
        assert_eq!("row zero\nrow one\nrow two", parser.screen().contents());
        assert!(!parser.screen().hide_cursor());
        assert_eq!((2, 7), parser.screen().cursor_position());

        let out = render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(16, 4),
                rows: Vec::from([plain_row("short")]),
                cursor: FrameCursor::Hidden,
            },
        );
        assert!(!has_clear_all(&out));
        assert_eq!("short", parser.screen().contents());
        assert!(parser.screen().hide_cursor());
    }

    #[test]
    fn test_render_preserves_soft_wrap_and_highlights_wrapped_row() {
        let mut renderer = FrameRenderer::new();
        let mut parser = new_parser(4, 10, 0);

        let mut row0 = plain_row("0123456789");
        row0.wraps_to_next = true;
        row0.highlight(TerminalColor::Ansi256(8));
        let row1 = plain_row("abcdefghij");
        let row2 = plain_row("next");

        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 4),
                rows: Vec::from([row0, row1, row2]),
                cursor: FrameCursor::Hidden,
            },
        );

        assert!(parser.screen().row_wrapped(0));
        assert!(!parser.screen().row_wrapped(1));
        assert!(!parser.screen().row_wrapped(2));
        assert_eq!("0123456789abcdefghij\nnext", parser.screen().contents());
        assert_eq!(
            vt100::Color::Idx(8),
            parser.screen().cell(0, 0).unwrap().bgcolor()
        );
        assert_eq!(
            vt100::Color::Idx(8),
            parser.screen().cell(0, 9).unwrap().bgcolor()
        );
        assert_eq!(
            vt100::Color::Default,
            parser.screen().cell(1, 0).unwrap().bgcolor()
        );
    }

    #[test]
    fn test_render_fill_eol_on_short_and_empty_highlighted_rows() {
        let mut renderer = FrameRenderer::new();
        let mut parser = new_parser(3, 10, 0);

        let mut row0 = plain_row("sel");
        row0.highlight(TerminalColor::Ansi256(8));
        let mut row1 = FrameRow::empty();
        row1.highlight(TerminalColor::Ansi256(8));
        let row2 = plain_row("plain");

        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 3),
                rows: Vec::from([row0, row1, row2]),
                cursor: FrameCursor::Hidden,
            },
        );

        assert_eq!("sel\n\nplain", parser.screen().contents());
        assert_eq!(
            vt100::Color::Idx(8),
            parser.screen().cell(0, 0).unwrap().bgcolor()
        );
        assert_eq!(
            vt100::Color::Idx(8),
            parser.screen().cell(0, 9).unwrap().bgcolor()
        );
        assert_eq!(
            vt100::Color::Idx(8),
            parser.screen().cell(1, 0).unwrap().bgcolor()
        );
        assert_eq!(
            vt100::Color::Idx(8),
            parser.screen().cell(1, 9).unwrap().bgcolor()
        );
        assert_eq!(
            vt100::Color::Default,
            parser.screen().cell(2, 0).unwrap().bgcolor()
        );
    }

    #[test]
    fn test_incremental_updates_only_changed_row() {
        let mut renderer = FrameRenderer::new();
        let mut parser = new_parser(4, 16, 0);

        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(16, 4),
                rows: Vec::from([plain_row("row 0"), plain_row("row 1"), plain_row("row 2")]),
                cursor: FrameCursor::Hidden,
            },
        );

        // Overwrite untouched rows directly in the terminal to prove
        // incremental repaint does not rewrite them.
        parser.process(b"\x1b[1;1HKEEP_0\x1b[3;1HKEEP_2");

        let out = render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(16, 4),
                rows: Vec::from([plain_row("row 0"), plain_row("CHANGED"), plain_row("row 2")]),
                cursor: FrameCursor::Hidden,
            },
        );

        assert!(!has_clear_all(&out));
        assert_eq!("KEEP_0\nCHANGED\nKEEP_2", parser.screen().contents());
    }

    #[test]
    fn test_incremental_shorter_row_erases_tail_with_default_bg() {
        let mut renderer = FrameRenderer::new();
        let mut parser = new_parser(2, 10, 0);

        let mut blue_bg = Style::PLAIN;
        blue_bg.bg = Some(TerminalColor::Blue);
        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 2),
                rows: Vec::from([styled_row(blue_bg, "abcdef")]),
                cursor: FrameCursor::Hidden,
            },
        );

        let out = render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 2),
                rows: Vec::from([styled_row(blue_bg, "xy")]),
                cursor: FrameCursor::Hidden,
            },
        );

        assert!(!has_clear_all(&out));
        assert_eq!("xy", parser.screen().contents());
        assert_eq!(
            vt100::Color::Idx(4),
            parser.screen().cell(0, 1).unwrap().bgcolor()
        );
        assert_eq!(
            vt100::Color::Default,
            parser.screen().cell(0, 2).unwrap().bgcolor()
        );
        assert_eq!(
            vt100::Color::Default,
            parser.screen().cell(0, 5).unwrap().bgcolor()
        );
    }

    #[test]
    fn test_incremental_full_width_row_does_not_clobber_last_column() {
        let mut renderer = FrameRenderer::new();
        let mut parser = new_parser(2, 10, 0);

        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 2),
                rows: Vec::from([plain_row("old"), plain_row("status")]),
                cursor: FrameCursor::Hidden,
            },
        );

        let out = render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 2),
                rows: Vec::from([plain_row("0123456789"), plain_row("status")]),
                cursor: FrameCursor::Hidden,
            },
        );

        assert!(!has_clear_all(&out));
        assert_eq!("0123456789\nstatus", parser.screen().contents());
        assert_eq!("9", parser.screen().cell(0, 9).unwrap().contents());
        assert!(!parser.screen().row_wrapped(0));
    }

    #[test]
    fn test_incremental_wrap_group_edit_preserves_wrap_and_untouched_rows() {
        let mut renderer = FrameRenderer::new();
        let mut parser = new_parser(4, 10, 0);

        let mut row0 = plain_row("0123456789");
        row0.wraps_to_next = true;
        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 4),
                rows: Vec::from([
                    row0.clone(),
                    plain_row("abcdefghij"),
                    plain_row("untouched"),
                    plain_row("status"),
                ]),
                cursor: FrameCursor::Hidden,
            },
        );
        assert!(parser.screen().row_wrapped(0));

        parser.process(b"\x1b[3;1HKEEP_ROW_2");

        let out = render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 4),
                rows: Vec::from([
                    row0,
                    plain_row("NEW"),
                    plain_row("untouched"),
                    plain_row("status"),
                ]),
                cursor: FrameCursor::Hidden,
            },
        );

        assert!(!has_clear_all(&out));
        assert!(parser.screen().row_wrapped(0));
        assert!(!parser.screen().row_wrapped(1));
        assert_eq!(
            "0123456789NEW\nKEEP_ROW_2\nstatus",
            parser.screen().contents()
        );
    }

    #[test]
    fn test_incremental_unwrap_clears_wrap_flag_on_full_width_row() {
        let mut renderer = FrameRenderer::new();
        let mut parser = new_parser(3, 10, 0);

        let mut row0 = plain_row("0123456789");
        row0.wraps_to_next = true;
        let mut row1 = plain_row("abcdefghij");
        row1.wraps_to_next = true;
        let row2 = plain_row("klmnopqrst");

        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 3),
                rows: Vec::from([row0.clone(), row1.clone(), row2.clone()]),
                cursor: FrameCursor::Hidden,
            },
        );
        assert!(parser.screen().row_wrapped(0));
        assert!(parser.screen().row_wrapped(1));
        assert!(!parser.screen().row_wrapped(2));

        parser.process(b"\x1b[3;1HKEEP_ROW_2");

        row1.wraps_to_next = false;
        let out = render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 3),
                rows: Vec::from([row0, row1, row2]),
                cursor: FrameCursor::Hidden,
            },
        );

        assert!(!has_clear_all(&out));
        assert!(parser.screen().row_wrapped(0));
        assert!(!parser.screen().row_wrapped(1));
        assert!(!parser.screen().row_wrapped(2));
        assert_eq!(
            "0123456789abcdefghij\nKEEP_ROW_2",
            parser.screen().contents()
        );
    }

    #[test]
    fn test_incremental_unwrap_and_rewrap_update_wrap_flag() {
        let mut renderer = FrameRenderer::new();
        let mut parser = new_parser(2, 10, 0);

        let mut row0 = plain_row("0123456789");
        row0.wraps_to_next = true;
        let row1 = plain_row("abcdefghij");

        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 2),
                rows: Vec::from([row0.clone(), row1.clone()]),
                cursor: FrameCursor::Hidden,
            },
        );
        assert!(parser.screen().row_wrapped(0));
        assert_eq!("0123456789abcdefghij", parser.screen().contents());

        // Clear wrap flag incrementally (e.g. popup menu overlays row 1).
        row0.wraps_to_next = false;
        let out = render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 2),
                rows: Vec::from([row0.clone(), plain_row("menu")]),
                cursor: FrameCursor::Hidden,
            },
        );
        assert!(!has_clear_all(&out));
        assert!(!parser.screen().row_wrapped(0));
        assert_eq!("0123456789\nmenu", parser.screen().contents());

        // Restore wrap flag incrementally (popup menu closes).
        row0.wraps_to_next = true;
        let out = render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 2),
                rows: Vec::from([row0, row1]),
                cursor: FrameCursor::Hidden,
            },
        );
        assert!(!has_clear_all(&out));
        assert!(parser.screen().row_wrapped(0));
        assert_eq!("0123456789abcdefghij", parser.screen().contents());
    }

    #[test]
    fn test_incremental_clears_row_becoming_empty() {
        let mut renderer = FrameRenderer::new();
        let mut parser = new_parser(3, 10, 0);

        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 3),
                rows: Vec::from([plain_row("keep"), plain_row("gone"), plain_row("tail")]),
                cursor: FrameCursor::Hidden,
            },
        );

        parser.process(b"\x1b[1;1HKEEP\x1b[3;1HTAIL");

        let out = render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 3),
                rows: Vec::from([plain_row("keep"), FrameRow::empty(), plain_row("tail")]),
                cursor: FrameCursor::Hidden,
            },
        );

        assert!(!has_clear_all(&out));
        assert_eq!("KEEP\n\nTAIL", parser.screen().contents());
    }

    #[test]
    fn test_render_full_repaint_on_resize() {
        let mut renderer = FrameRenderer::new();
        let mut parser = new_parser(4, 16, 0);

        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(16, 4),
                rows: Vec::from([plain_row("hello")]),
                cursor: FrameCursor::Hidden,
            },
        );

        parser
            .screen_mut()
            .set_size(NonZeroU16::new(4).unwrap(), NonZeroU16::new(10).unwrap());
        let out = render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 4),
                rows: Vec::from([plain_row("hello")]),
                cursor: FrameCursor::Hidden,
            },
        );

        assert!(has_clear_all(&out));
        assert_eq!("hello", parser.screen().contents());
    }

    #[test]
    fn test_incremental_unselecting_fill_eol_clears_background() {
        let mut renderer = FrameRenderer::new();
        let mut parser = new_parser(2, 10, 0);

        let mut row0 = plain_row("sel");
        row0.highlight(TerminalColor::Ansi256(8));
        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 2),
                rows: Vec::from([row0, plain_row("status")]),
                cursor: FrameCursor::Hidden,
            },
        );
        assert_eq!(
            vt100::Color::Idx(8),
            parser.screen().cell(0, 9).unwrap().bgcolor()
        );

        let out = render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 2),
                rows: Vec::from([plain_row("sel"), plain_row("status")]),
                cursor: FrameCursor::Hidden,
            },
        );

        assert!(!has_clear_all(&out));
        assert_eq!("sel\nstatus", parser.screen().contents());
        assert_eq!(
            vt100::Color::Default,
            parser.screen().cell(0, 0).unwrap().bgcolor()
        );
        assert_eq!(
            vt100::Color::Default,
            parser.screen().cell(0, 9).unwrap().bgcolor()
        );
    }

    #[test]
    fn test_incremental_restores_visible_cursor_after_row_edit() {
        let mut renderer = FrameRenderer::new();
        let mut parser = new_parser(3, 12, 0);
        let cursor = FrameCursor::At { col: 5, row: 2 };

        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(12, 3),
                rows: Vec::from([plain_row("row 0"), plain_row("row 1"), plain_row("/find")]),
                cursor,
            },
        );
        assert!(!parser.screen().hide_cursor());
        assert_eq!((2, 5), parser.screen().cursor_position());

        let out = render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(12, 3),
                rows: Vec::from([plain_row("edited"), plain_row("row 1"), plain_row("/find")]),
                cursor,
            },
        );

        assert!(!has_clear_all(&out));
        assert_eq!("edited\nrow 1\n/find", parser.screen().contents());
        assert!(!parser.screen().hide_cursor());
        assert_eq!((2, 5), parser.screen().cursor_position());
    }

    #[test]
    fn test_incremental_wide_char_tail_erased() {
        let mut renderer = FrameRenderer::new();
        let mut parser = new_parser(2, 10, 0);

        let wide_row = plain_row("宽宽宽宽宽");
        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 2),
                rows: Vec::from([wide_row, plain_row("status")]),
                cursor: FrameCursor::Hidden,
            },
        );
        assert_eq!("宽宽宽宽宽\nstatus", parser.screen().contents());

        let out = render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 2),
                rows: Vec::from([plain_row("a"), plain_row("status")]),
                cursor: FrameCursor::Hidden,
            },
        );

        assert!(!has_clear_all(&out));
        assert_eq!("a\nstatus", parser.screen().contents());
    }

    #[test]
    fn test_full_width_highlighted_row_does_not_clobber_last_column() {
        let mut renderer = FrameRenderer::new();
        let mut parser = new_parser(2, 10, 0);

        let mut row0 = plain_row("0123456789");
        row0.highlight(TerminalColor::Ansi256(8));
        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 2),
                rows: Vec::from([row0, plain_row("status")]),
                cursor: FrameCursor::Hidden,
            },
        );

        assert_eq!("0123456789\nstatus", parser.screen().contents());
        assert_eq!("9", parser.screen().cell(0, 9).unwrap().contents());
        assert!(!parser.screen().row_wrapped(0));
    }

    #[test]
    fn test_pending_wrap_cursor_preserves_soft_wrap() {
        let mut renderer = FrameRenderer::new();
        let mut parser = new_parser(3, 10, 0);

        let mut row0 = plain_row("0123456789");
        row0.wraps_to_next = true;
        let row1 = plain_row("abc");

        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 3),
                rows: Vec::from([row0, row1]),
                cursor: FrameCursor::At { col: 10, row: 0 },
            },
        );

        assert!(parser.screen().row_wrapped(0));
        assert_eq!("0123456789abc", parser.screen().contents());
        assert!(!parser.screen().hide_cursor());
        assert_eq!((0, 10), parser.screen().cursor_position());
    }

    #[test]
    fn test_identical_frame_skips_write_and_invalidate_forces_clear() {
        let mut renderer = FrameRenderer::new();
        let mut parser = new_parser(2, 10, 0);
        let frame = Frame {
            size: size(10, 2),
            rows: Vec::from([plain_row("same")]),
            cursor: FrameCursor::At { col: 2, row: 0 },
        };

        let first = render_into(&mut renderer, &mut parser, frame.clone());
        assert!(has_clear_all(&first));
        let second = render_into(&mut renderer, &mut parser, frame.clone());
        assert!(second.is_empty());

        renderer.invalidate();
        let third = render_into(&mut renderer, &mut parser, frame);
        assert!(has_clear_all(&third));
        assert_eq!("same", parser.screen().contents());
        assert_eq!((0, 2), parser.screen().cursor_position());
    }
}
