use std::num::NonZeroU16;

use crate::diff::parse::parse_diff;
use crate::diff::preamble::CommitPreamble;
use crate::diff::stat::file_list_lines;
use crate::render::bar::StatusBar;
use crate::render::frame_renderer::FrameRenderer;
use crate::render::renderer::Renderer;
use crate::terminal::bg::TerminalBg;
use crate::terminal::color::TerminalColor;
use crate::terminal::height::Height;
use crate::terminal::parse::parse_command_output;
use crate::terminal::size::Size;
use crate::terminal::width::Width;
use crate::theme::NVIM_DARK_GREY1;
use crate::theme::NVIM_DARK_YELLOW;
use crate::theme::NVIM_LIGHT_YELLOW;

fn vt_parser(rows: u16, cols: u16) -> vt100::Parser {
    vt100::Parser::new(
        NonZeroU16::new(rows).unwrap(),
        NonZeroU16::new(cols).unwrap(),
        0,
    )
}

fn vt_color(color: TerminalColor) -> vt100::Color {
    match color {
        TerminalColor::Rgb(r, g, b) => vt100::Color::Rgb(r, g, b),
        _ => vt100::Color::Default,
    }
}

fn size(width: u32, height: u32) -> Size {
    Size {
        width: Width(width),
        height: Height(height),
    }
}

fn draw_screen(input: &[u8], width: u16, height: u16, scroll_downs: u32) -> vt100::Parser {
    let size = size(u32::from(width), u32::from(height));
    let mut renderer = Renderer::new(TerminalBg::Dark, size);
    let mut prev = FrameRenderer::new();
    renderer.set_lines(parse_command_output(input));
    for _ in 0..scroll_downs {
        renderer.scroll_down();
    }
    let mut buf = Vec::new();
    renderer.draw(&mut buf, &mut prev).unwrap();
    let mut parser = vt_parser(height, width);
    parser.process(&buf);
    parser
}

fn row_text(parser: &vt100::Parser, row: u16, width: u16) -> String {
    let mut text = String::new();
    for col in 0..width {
        let Some(cell) = parser.screen().cell(row, col) else {
            break;
        };
        if cell.has_contents() {
            text.push_str(cell.contents());
        } else {
            text.push(' ');
        }
    }
    text.trim_end().to_owned()
}

#[test]
fn test_draw_short_lines() {
    let parser = draw_screen(b"a\nb\nc\n", 10, 5, 0);
    assert_eq!("a", row_text(&parser, 0, 10));
    assert_eq!("b", row_text(&parser, 1, 10));
    assert_eq!("c", row_text(&parser, 2, 10));
    assert_eq!("", row_text(&parser, 3, 10));
    assert_eq!("       Bot", row_text(&parser, 4, 10));
}

#[test]
fn test_draw_limits_to_terminal_height() {
    let parser = draw_screen(b"a\nb\nc\nd\n", 10, 3, 0);
    assert_eq!("a", row_text(&parser, 0, 10));
    assert_eq!("b", row_text(&parser, 1, 10));
    assert_eq!("       Top", row_text(&parser, 2, 10));
}

#[test]
fn test_draw_scroll_down() {
    let parser = draw_screen(b"a\nb\nc\nd\n", 10, 3, 1);
    assert_eq!("b", row_text(&parser, 0, 10));
    assert_eq!("c", row_text(&parser, 1, 10));
    assert_eq!("       75%", row_text(&parser, 2, 10));
}

#[test]
fn test_draw_does_not_write_past_last_line() {
    let parser = draw_screen(b"0123456789abcdefghij\nTAIL\n", 10, 3, 0);
    assert_eq!("0123456789", row_text(&parser, 0, 10));
    assert_eq!("abcdefghij", row_text(&parser, 1, 10));
    assert_eq!("       Top", row_text(&parser, 2, 10));
    assert_eq!(
        true,
        parser.screen().contents().contains("0123456789abcdefghij")
    );
    assert_eq!(false, parser.screen().contents().contains("TAIL"));
}

#[test]
fn test_draw_exact_width_line_then_next() {
    let parser = draw_screen(b"0123456789\nnext\n", 10, 3, 0);
    assert_eq!("0123456789", row_text(&parser, 0, 10));
    assert_eq!("next", row_text(&parser, 1, 10));
    assert_eq!("       Bot", row_text(&parser, 2, 10));
}

#[test]
fn test_draw_blank_line_consumes_a_row() {
    let parser = draw_screen(b"a\n\nb\n", 10, 5, 0);
    assert_eq!("a", row_text(&parser, 0, 10));
    assert_eq!("", row_text(&parser, 1, 10));
    assert_eq!("b", row_text(&parser, 2, 10));
}

