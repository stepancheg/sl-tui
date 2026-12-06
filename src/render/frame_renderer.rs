use std::io;
use std::io::Write;

use crossterm::cursor::MoveTo;
use crossterm::queue;
use crossterm::terminal::Clear;
use crossterm::terminal::ClearType;

use crate::render::frame::Frame;
use crate::render::frame::FrameRow;
use crate::terminal::style::Style;
use crate::terminal::width::Width;

/// OSC 8 hyperlink closer.
const OSC8_CLOSE: &[u8] = b"\x1b]8;;\x1b\\";

/// Stateful frame output. Keeps the previous frame, skips the terminal
/// write when unchanged, and updates only changed wrap groups when the
/// terminal size is unchanged. The cursor is written after the contents.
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

    pub(crate) fn render(&mut self, out: &mut impl Write, frame: Frame) -> io::Result<()> {
        match &self.prev {
            Some(prev) if *prev == frame => {
                return Ok(());
            }
            Some(prev) if prev.size == frame.size && prev.rows == frame.rows => {
                frame.cursor.write(out)?;
                out.flush()?;
            }
            Some(prev) if prev.size == frame.size => {
                let wrote = write_rows_incremental(out, prev, &frame)?;
                if wrote || prev.cursor != frame.cursor {
                    frame.cursor.write(out)?;
                    out.flush()?;
                }
            }
            _ => {
                // Reset SGR, home the cursor, and clear, then paint rows.
                out.write_all(b"\x1b[0m")?;
                queue!(out, MoveTo(0, 0), Clear(ClearType::All))?;
                write_rows_full(out, &frame)?;
                // Cursor is always the last command.
                frame.cursor.write(out)?;
                out.flush()?;
            }
        }
        self.prev = Some(frame);
        Ok(())
    }
}

fn rows_equal_at(prev: &[FrameRow], next: &[FrameRow], idx: usize) -> bool {
    match (prev.get(idx), next.get(idx)) {
        (Some(a), Some(b)) => a == b,
        (Some(a), None) => a.is_empty() && !a.wraps_to_next,
        (None, Some(b)) => b.is_empty() && !b.wraps_to_next,
        (None, None) => true,
    }
}

