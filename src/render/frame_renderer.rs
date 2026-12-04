use std::io;
use std::io::Write;

use crossterm::cursor::MoveTo;
use crossterm::queue;
use crossterm::terminal::Clear;
use crossterm::terminal::ClearType;

use crate::render::frame::Frame;
use crate::render::frame::FrameRow;
use crate::terminal::style::Style;

/// OSC 8 hyperlink closer.
const OSC8_CLOSE: &[u8] = b"\x1b]8;;\x1b\\";

/// Stateful frame output. Keeps the previous frame and skips the
/// terminal write when the new frame equals it. The cursor is written
/// after the frame contents.
pub(crate) struct FrameRenderer {
    prev: Option<Frame>,
}

impl FrameRenderer {
    pub(crate) fn new() -> FrameRenderer {
        FrameRenderer { prev: None }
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
            _ => {
                // Reset SGR, home the cursor, and clear, then paint rows.
                out.write_all(b"\x1b[0m")?;
                queue!(out, MoveTo(0, 0), Clear(ClearType::All))?;
                write_rows(out, &frame.rows)?;
                // Cursor is always the last command.
                frame.cursor.write(out)?;
                out.flush()?;
            }
        }
        self.prev = Some(frame);
        Ok(())
    }
}

fn write_rows(out: &mut impl Write, rows: &[FrameRow]) -> io::Result<()> {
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
        write_wrap_group(out, group)?;
    }
    Ok(())
}

fn write_wrap_group(out: &mut impl Write, group: &[FrameRow]) -> io::Result<()> {
    let mut last_style: Option<Style> = None;
    let mut open_link: Option<&str> = None;
    for (i, row) in group.iter().enumerate() {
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
        let is_last = i + 1 == group.len();
        if row.fill_eol && is_last {
            // Close the link so EL cannot extend an OSC 8 run.
            if open_link.is_some() {
                out.write_all(OSC8_CLOSE)?;
                open_link = None;
            }
            out.write_all(b"\x1b[K")?;
        }
    }
    if open_link.is_some() {
        out.write_all(OSC8_CLOSE)?;
    }
    if last_style != Some(Style::plain()) {
        out.write_all(b"\x1b[0m")?;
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

        render_into(
            &mut renderer,
            &mut parser,
            Frame {
                size: size(16, 4),
                rows: vec![plain_row("short")],
                cursor: FrameCursor::Hidden,
            },
        );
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
}