#[test]
fn test_wrapped_line_is_emitted_as_one_line() {
    let mut renderer = Renderer::new(TerminalBg::Dark, size(10, 5));
    let mut prev = FrameRenderer::new();
    renderer.set_lines(parse_command_output(b"0123456789abcdefghij"));
    let mut buf = Vec::new();
    renderer.draw(&mut buf, &mut prev).unwrap();
    let text = String::from_utf8_lossy(&buf);
    assert_eq!(true, text.contains("0123456789abcdefghij"));
    let content_at = text.find("0123456789abcdefghij").unwrap();
    let content = &text[content_at..content_at + 20];
    assert_eq!("0123456789abcdefghij", content);
    assert_eq!(false, text.contains('\n'));
    assert_eq!(false, text.contains('\r'));
}

#[test]
fn test_scroll_moves_by_rendered_row() {
    let parser = draw_screen(b"0123456789abcdefghij\nTAIL\n", 10, 3, 1);
    assert_eq!("abcdefghij", row_text(&parser, 0, 10));
    assert_eq!("TAIL", row_text(&parser, 1, 10));
    assert_eq!("       Bot", row_text(&parser, 2, 10));
}

#[test]
fn test_scroll_top_and_bottom() {
    let mut renderer = Renderer::new(TerminalBg::Dark, size(10, 3));
    let mut prev = FrameRenderer::new();
    renderer.set_lines(parse_command_output(b"a\nb\nc\nd\n"));
    renderer.scroll_bottom();
    let mut buf = Vec::new();
    renderer.draw(&mut buf, &mut prev).unwrap();
    let mut parser = vt_parser(3, 10);
    parser.process(&buf);
    assert_eq!("c", row_text(&parser, 0, 10));
    assert_eq!("d", row_text(&parser, 1, 10));
    assert_eq!("       Bot", row_text(&parser, 2, 10));
    renderer.scroll_top();
    buf.clear();
    renderer.draw(&mut buf, &mut prev).unwrap();
    let mut parser = vt_parser(3, 10);
    parser.process(&buf);
    assert_eq!("a", row_text(&parser, 0, 10));
    assert_eq!("b", row_text(&parser, 1, 10));
    assert_eq!("       Top", row_text(&parser, 2, 10));
    renderer.scroll_bottom();
    let saved = renderer.top_pos();
    renderer.scroll_top();
    renderer.scroll_to_pos(saved);
    assert_eq!(saved, renderer.top_pos());
}

#[test]
fn test_scroll_position_follows_text_across_width_change() {
    let mut renderer = Renderer::new(TerminalBg::Dark, size(5, 3));
    let mut prev = FrameRenderer::new();
    // Width 5 wraps "0123456789abcdefghij" into 01234/56789/abcde/fghij.
    renderer.set_lines(parse_command_output(b"0123456789abcdefghij\nWXYZ\n"));
    renderer.scroll_down();
    renderer.scroll_down();
    let mut buf = Vec::new();
    renderer.draw(&mut buf, &mut prev).unwrap();
    let mut parser = vt_parser(3, 5);
    parser.process(&buf);
    assert_eq!("abcde", row_text(&parser, 0, 5));
    // Width 8 wraps that line into 01234567/89abcdef/ghij. Byte 10
    // ('a') sits on "89abcdef". A stale wrapped-row index of 2 would
    // show "ghij" instead.
    buf.clear();
    renderer.update_size(size(8, 3));
    renderer.draw(&mut buf, &mut prev).unwrap();
    let mut parser = vt_parser(3, 8);
    parser.process(&buf);
    assert_eq!("89abcdef", row_text(&parser, 0, 8));
}

#[test]
fn test_scroll_page_down_and_up() {
    let mut renderer = Renderer::new(TerminalBg::Dark, size(10, 3));
    let mut prev = FrameRenderer::new();
    renderer.set_lines(parse_command_output(b"a\nb\nc\nd\ne\nf\n"));
    renderer.scroll_page_down();
    let mut buf = Vec::new();
    renderer.draw(&mut buf, &mut prev).unwrap();
    let mut parser = vt_parser(3, 10);
    parser.process(&buf);
    assert_eq!("c", row_text(&parser, 0, 10));
    assert_eq!("d", row_text(&parser, 1, 10));
    assert_eq!("       66%", row_text(&parser, 2, 10));
    renderer.scroll_page_up();
    buf.clear();
    renderer.draw(&mut buf, &mut prev).unwrap();
    let mut parser = vt_parser(3, 10);
    parser.process(&buf);
    assert_eq!("a", row_text(&parser, 0, 10));
    assert_eq!("b", row_text(&parser, 1, 10));
    assert_eq!("       Top", row_text(&parser, 2, 10));
}

#[test]
fn test_scroll_clamps_to_last_page() {
    let parser = draw_screen(b"a\nb\nc\nd\n", 10, 3, 3);
    assert_eq!("c", row_text(&parser, 0, 10));
    assert_eq!("d", row_text(&parser, 1, 10));
    assert_eq!("       Bot", row_text(&parser, 2, 10));
}