fn write_rows_full(out: &mut impl Write, frame: &Frame) -> io::Result<()> {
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

fn write_rows_incremental(out: &mut impl Write, prev: &Frame, frame: &Frame) -> io::Result<bool> {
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

fn write_wrap_group(
    out: &mut impl Write,
    group: &[FrameRow],
    terminal_width: Width,
    erase_eol: bool,
) -> io::Result<()> {
    let mut last_style: Option<Style> = None;
    let mut open_link: Option<&str> = None;
    for row in group {
        for piece in &row.pieces {
            let piece_link = piece.link.as_deref();
            if open_link != piece_link {
                if open_link.is_some() {
                    out.write_all(OSC8_CLOSE)?;
                }
                if let Some(link) = piece_link {
                    out.write_all(b"\x1b]8;;")?;
                    out.write_all(link.as_bytes())?;
                    out.write_all(b"\x1b\\")?;
                }
                open_link = piece_link;
            }
            if last_style != Some(piece.style) {
                out.write_all(piece.style.sgr_sequence().as_bytes())?;
                last_style = Some(piece.style);
            }
            out.write_all(piece.text.as_bytes())?;
        }
    }
    if open_link.is_some() {
        out.write_all(OSC8_CLOSE)?;
    }
    let Some(last) = group.last() else {
        return Ok(());
    };
    if last.fill_eol {
        out.write_all(b"\x1b[K")?;
        if last_style != Some(Style::plain()) {
            out.write_all(b"\x1b[0m")?;
        }
    } else {
        if last_style != Some(Style::plain()) {
            out.write_all(b"\x1b[0m")?;
        }
        if erase_eol && last.width < terminal_width {
            out.write_all(b"\x1b[K")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU16;

    use vt100::Color;
    use vt100::Parser;

    use crate::render::cursor::FrameCursor;
    use crate::render::frame::Frame;
    use crate::render::frame::FramePiece;
    use crate::render::frame::FrameRow;
    use crate::render::frame_renderer::FrameRenderer;
    use crate::terminal::color::TerminalColor;
    use crate::terminal::height::Height;
    use crate::terminal::size::Size;
    use crate::terminal::style::Style;
    use crate::terminal::width::Width;

    fn vt_parser(rows: u16, cols: u16) -> Parser {
        Parser::new(
            NonZeroU16::new(rows).unwrap(),
            NonZeroU16::new(cols).unwrap(),
            0,
        )
    }

    fn size(width: u32, height: u32) -> Size {
        Size {
            width: Width(width),
            height: Height(height),
        }
    }

    fn plain_row(text: &str) -> FrameRow {
        let mut pieces = Vec::new();
        if !text.is_empty() {
            pieces.push(FramePiece {
                style: Style::plain(),
                text: text.to_owned(),
                link: None,
            });
        }
        FrameRow {
            pieces,
            width: Width(u32::try_from(text.len()).unwrap()),
            wraps_to_next: false,
            fill_eol: false,
        }
    }

    fn has_clear_all(buf: &[u8]) -> bool {
        buf.windows(4).any(|w| w == b"\x1b[2J")
    }

    fn render_into(renderer: &mut FrameRenderer, parser: &mut Parser, frame: Frame) -> Vec<u8> {
        let mut buf = Vec::new();
        renderer.render(&mut buf, frame).unwrap();
        parser.process(&buf);
        buf
    }

    #[test]
    fn test_render_paints_frame_and_hides_cursor() {
        let mut renderer = FrameRenderer::new();
        let mut parser = vt_parser(4, 16);
        parser.process(b"stale content\r\nsecond line");

        let frame = Frame {
            size: size(16, 4),
            rows: vec![plain_row("hello"), plain_row("world")],
            cursor: FrameCursor::Hidden,
        };
        let out = render_into(&mut renderer, &mut parser, frame);

        assert_eq!(false, out.is_empty());
        assert_eq!(true, has_clear_all(&out));
        assert_eq!("hello\nworld", parser.screen().contents());
        assert_eq!(true, parser.screen().hide_cursor());
    }

    #[test]
    fn test_render_places_visible_cursor_after_contents() {
        let mut renderer = FrameRenderer::new();
        let mut parser = vt_parser(4, 16);

        let frame = Frame {
            size: size(16, 4),
            rows: vec![plain_row("line 1"), plain_row("line 2")],
            cursor: FrameCursor::At { col: 3, row: 1 },
        };
        render_into(&mut renderer, &mut parser, frame);

        assert_eq!("line 1\nline 2", parser.screen().contents());
        assert_eq!(false, parser.screen().hide_cursor());
        assert_eq!((1, 3), parser.screen().cursor_position());
    }

    #[test]
    fn test_render_skips_identical_frame() {
        let mut renderer = FrameRenderer::new();
        let mut parser = vt_parser(4, 16);
        let frame = Frame {
            size: size(16, 4),
            rows: vec![plain_row("same")],
            cursor: FrameCursor::At { col: 2, row: 0 },
        };

        let first = render_into(&mut renderer, &mut parser, frame.clone());
        assert_eq!(false, first.is_empty());

        let second = render_into(&mut renderer, &mut parser, frame);
        assert_eq!(true, second.is_empty());
        assert_eq!("same", parser.screen().contents());
        assert_eq!(false, parser.screen().hide_cursor());
        assert_eq!((0, 2), parser.screen().cursor_position());
    }

    #[test]
    fn test_render_cursor_only_change_preserves_screen() {
        let mut renderer = FrameRenderer::new();
        let mut parser = vt_parser(4, 16);
        let rows = vec![plain_row("hello"), plain_row("world")];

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
        assert_eq!(true, parser.screen().hide_cursor());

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
        assert_eq!(false, show.is_empty());
        assert_eq!("hello\nworld\n\nkeep", parser.screen().contents());
        assert_eq!(false, parser.screen().hide_cursor());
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
        assert_eq!(false, moved.is_empty());
        assert_eq!("hello\nworld\n\nkeep", parser.screen().contents());
        assert_eq!(false, parser.screen().hide_cursor());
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
        assert_eq!(false, hidden.is_empty());
        assert_eq!("hello\nworld\n\nkeep", parser.screen().contents());
        assert_eq!(true, parser.screen().hide_cursor());
    }

    #[test]
    fn test_render_clears_previous_frame_on_content_change() {
        let mut renderer = FrameRenderer::new();
        let mut parser = vt_parser(4, 16);

        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(16, 4),
                rows: vec![
                    plain_row("row zero"),
                    plain_row("row one"),
                    plain_row("row two"),
                ],
                cursor: FrameCursor::At { col: 7, row: 2 },
            },
        );
        assert_eq!("row zero\nrow one\nrow two", parser.screen().contents());
        assert_eq!(false, parser.screen().hide_cursor());
        assert_eq!((2, 7), parser.screen().cursor_position());

        let out = render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(16, 4),
                rows: vec![plain_row("short")],
                cursor: FrameCursor::Hidden,
            },
        );
        assert_eq!(false, has_clear_all(&out));
        assert_eq!("short", parser.screen().contents());
        assert_eq!(true, parser.screen().hide_cursor());
    }

    #[test]
    fn test_render_preserves_soft_wrap() {
        let mut renderer = FrameRenderer::new();
        let mut parser = vt_parser(4, 10);

        let mut row0 = plain_row("0123456789");
        row0.wraps_to_next = true;
        let row1 = plain_row("abcdefghij");
        let row2 = plain_row("next");

        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 4),
                rows: vec![row0, row1, row2],
                cursor: FrameCursor::Hidden,
            },
        );

        assert_eq!(true, parser.screen().row_wrapped(0));
        assert_eq!(false, parser.screen().row_wrapped(1));
        assert_eq!(false, parser.screen().row_wrapped(2));
        assert_eq!("0123456789abcdefghij\nnext", parser.screen().contents());
    }

    #[test]
    fn test_render_styled_pieces_and_fill_eol() {
        let mut renderer = FrameRenderer::new();
        let mut parser = vt_parser(3, 10);

        let mut bg_style = Style::plain();
        bg_style.bg = Some(TerminalColor::Ansi256(8));
        let mut row0 = FrameRow {
            pieces: vec![FramePiece {
                style: bg_style,
                text: String::from("sel"),
                link: None,
            }],
            width: Width(3),
            wraps_to_next: false,
            fill_eol: true,
        };
        let row1 = plain_row("plain");

        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 3),
                rows: vec![row0.clone(), row1],
                cursor: FrameCursor::Hidden,
            },
        );

        assert_eq!("sel\nplain", parser.screen().contents());
        assert_eq!(Color::Idx(8), parser.screen().cell(0, 0).unwrap().bgcolor());
        assert_eq!(Color::Idx(8), parser.screen().cell(0, 9).unwrap().bgcolor());
        assert_eq!(
            Color::Default,
            parser.screen().cell(1, 0).unwrap().bgcolor()
        );

        // Sanity check that fill_eol is skipped on a wrapping row.
        row0.pieces[0].text = String::from("0123456789");
        row0.width = Width(10);
        row0.wraps_to_next = true;
        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 3),
                rows: vec![row0, plain_row("tail")],
                cursor: FrameCursor::Hidden,
            },
        );
        assert_eq!(true, parser.screen().row_wrapped(0));
        assert_eq!("0123456789tail", parser.screen().contents());
    }

    #[test]
    fn test_incremental_updates_only_changed_row() {
        let mut renderer = FrameRenderer::new();
        let mut parser = vt_parser(4, 16);

        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(16, 4),
                rows: vec![plain_row("row 0"), plain_row("row 1"), plain_row("row 2")],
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
                rows: vec![plain_row("row 0"), plain_row("CHANGED"), plain_row("row 2")],
                cursor: FrameCursor::Hidden,
            },
        );

        assert_eq!(false, has_clear_all(&out));
        assert_eq!("KEEP_0\nCHANGED\nKEEP_2", parser.screen().contents());
    }

    #[test]
    fn test_incremental_shorter_row_erases_tail_with_default_bg() {
        let mut renderer = FrameRenderer::new();
        let mut parser = vt_parser(2, 10);

        let mut blue_bg = Style::plain();
        blue_bg.bg = Some(TerminalColor::Blue);
        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 2),
                rows: vec![FrameRow {
                    pieces: vec![FramePiece {
                        style: blue_bg,
                        text: String::from("abcdef"),
                        link: None,
                    }],
                    width: Width(6),
                    wraps_to_next: false,
                    fill_eol: false,
                }],
                cursor: FrameCursor::Hidden,
            },
        );

        let out = render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 2),
                rows: vec![FrameRow {
                    pieces: vec![FramePiece {
                        style: blue_bg,
                        text: String::from("xy"),
                        link: None,
                    }],
                    width: Width(2),
                    wraps_to_next: false,
                    fill_eol: false,
                }],
                cursor: FrameCursor::Hidden,
            },
        );

        assert_eq!(false, has_clear_all(&out));
        assert_eq!("xy", parser.screen().contents());
        assert_eq!(Color::Idx(4), parser.screen().cell(0, 1).unwrap().bgcolor());
        assert_eq!(
            Color::Default,
            parser.screen().cell(0, 2).unwrap().bgcolor()
        );
        assert_eq!(
            Color::Default,
            parser.screen().cell(0, 5).unwrap().bgcolor()
        );
    }

    #[test]
    fn test_incremental_full_width_row_does_not_clobber_last_column() {
        let mut renderer = FrameRenderer::new();
        let mut parser = vt_parser(2, 10);

        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 2),
                rows: vec![plain_row("old"), plain_row("status")],
                cursor: FrameCursor::Hidden,
            },
        );

        let out = render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 2),
                rows: vec![plain_row("0123456789"), plain_row("status")],
                cursor: FrameCursor::Hidden,
            },
        );

        assert_eq!(false, has_clear_all(&out));
        assert_eq!("0123456789\nstatus", parser.screen().contents());
        assert_eq!("9", parser.screen().cell(0, 9).unwrap().contents());
        assert_eq!(false, parser.screen().row_wrapped(0));
    }

    #[test]
    fn test_incremental_wrap_group_edit_preserves_wrap_and_untouched_rows() {
        let mut renderer = FrameRenderer::new();
        let mut parser = vt_parser(4, 10);

        let mut row0 = plain_row("0123456789");
        row0.wraps_to_next = true;
        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 4),
                rows: vec![
                    row0.clone(),
                    plain_row("abcdefghij"),
                    plain_row("untouched"),
                    plain_row("status"),
                ],
                cursor: FrameCursor::Hidden,
            },
        );
        assert_eq!(true, parser.screen().row_wrapped(0));

        parser.process(b"\x1b[3;1HKEEP_ROW_2");

        let out = render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 4),
                rows: vec![
                    row0,
                    plain_row("NEW"),
                    plain_row("untouched"),
                    plain_row("status"),
                ],
                cursor: FrameCursor::Hidden,
            },
        );

        assert_eq!(false, has_clear_all(&out));
        assert_eq!(true, parser.screen().row_wrapped(0));
        assert_eq!(false, parser.screen().row_wrapped(1));
        assert_eq!(
            "0123456789NEW\nKEEP_ROW_2\nstatus",
            parser.screen().contents()
        );
    }

    #[test]
    fn test_incremental_unwrap_clears_wrap_flag_on_full_width_row() {
        let mut renderer = FrameRenderer::new();
        let mut parser = vt_parser(3, 10);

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
                rows: vec![row0.clone(), row1.clone(), row2.clone()],
                cursor: FrameCursor::Hidden,
            },
        );
        assert_eq!(true, parser.screen().row_wrapped(0));
        assert_eq!(true, parser.screen().row_wrapped(1));
        assert_eq!(false, parser.screen().row_wrapped(2));

        parser.process(b"\x1b[3;1HKEEP_ROW_2");

        row1.wraps_to_next = false;
        let out = render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 3),
                rows: vec![row0, row1, row2],
                cursor: FrameCursor::Hidden,
            },
        );

        assert_eq!(false, has_clear_all(&out));
        assert_eq!(true, parser.screen().row_wrapped(0));
        assert_eq!(false, parser.screen().row_wrapped(1));
        assert_eq!(false, parser.screen().row_wrapped(2));
        assert_eq!(
            "0123456789abcdefghij\nKEEP_ROW_2",
            parser.screen().contents()
        );
    }

    #[test]
    fn test_incremental_single_row_unwrap_clears_wrap_flag() {
        let mut renderer = FrameRenderer::new();
        let mut parser = vt_parser(2, 10);

        let mut row0 = plain_row("0123456789");
        row0.wraps_to_next = true;
        let row1 = plain_row("abcdefghij");

        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 2),
                rows: vec![row0.clone(), row1.clone()],
                cursor: FrameCursor::Hidden,
            },
        );
        assert_eq!(true, parser.screen().row_wrapped(0));

        row0.wraps_to_next = false;
        let out = render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 2),
                rows: vec![row0, row1],
                cursor: FrameCursor::Hidden,
            },
        );

        assert_eq!(false, has_clear_all(&out));
        assert_eq!(false, parser.screen().row_wrapped(0));
        assert_eq!("0123456789\nabcdefghij", parser.screen().contents());
    }

    #[test]
    fn test_incremental_join_into_wrap_sets_wrap_flag() {
        let mut renderer = FrameRenderer::new();
        let mut parser = vt_parser(2, 10);

        let mut row0 = plain_row("0123456789");
        let row1 = plain_row("abcdefghij");

        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 2),
                rows: vec![row0.clone(), row1.clone()],
                cursor: FrameCursor::Hidden,
            },
        );
        assert_eq!(false, parser.screen().row_wrapped(0));
        assert_eq!("0123456789\nabcdefghij", parser.screen().contents());

        row0.wraps_to_next = true;
        let out = render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 2),
                rows: vec![row0, row1],
                cursor: FrameCursor::Hidden,
            },
        );

        assert_eq!(false, has_clear_all(&out));
        assert_eq!(true, parser.screen().row_wrapped(0));
        assert_eq!("0123456789abcdefghij", parser.screen().contents());
    }

    #[test]
    fn test_incremental_clears_row_becoming_empty() {
        let mut renderer = FrameRenderer::new();
        let mut parser = vt_parser(3, 10);

        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 3),
                rows: vec![plain_row("keep"), plain_row("gone"), plain_row("tail")],
                cursor: FrameCursor::Hidden,
            },
        );

        parser.process(b"\x1b[1;1HKEEP\x1b[3;1HTAIL");

        let out = render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 3),
                rows: vec![plain_row("keep"), FrameRow::empty(), plain_row("tail")],
                cursor: FrameCursor::Hidden,
            },
        );

        assert_eq!(false, has_clear_all(&out));
        assert_eq!("KEEP\n\nTAIL", parser.screen().contents());
    }

    #[test]
    fn test_render_full_repaint_on_resize() {
        let mut renderer = FrameRenderer::new();
        let mut parser = vt_parser(4, 16);

        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(16, 4),
                rows: vec![plain_row("hello")],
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
                rows: vec![plain_row("hello")],
                cursor: FrameCursor::Hidden,
            },
        );

        assert_eq!(true, has_clear_all(&out));
        assert_eq!("hello", parser.screen().contents());
    }

    #[test]
    fn test_incremental_unselecting_fill_eol_clears_background() {
        let mut renderer = FrameRenderer::new();
        let mut parser = vt_parser(2, 10);

        let mut selected = Style::plain();
        selected.bg = Some(TerminalColor::Ansi256(8));
        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 2),
                rows: vec![
                    FrameRow {
                        pieces: vec![FramePiece {
                            style: selected,
                            text: String::from("sel"),
                            link: None,
                        }],
                        width: Width(3),
                        wraps_to_next: false,
                        fill_eol: true,
                    },
                    plain_row("status"),
                ],
                cursor: FrameCursor::Hidden,
            },
        );
        assert_eq!(Color::Idx(8), parser.screen().cell(0, 9).unwrap().bgcolor());

        let out = render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 2),
                rows: vec![plain_row("sel"), plain_row("status")],
                cursor: FrameCursor::Hidden,
            },
        );

        assert_eq!(false, has_clear_all(&out));
        assert_eq!("sel\nstatus", parser.screen().contents());
        assert_eq!(
            Color::Default,
            parser.screen().cell(0, 0).unwrap().bgcolor()
        );
        assert_eq!(
            Color::Default,
            parser.screen().cell(0, 9).unwrap().bgcolor()
        );
    }

    #[test]
    fn test_incremental_restores_visible_cursor_after_row_edit() {
        let mut renderer = FrameRenderer::new();
        let mut parser = vt_parser(3, 12);
        let cursor = FrameCursor::At { col: 5, row: 2 };

        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(12, 3),
                rows: vec![plain_row("row 0"), plain_row("row 1"), plain_row("/find")],
                cursor,
            },
        );
        assert_eq!(false, parser.screen().hide_cursor());
        assert_eq!((2, 5), parser.screen().cursor_position());

        let out = render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(12, 3),
                rows: vec![plain_row("edited"), plain_row("row 1"), plain_row("/find")],
                cursor,
            },
        );

        assert_eq!(false, has_clear_all(&out));
        assert_eq!("edited\nrow 1\n/find", parser.screen().contents());
        assert_eq!(false, parser.screen().hide_cursor());
        assert_eq!((2, 5), parser.screen().cursor_position());
    }

    #[test]
    fn test_incremental_wide_char_tail_erased() {
        let mut renderer = FrameRenderer::new();
        let mut parser = vt_parser(2, 10);

        let wide_row = FrameRow {
            pieces: vec![FramePiece {
                style: Style::plain(),
                text: String::from("宽宽宽宽宽"),
                link: None,
            }],
            width: Width(10),
            wraps_to_next: false,
            fill_eol: false,
        };
        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 2),
                rows: vec![wide_row, plain_row("status")],
                cursor: FrameCursor::Hidden,
            },
        );
        assert_eq!("宽宽宽宽宽\nstatus", parser.screen().contents());

        let out = render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(10, 2),
                rows: vec![plain_row("a"), plain_row("status")],
                cursor: FrameCursor::Hidden,
            },
        );

        assert_eq!(false, has_clear_all(&out));
        assert_eq!("a\nstatus", parser.screen().contents());
    }

    #[test]
    fn test_invalidate_forces_full_repaint() {
        let mut renderer = FrameRenderer::new();
        let mut parser = vt_parser(2, 10);
        let frame = Frame {
            size: size(10, 2),
            rows: vec![plain_row("same")],
            cursor: FrameCursor::Hidden,
        };

        render_into(&mut renderer, &mut parser, frame.clone());
        renderer.invalidate();
        let out = render_into(&mut renderer, &mut parser, frame);
        assert_eq!(true, has_clear_all(&out));
        assert_eq!("same", parser.screen().contents());
    }
}
