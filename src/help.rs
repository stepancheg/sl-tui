use crate::terminal::line::Line;
use crate::terminal::parse::parse_command_output;

const HELP: &str = "\
Mode switch

  d              Diff mode
  t              Smartlog
  s              Diff stat
  r              Run the diff command now
  u              Decrease context
  U              Increase context

In the diff mode list, j/k move, Enter selects, Esc or d returns.
In smartlog, j/k move, Enter opens that commit (or diff -r prev on @).
c opens diff -c and v opens diff -r for that commit (. if it is the top @).
The tree is re-queried on the diff interval; r re-queries now.
PR review and CI status load in the background (GitHub and Origin).
Esc or t returns.
Modes are diff -r ., diff -c ., and diff -r prev
(git: default diff, show HEAD, diff HEAD^).
In the diff stat, j/k move, Enter or s goes to the file, t opens smartlog, Esc returns, q quits.
Untracked files are listed after the stat.

Navigation

  h              Show this help
  :              Command line (:help, :sl, :diff, :show, :goto, :prev, :next)
  q              Quit
  j, Down, Enter Scroll down
  k, Up          Scroll up
  ^e             Scroll down, cursor stays
  ^y             Scroll up, cursor stays
  Space, PgDn    Page down
  PgUp           Page up
  g, Home        Top
  G, End         Bottom
  /              Regex search forward from the top of the screen
  ?              Regex search backward from the bottom of the screen
  n              Repeat search
  N              Repeat search in reverse
  mx             Mark current position as x
  'x             Go to mark x
  -i             Toggle ignore case
  -I             Always ignore case
  ^l             Redraw

q or h closes this page.
In the prompt, Enter searches. Up and Down recall previous searches.
Esc cancels the prompt or clears Pattern not found.
";

pub(crate) fn help_lines() -> Vec<Line> {
    parse_command_output(HELP.as_bytes())
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU16;

    use crate::help::help_lines;
    use crate::render::frame_renderer::FrameRenderer;
    use crate::render::renderer::Renderer;
    use crate::terminal::height::Height;
    use crate::terminal::size::Size;
    use crate::terminal::width::Width;
    use crate::terminal_bg::TerminalBg;

    fn vt_parser(rows: u16, cols: u16) -> vt100::Parser {
        vt100::Parser::new(
            NonZeroU16::new(rows).unwrap(),
            NonZeroU16::new(cols).unwrap(),
            0,
        )
    }

    #[test]
    fn test_help_lists_keys() {
        let text: String = help_lines()
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref().as_str())
                    .collect::<String>()
            })
            .collect::<Vec<String>>()
            .join("\n");
        assert_eq!(true, text.contains("Mode switch"));
        assert_eq!(true, text.contains("Navigation"));
        assert_eq!(true, text.contains("h              Show this help"));
        assert_eq!(
            true,
            text.contains("r              Run the diff command now")
        );
        assert_eq!(true, text.contains("q              Quit"));
        assert_eq!(true, text.contains("q or h closes this page."));
        assert_eq!(
            true,
            text.contains("/              Regex search forward from the top of the screen")
        );
        assert_eq!(
            true,
            text.contains("?              Regex search backward from the bottom of the screen")
        );
        assert_eq!(
            true,
            text.contains("^e             Scroll down, cursor stays")
        );
        assert_eq!(
            true,
            text.contains("^y             Scroll up, cursor stays")
        );
        assert_eq!(true, text.contains("g, Home        Top"));
        assert_eq!(true, text.contains("G, End         Bottom"));
        assert_eq!(true, text.contains("n              Repeat search"));
        assert_eq!(
            true,
            text.contains("mx             Mark current position as x")
        );
        assert_eq!(true, text.contains("'x             Go to mark x"));
        assert_eq!(true, text.contains("s              Diff stat"));
        assert_eq!(true, text.contains("d              Diff mode"));
        assert_eq!(true, text.contains("t              Smartlog"));
        assert_eq!(true, text.contains("u              Decrease context"));
        assert_eq!(true, text.contains("U              Increase context"));
        assert_eq!(true, text.contains("Up and Down recall previous searches."));
        assert_eq!(
            true,
            text.contains("Untracked files are listed after the stat.")
        );
    }

    #[test]
    fn test_help_draws_key_list() {
        let lines = help_lines();
        let cols = u16::try_from(
            lines
                .iter()
                .map(|line| line.width().0)
                .max()
                .unwrap_or(80)
                .max(80),
        )
        .unwrap();
        let rows = u16::try_from(lines.len() + 1).unwrap();
        let size = Size {
            width: Width(u32::from(cols)),
            height: Height(u32::from(rows)),
        };
        let mut renderer = Renderer::new(TerminalBg::Dark, size);
        let mut prev = FrameRenderer::new();
        renderer.set_lines(lines);
        let mut buf = Vec::new();
        renderer.draw(&mut buf, &mut prev).unwrap();
        let mut parser = vt_parser(rows, cols);
        parser.process(&buf);
        assert_eq!(true, parser.screen().contents().contains("Show this help"));
        let mut ruler = String::new();
        for col in (cols - 3)..cols {
            let cell = parser.screen().cell(rows - 1, col).unwrap();
            if cell.has_contents() {
                ruler.push_str(cell.contents());
            }
        }
        assert_eq!("Bot", ruler);
    }
}