#[test]
fn test_draw_preserves_fg_and_resets() {
    let parser = draw_screen(b"a\x1b[31mred\x1b[0m b", 10, 2, 0);
    assert_eq!("ared b", row_text(&parser, 0, 10));
    let cell = |col: u16| parser.screen().cell(0, col).unwrap();
    assert_eq!(vt100::Color::Default, cell(0).fgcolor());
    assert_eq!(vt100::Color::Idx(1), cell(1).fgcolor());
    assert_eq!(vt100::Color::Idx(1), cell(2).fgcolor());
    assert_eq!(vt100::Color::Idx(1), cell(3).fgcolor());
    assert_eq!(vt100::Color::Default, cell(4).fgcolor());
    assert_eq!(vt100::Color::Default, cell(5).fgcolor());
}

#[test]
fn test_draw_preserves_bold_and_color_across_wrap() {
    let parser = draw_screen(b"\x1b[1;32m0123456789ab", 10, 3, 0);
    assert_eq!("0123456789", row_text(&parser, 0, 10));
    assert_eq!("ab", row_text(&parser, 1, 10));
    let top = parser.screen().cell(0, 0).unwrap();
    assert_eq!(vt100::Color::Idx(2), top.fgcolor());
    assert_eq!(true, top.bold());
    let wrapped = parser.screen().cell(1, 0).unwrap();
    assert_eq!(vt100::Color::Idx(2), wrapped.fgcolor());
    assert_eq!(true, wrapped.bold());
}

#[test]
fn test_draw_skips_when_visible_unchanged() {
    let mut renderer = Renderer::new(TerminalBg::Dark, size(10, 2));
    let mut prev = FrameRenderer::new();
    renderer.set_lines(parse_command_output(b"a\nb\nc\n"));
    let mut buf = Vec::new();
    renderer.draw(&mut buf, &mut prev).unwrap();
    assert_eq!(false, buf.is_empty());
    buf.clear();
    renderer.draw(&mut buf, &mut prev).unwrap();
    assert_eq!(true, buf.is_empty());
}

#[test]
fn test_draw_skips_when_change_is_below_visible_area() {
    let mut renderer = Renderer::new(TerminalBg::Dark, size(10, 3));
    let mut prev = FrameRenderer::new();
    renderer.set_lines(parse_command_output(b"a\nb\nc\n"));
    let mut buf = Vec::new();
    renderer.draw(&mut buf, &mut prev).unwrap();
    buf.clear();
    renderer.set_lines(parse_command_output(b"a\nb\nX\n"));
    renderer.draw(&mut buf, &mut prev).unwrap();
    assert_eq!(true, buf.is_empty());
}

#[test]
fn test_draw_writes_when_visible_area_changes() {
    let mut renderer = Renderer::new(TerminalBg::Dark, size(10, 3));
    let mut prev = FrameRenderer::new();
    renderer.set_lines(parse_command_output(b"a\nb\nc\n"));
    let mut buf = Vec::new();
    renderer.draw(&mut buf, &mut prev).unwrap();
    buf.clear();
    renderer.set_lines(parse_command_output(b"a\nB\nc\n"));
    renderer.draw(&mut buf, &mut prev).unwrap();
    assert_eq!(false, buf.is_empty());
}

#[test]
fn test_redraw_writes_when_visible_unchanged() {
    let mut renderer = Renderer::new(TerminalBg::Dark, size(10, 2));
    let mut prev = FrameRenderer::new();
    renderer.set_lines(parse_command_output(b"a\nb\n"));
    let mut buf = Vec::new();
    renderer.draw(&mut buf, &mut prev).unwrap();
    buf.clear();
    prev.invalidate();
    renderer.draw(&mut buf, &mut prev).unwrap();
    assert_eq!(false, buf.is_empty());
}

#[test]
fn test_draw_skips_when_file_list_rebuilt_unchanged() {
    // A stat-page refresh rebuilds the rows and calls draw. Identical
    // rows must not clear the screen (that drops a text selection).
    let input = b"\
diff --git a/foo b/foo
--- a/foo
+++ b/foo
@@ -1 +1 @@
-a
+b
";
    let output = parse_diff(input);
    let files = output.files();
    let width = Width(40);
    let empty_commit = CommitPreamble::empty();
    let lines = file_list_lines(&files, &[], 0, TerminalBg::Dark, width, &empty_commit);
    let mut renderer = Renderer::new(TerminalBg::Dark, size(40, 10));
    let mut prev = FrameRenderer::new();
    renderer.set_lines(lines);
    let bar = StatusBar {
        left: "Enter: go to file",
        ..StatusBar::EMPTY
    };
    let mut buf = Vec::new();
    renderer.draw_with(&mut buf, &mut prev, bar, &[]).unwrap();
    assert_eq!(false, buf.is_empty());
    buf.clear();
    let again = file_list_lines(&files, &[], 0, TerminalBg::Dark, width, &empty_commit);
    renderer.set_lines(again);
    renderer.draw_with(&mut buf, &mut prev, bar, &[]).unwrap();
    assert_eq!(true, buf.is_empty());
}

#[test]
fn test_search_highlight_sets_bg() {
    let size = size(20, 3);
    let mut renderer = Renderer::new(TerminalBg::Dark, size);
    let mut prev = FrameRenderer::new();
    renderer.set_lines(parse_command_output(b"xxFOOyy\na\x1b[31mFOO\x1b[0mb\n"));
    renderer.set_highlight(Some("FOO".to_owned()), Some((0, 2)), false);
    let mut buf = Vec::new();
    renderer.draw(&mut buf, &mut prev).unwrap();
    let mut parser = vt_parser(3, 20);
    parser.process(&buf);
    assert_eq!("xxFOOyy", row_text(&parser, 0, 20));
    let plain = |col: u16| parser.screen().cell(0, col).unwrap();
    assert_eq!(vt100::Color::Default, plain(0).bgcolor());
    assert_eq!(vt100::Color::Default, plain(1).bgcolor());
    // Dark terminal: current hit is light yellow, other hits are dark yellow.
    assert_eq!(vt_color(NVIM_LIGHT_YELLOW), plain(2).bgcolor());
    assert_eq!(vt_color(NVIM_LIGHT_YELLOW), plain(3).bgcolor());
    assert_eq!(vt_color(NVIM_LIGHT_YELLOW), plain(4).bgcolor());
    assert_eq!(vt_color(NVIM_DARK_GREY1), plain(2).fgcolor());
    assert_eq!(vt100::Color::Default, plain(5).bgcolor());
    // Match that crosses a style boundary, on the next line: "a" + "FOO" + "b".
    let crossed = |col: u16| parser.screen().cell(1, col).unwrap();
    assert_eq!("aFOOb", row_text(&parser, 1, 20));
    assert_eq!(vt100::Color::Default, crossed(0).bgcolor());
    assert_eq!(vt_color(NVIM_DARK_YELLOW), crossed(1).bgcolor());
    assert_eq!(vt_color(NVIM_DARK_YELLOW), crossed(2).bgcolor());
    assert_eq!(vt_color(NVIM_DARK_YELLOW), crossed(3).bgcolor());
    assert_eq!(vt100::Color::Default, crossed(4).bgcolor());
}

#[test]
fn test_draw_preserves_bg() {
    let parser = draw_screen(b"\x1b[44mxy", 10, 2, 0);
    assert_eq!("xy", row_text(&parser, 0, 10));
    assert_eq!(
        vt100::Color::Idx(4),
        parser.screen().cell(0, 0).unwrap().bgcolor()
    );
}

#[test]
fn test_status_bar_end_on_dark_bg() {
    let parser = draw_screen(b"a\n", 10, 3, 0);
    assert_eq!("a", row_text(&parser, 0, 10));
    assert_eq!("", row_text(&parser, 1, 10));
    assert_eq!("       Bot", row_text(&parser, 2, 10));
    let cell = parser.screen().cell(2, 0).unwrap();
    assert_eq!(vt100::Color::Idx(8), cell.bgcolor());
    let pad = parser.screen().cell(2, 9).unwrap();
    assert_eq!(vt100::Color::Idx(8), pad.bgcolor());
}

#[test]
fn test_status_bar_shows_top_when_more_below() {
    let parser = draw_screen(b"a\nb\nc\n", 10, 3, 0);
    assert_eq!("a", row_text(&parser, 0, 10));
    assert_eq!("b", row_text(&parser, 1, 10));
    assert_eq!("       Top", row_text(&parser, 2, 10));
    let cell = parser.screen().cell(2, 0).unwrap();
    assert_eq!(vt100::Color::Idx(8), cell.bgcolor());
}

#[test]
fn test_status_bar_shows_untracked_note() {
    let mut renderer = Renderer::new(TerminalBg::Dark, size(28, 2));
    let mut prev = FrameRenderer::new();
    renderer.set_lines(parse_command_output(b"a\n"));
    let mut buf = Vec::new();
    renderer
        .draw_with(
            &mut buf,
            &mut prev,
            StatusBar {
                note: "3 untracked",
                ..StatusBar::EMPTY
            },
            &[],
        )
        .unwrap();
    let mut parser = vt_parser(2, 28);
    parser.process(&buf);
    // Right-aligned: note, space, ruler. "3 untracked Bot" is 15 cols.
    assert_eq!("             3 untracked Bot", row_text(&parser, 1, 28));
    // A left-hand label stays on the left; the note stays by the ruler.
    buf.clear();
    renderer
        .draw_with(
            &mut buf,
            &mut prev,
            StatusBar {
                left: "context 3",
                note: "3 untracked",
                ..StatusBar::EMPTY
            },
            &[],
        )
        .unwrap();
    let mut parser = vt_parser(2, 28);
    parser.process(&buf);
    assert_eq!("context 3    3 untracked Bot", row_text(&parser, 1, 28));
}

#[test]
fn test_status_bar_shows_diff_mode() {
    let mut renderer = Renderer::new(TerminalBg::Dark, size(40, 2));
    let mut prev = FrameRenderer::new();
    renderer.set_lines(parse_command_output(b"a\n"));
    let bar = StatusBar {
        mode: "diff -c .",
        note: "3 untracked",
        ..StatusBar::EMPTY
    };
    let mut buf = Vec::new();
    renderer.draw_with(&mut buf, &mut prev, bar, &[]).unwrap();
    let mut parser = vt_parser(2, 40);
    parser.process(&buf);
    // mode, note, ruler, right-aligned.
    assert_eq!(
        "               diff -c . 3 untracked Bot",
        row_text(&parser, 1, 40)
    );
    // Narrow: keep the mode, drop the untracked note.
    // "diff -c . Bot" is 13 cols; "diff -c . 3 untracked Bot" is 25.
    renderer.update_size(size(16, 2));
    buf.clear();
    renderer.draw_with(&mut buf, &mut prev, bar, &[]).unwrap();
    let mut parser = vt_parser(2, 16);
    parser.process(&buf);
    assert_eq!("  diff -c .  Bot", row_text(&parser, 1, 16));
}

#[test]
fn test_status_bar_light_grey_on_light_bg() {
    let mut renderer = Renderer::new(TerminalBg::Light, size(10, 2));
    let mut prev = FrameRenderer::new();
    renderer.set_lines(parse_command_output(b"a\n"));
    let mut buf = Vec::new();
    renderer.draw(&mut buf, &mut prev).unwrap();
    let mut parser = vt_parser(2, 10);
    parser.process(&buf);
    assert_eq!("       Bot", row_text(&parser, 1, 10));
    let cell = parser.screen().cell(1, 0).unwrap();
    assert_eq!(vt100::Color::Idx(7), cell.bgcolor());
    let pad = parser.screen().cell(1, 9).unwrap();
    assert_eq!(vt100::Color::Idx(7), pad.bgcolor());
}

#[test]
fn test_status_update_does_not_repaint_body() {
    let size = size(10, 3);
    let mut renderer = Renderer::new(TerminalBg::Dark, size);
    let mut prev = FrameRenderer::new();
    renderer.set_lines(parse_command_output(b"a\nb\nc\nd\n"));
    let mut buf = Vec::new();
    renderer.draw(&mut buf, &mut prev).unwrap();
    assert_eq!(true, buf.windows(4).any(|w| w == b"\x1b[2J"));
    buf.clear();
    renderer
        .draw_with(
            &mut buf,
            &mut prev,
            StatusBar {
                left: "/hi",
                caret: Some(3),
                ..StatusBar::EMPTY
            },
            &[],
        )
        .unwrap();
    assert_eq!(false, buf.is_empty());
    assert_eq!(false, buf.windows(4).any(|w| w == b"\x1b[2J"));
    assert_eq!(true, buf.windows(3).any(|w| w == b"/hi"));
}

#[test]
fn test_draw_writes_when_end_indicator_appears() {
    let mut renderer = Renderer::new(TerminalBg::Dark, size(10, 3));
    let mut prev = FrameRenderer::new();
    renderer.set_lines(parse_command_output(b"a\nb\nc\n"));
    let mut buf = Vec::new();
    renderer.draw(&mut buf, &mut prev).unwrap();
    buf.clear();
    renderer.set_lines(parse_command_output(b"a\nb\n"));
    renderer.draw(&mut buf, &mut prev).unwrap();
    assert_eq!(false, buf.is_empty());
}

fn context_file_diff(name: &str, n: usize) -> String {
    let mut text = format!("diff --git a/{name} b/{name}\n--- a/{name}\n+++ b/{name}\n");
    text.push_str(&format!("@@ -1,{n} +1,{n} @@\n"));
    for i in 0..n {
        text.push_str(&format!(" line{i}\n"));
    }
    text
}

fn draw_diff(input: &[u8], width: u16, height: u16, scroll_downs: u32) -> vt100::Parser {
    let size = size(u32::from(width), u32::from(height));
    let mut renderer = Renderer::new(TerminalBg::Dark, size);
    let mut prev = FrameRenderer::new();
    renderer.set_diff(&parse_diff(input), 3);
    for _ in 0..scroll_downs {
        renderer.scroll_down();
    }
    let mut buf = Vec::new();
    renderer.draw(&mut buf, &mut prev).unwrap();
    let mut parser = vt_parser(height, width);
    parser.process(&buf);
    parser
}

#[test]
fn test_scroll_past_first_header_after_preamble_is_one_step() {
    // A commit message (or any text) above the first file makes
    // that file's header reachable. It must not take two steps:
    // the stop has no previous file to pin, so the view matches
    // the pinned-header body and looks unchanged.
    let mut input = String::from("commit subject\n");
    input.push_str(&context_file_diff("foo", 8));
    let mut renderer = Renderer::new(TerminalBg::Dark, size(40, 8));
    renderer.set_diff(&parse_diff(input.as_bytes()), 3);
    assert_eq!(
        "commit subject",
        renderer.lines()[renderer.top_line_index()].plain_text()
    );
    renderer.scroll_down();
    assert_eq!(
        "@@ -1,8 +1,8 @@",
        renderer.lines()[renderer.top_line_index()].plain_text()
    );
    renderer.scroll_up();
    assert_eq!(
        "commit subject",
        renderer.lines()[renderer.top_line_index()].plain_text()
    );
}

#[test]
fn test_first_header_without_body_after_preamble_is_a_stop() {
    // A mode-only first file has no hunks. Its header is the only
    // row, so Up/Down must stop on it.
    let mut input = String::from("commit subject\n");
    input.push_str("diff --git a/mode b/mode\nold mode 100644\nnew mode 100755\n");
    input.push_str(&context_file_diff("foo", 8));
    let mut renderer = Renderer::new(TerminalBg::Dark, size(40, 8));
    renderer.set_diff(&parse_diff(input.as_bytes()), 3);
    renderer.scroll_down();
    assert_eq!(
        "mode",
        renderer.lines()[renderer.top_line_index()].plain_text()
    );
    renderer.scroll_up();
    assert_eq!(
        "commit subject",
        renderer.lines()[renderer.top_line_index()].plain_text()
    );
}

#[test]
fn test_file_header_not_pinned_at_top() {
    // Height 8 -> 7 body rows. The path header is pinned above the
    // hunk from the first frame; it is not a second copy.
    let input = context_file_diff("foo", 6);
    let parser = draw_diff(input.as_bytes(), 40, 8, 0);
    assert_eq!("foo", row_text(&parser, 0, 40));
    assert_eq!("@@ -1,6 +1,6 @@", row_text(&parser, 1, 40));
    assert_eq!(" line0", row_text(&parser, 2, 40));
    assert_eq!(" line1", row_text(&parser, 3, 40));
    assert_eq!(1, parser.screen().contents().matches("foo").count());
}

#[test]
fn test_scroll_down_shifts_body_by_one_line() {
    // One Down must move the body by one line. The path stays put.
    // The line that was directly under the header leaves, and the
    // line that was at the bottom of the body moves up by one -- no
    // extra line is dropped to make room for the pin.
    // Height 8 -> 7 rows, pin 1, content capacity 6.
    let input = context_file_diff("foo", 12);
    let top = draw_diff(input.as_bytes(), 40, 8, 0);
    assert_eq!("foo", row_text(&top, 0, 40));
    assert_eq!("@@ -1,12 +1,12 @@", row_text(&top, 1, 40));
    assert_eq!(" line0", row_text(&top, 2, 40));
    assert_eq!(" line4", row_text(&top, 6, 40));
    let once = draw_diff(input.as_bytes(), 40, 8, 1);
    assert_eq!("foo", row_text(&once, 0, 40));
    assert_eq!(" line0", row_text(&once, 1, 40));
    assert_eq!(" line1", row_text(&once, 2, 40));
    assert_eq!(" line5", row_text(&once, 6, 40));
    let thrice = draw_diff(input.as_bytes(), 40, 8, 3);
    assert_eq!("foo", row_text(&thrice, 0, 40));
    assert_eq!(" line2", row_text(&thrice, 1, 40));
    assert_eq!(" line3", row_text(&thrice, 2, 40));
}

#[test]
fn test_pinned_header_switches_to_current_file() {
    let mut input = context_file_diff("foo", 20);
    input.push_str(&context_file_diff("bar", 20));
    // foo body is @@ + 20 lines = 21 rows. That many Downs lands on
    // the first body row of bar, with bar's path pinned.
    // 21 Downs land on bar's header: foo is still pinned above it.
    // 22 Downs reach bar's first hunk line and pin bar.
    let parser = draw_diff(input.as_bytes(), 40, 8, 21);
    assert_eq!("foo", row_text(&parser, 0, 40));
    assert_eq!("bar", row_text(&parser, 1, 40));
    let parser = draw_diff(input.as_bytes(), 40, 8, 22);
    assert_eq!("bar", row_text(&parser, 0, 40));
    assert_eq!("@@ -1,20 +1,20 @@", row_text(&parser, 1, 40));
    let parser = draw_diff(input.as_bytes(), 40, 8, 24);
    assert_eq!("bar", row_text(&parser, 0, 40));
    assert_eq!(" line1", row_text(&parser, 1, 40));
    assert_eq!(false, row_text(&parser, 0, 40).contains("foo"));
}

#[test]
fn test_in_flow_header_kept_when_next_file_starts_mid_screen() {
    // Height 8 -> 7 body rows, pin 1, capacity 6.
    // foo: header + @@ + 10 lines = 12 rows (indices 0..11).
    // bar starts at index 12.
    // 10 Downs from the first body row (index 1) lands on foo's
    // last line (index 11). bar's path must appear where its hunks
    // begin, under the pinned foo header.
    let mut input = context_file_diff("foo", 10);
    input.push_str(&context_file_diff("bar", 10));
    let junction = draw_diff(input.as_bytes(), 40, 8, 10);
    assert_eq!("foo", row_text(&junction, 0, 40));
    assert_eq!(" line9", row_text(&junction, 1, 40));
    assert_eq!("bar", row_text(&junction, 2, 40));
    assert_eq!("@@ -1,10 +1,10 @@", row_text(&junction, 3, 40));
    assert_eq!(" line0", row_text(&junction, 4, 40));
    // One more Down lands on bar's header. foo stays pinned (zero
    // of its hunks remain on screen) and bar's path is drawn in
    // flow directly under that pin. @@ moves from row 3 to row 2.
    let on_bar_header = draw_diff(input.as_bytes(), 40, 8, 11);
    assert_eq!("foo", row_text(&on_bar_header, 0, 40));
    assert_eq!("bar", row_text(&on_bar_header, 1, 40));
    assert_eq!("@@ -1,10 +1,10 @@", row_text(&on_bar_header, 2, 40));
    assert_eq!(" line0", row_text(&on_bar_header, 3, 40));
    // The next Down pins bar and shows its hunks under the pin.
    let on_bar = draw_diff(input.as_bytes(), 40, 8, 12);
    assert_eq!("bar", row_text(&on_bar, 0, 40));
    assert_eq!("@@ -1,10 +1,10 @@", row_text(&on_bar, 1, 40));
    assert_eq!(" line0", row_text(&on_bar, 2, 40));
}

#[test]
fn test_set_diff_keeps_file_when_earlier_file_removed() {
    let mut renderer = Renderer::new(TerminalBg::Dark, size(40, 8));
    let mut first = context_file_diff("aaa", 10);
    first.push_str(&context_file_diff("bbb", 10));
    first.push_str(&context_file_diff("ccc", 10));
    renderer.set_diff(&parse_diff(first.as_bytes()), 3);
    renderer.scroll_to_file(2);
    // Move onto a body line inside ccc, not the @@ header.
    renderer.scroll_down();
    renderer.scroll_down();
    let before = renderer.lines()[renderer.top_pos().line].plain_text();
    assert_eq!(" line1", before);
    assert_eq!(Some(2), renderer.current_file_index());

    let mut second = context_file_diff("bbb", 10);
    second.push_str(&context_file_diff("ccc", 10));
    renderer.set_diff(&parse_diff(second.as_bytes()), 3);
    assert_eq!(Some(1), renderer.current_file_index());
    assert_eq!(
        before,
        renderer.lines()[renderer.top_pos().line].plain_text()
    );
}

#[test]
fn test_set_diff_deleted_file_stays_in_slot() {
    let mut renderer = Renderer::new(TerminalBg::Dark, size(40, 8));
    let mut first = context_file_diff("aaa", 10);
    first.push_str(&context_file_diff("bbb", 10));
    first.push_str(&context_file_diff("ccc", 10));
    renderer.set_diff(&parse_diff(first.as_bytes()), 3);
    renderer.scroll_to_file(1);
    renderer.scroll_down();
    renderer.scroll_down();
    assert_eq!(Some(1), renderer.current_file_index());

    // bbb is gone. The slot it occupied is now ccc; land on ccc's header.
    let mut second = context_file_diff("aaa", 10);
    second.push_str(&context_file_diff("ccc", 10));
    renderer.set_diff(&parse_diff(second.as_bytes()), 3);
    assert_eq!(Some(1), renderer.current_file_index());
    assert_eq!(
        "ccc",
        renderer.lines()[renderer.top_pos().line].plain_text()
    );
}

#[test]
fn test_header_with_no_hunks_is_a_scroll_stop() {
    // A mode-only file has a header and no hunks. Down from the
    // previous file must stop on that header rather than skipping it.
    let mut input = context_file_diff("foo", 8);
    input.push_str("diff --git a/mode b/mode\nold mode 100644\nnew mode 100755\n");
    input.push_str(&context_file_diff("bar", 8));
    // Projected rows: foo header+@@+8 = 10 (0..9), mode header
    // alone at row 10, bar after that. min stop is row 1.
    // 8 Downs reach foo's last line (row 9).
    let junction = draw_diff(input.as_bytes(), 40, 8, 8);
    assert_eq!("foo", row_text(&junction, 0, 40));
    assert_eq!(" line7", row_text(&junction, 1, 40));
    assert_eq!("mode", row_text(&junction, 2, 40));
    let on_empty = draw_diff(input.as_bytes(), 40, 8, 9);
    // foo stays pinned with zero hunks on screen; mode's path is
    // the next line. One further Down pins mode (still no hunks)
    // above bar.
    assert_eq!("foo", row_text(&on_empty, 0, 40));
    assert_eq!("mode", row_text(&on_empty, 1, 40));
    assert_eq!("bar", row_text(&on_empty, 2, 40));
    let on_mode_pin = draw_diff(input.as_bytes(), 40, 8, 10);
    assert_eq!("mode", row_text(&on_mode_pin, 0, 40));
    assert_eq!("bar", row_text(&on_mode_pin, 1, 40));
}

#[test]
fn test_scroll_bottom_keeps_last_line_and_file_header() {
    let mut input = context_file_diff("foo", 20);
    input.push_str(&context_file_diff("bar", 20));
    let mut renderer = Renderer::new(TerminalBg::Dark, size(40, 8));
    let mut prev = FrameRenderer::new();
    renderer.set_diff(&parse_diff(input.as_bytes()), 3);
    renderer.scroll_bottom();
    let mut buf = Vec::new();
    renderer.draw(&mut buf, &mut prev).unwrap();
    let mut parser = vt_parser(8, 40);
    parser.process(&buf);
    assert_eq!("bar", row_text(&parser, 0, 40));
    // Pin 1, content capacity 6. Last content row is bar's last line.
    assert_eq!(" line19", row_text(&parser, 6, 40));
    assert_eq!(true, row_text(&parser, 7, 40).ends_with("Bot"));
}

#[test]
fn test_scroll_bottom_long_file_shows_last_lines_under_header() {
    // 30 context lines, last one renamed so the assertion is unique.
    // Counts must match: 29 "lineN" lines plus "last".
    let mut text = String::from("diff --git a/foo b/foo\n--- a/foo\n+++ b/foo\n");
    text.push_str("@@ -1,30 +1,30 @@\n");
    for i in 0..29 {
        text.push_str(&format!(" line{i}\n"));
    }
    text.push_str(" last\n");
    let mut renderer = Renderer::new(TerminalBg::Dark, size(40, 8));
    let mut prev = FrameRenderer::new();
    renderer.set_diff(&parse_diff(text.as_bytes()), 3);
    renderer.scroll_bottom();
    let mut buf = Vec::new();
    renderer.draw(&mut buf, &mut prev).unwrap();
    let mut parser = vt_parser(8, 40);
    parser.process(&buf);
    assert_eq!("foo", row_text(&parser, 0, 40));
    // Pin 1, content capacity 6. Last content row is " last".
    assert_eq!(" last", row_text(&parser, 6, 40));
    assert_eq!(true, row_text(&parser, 7, 40).ends_with("Bot"));
}

#[test]
fn test_pinned_header_keeps_style() {
    let input = context_file_diff("foo", 8);
    let parser = draw_diff(input.as_bytes(), 40, 8, 3);
    assert_eq!("foo", row_text(&parser, 0, 40));
    let cell = parser.screen().cell(0, 0).unwrap();
    assert_eq!(true, cell.bold());
}

#[test]
fn test_non_diff_scroll_bottom_unchanged() {
    let mut renderer = Renderer::new(TerminalBg::Dark, size(10, 3));
    let mut prev = FrameRenderer::new();
    renderer.set_lines(parse_command_output(b"a\nb\nc\nd\ne\nf\n"));
    renderer.scroll_bottom();
    let mut buf = Vec::new();
    renderer.draw(&mut buf, &mut prev).unwrap();
    let mut parser = vt_parser(3, 10);
    parser.process(&buf);
    assert_eq!("e", row_text(&parser, 0, 10));
    assert_eq!("f", row_text(&parser, 1, 10));
    assert_eq!("       Bot", row_text(&parser, 2, 10));
}

#[test]
fn test_ensure_lines_visible_shows_full_range_and_reaches_bot() {
    let mut renderer = Renderer::new(TerminalBg::Dark, size(10, 4));
    let mut prev = FrameRenderer::new();
    // 5 lines, with the last line wrapping onto 2 visual rows (6 rows total).
    // Body height is 3 rows.
    renderer.set_lines(parse_command_output(b"h0\nd0\nh1\nd1\n0123456789tail\n"));
    renderer.ensure_lines_visible(3, 4);
    let mut buf = Vec::new();
    renderer.draw(&mut buf, &mut prev).unwrap();
    let mut parser = vt_parser(4, 10);
    parser.process(&buf);
    assert_eq!("d1", row_text(&parser, 0, 10));
    assert_eq!("0123456789", row_text(&parser, 1, 10));
    assert_eq!("tail", row_text(&parser, 2, 10));
    assert_eq!("       Bot", row_text(&parser, 3, 10));
}
