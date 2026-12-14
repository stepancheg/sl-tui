use crate::command::spec::command_names;
use crate::term::line::Line;
use crate::term::parse::parse_command_output;

const HELP: &str = "\
Mode switch

  t              Smartlog
  s              Diff stat
  :              Command line ({COMMANDS})
  h              Toggle help

General

  r              Refresh now
  q              Quit (or close help)
  ^l             Redraw

Navigation

  j, Down        Scroll or move down
  k, Up          Scroll or move up
  ^e             Scroll down, cursor stays
  ^y             Scroll up, cursor stays
  Space, PgDn    Page down
  PgUp           Page up
  g, Home        Top
  G, End         Bottom

Diff

  u              Decrease context
  U              Increase context
  Enter          Scroll down
  /              Regex search forward from the top of the screen
  ?              Regex search backward from the bottom of the screen
  n              Repeat search
  N              Repeat search in reverse
  mx             Mark current position as x
  'x             Go to mark x
  -i             Toggle ignore case
  -I             Always ignore case

Diff stat (s)

  j, k           Select file (untracked files follow the stat)
  H, M, L        Select top / middle / bottom file on page
  Enter, s       Jump to file in diff
  t              Open smartlog
  Esc            Return

Smartlog (t)

  j, k           Select commit
  H, M, L        Select top / middle / bottom commit on page
  @              Select current commit (@)
  Enter          Open commit (diff -r prev on @)
  c              Open diff -c for commit (. on @)
  v              Open diff -r for commit (. on @)
  r              Re-query tree now (auto-refreshes on interval)
  Esc, t         Return

Search prompt (/, ?)

  Enter          Run search
  Up, Down       Recall search history
  Esc            Cancel prompt or clear Pattern not found

Command line (:)

  Tab            Complete command
  Up, Down       Select completion
  Enter          Apply completion or run command
  !              Run shell command (at empty prompt)
  Esc            Cancel
";

pub(crate) fn help_lines() -> Vec<Line> {
    let commands = command_names()
        .map(|name| format!(":{name}"))
        .collect::<Vec<String>>()
        .join(", ");
    let text = HELP.replace("{COMMANDS}", &commands);
    parse_command_output(text.as_bytes())
}

#[cfg(test)]
mod tests {
    use std::cmp;

    use crate::command::spec::command_names;
    use crate::help::help_lines;
    use crate::render::renderer::Renderer;
    use crate::term::bg::TerminalBg;
    use crate::term::fullscreen::frame_renderer::FrameRenderer;
    use crate::term::height::Height;
    use crate::term::size::Size;
    use crate::term::test_vt::new_parser;
    use crate::term::width::Width;

    fn vt_parser(rows: u16, cols: u16) -> vt100::Parser {
        new_parser(rows, cols, 0)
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
        assert_eq!(true, text.contains("General"));
        assert_eq!(true, text.contains("Navigation"));
        assert_eq!(true, text.contains("Diff\n"));
        assert_eq!(true, text.contains("Smartlog (t)"));
        assert_eq!(true, text.contains("Diff stat (s)"));
        assert_eq!(true, text.contains("Search prompt (/, ?)"));
        assert_eq!(true, text.contains("Command line (:)"));
        assert_eq!(true, text.contains("h              Toggle help"));
        assert_eq!(true, text.contains("r              Refresh now"));
        assert_eq!(
            true,
            text.contains("\n  q              Quit (or close help)\n")
        );
        assert_eq!(true, text.contains("^l             Redraw"));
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
        assert_eq!(true, text.contains("t              Smartlog"));
        assert_eq!(true, text.contains("u              Decrease context"));
        assert_eq!(true, text.contains("U              Increase context"));
        assert_eq!(true, text.contains("Up, Down       Recall search history"));
        assert_eq!(true, text.contains("Tab            Complete command"));
        assert_eq!(
            true,
            text.contains("!              Run shell command (at empty prompt)")
        );
        assert_eq!(
            true,
            text.contains("Select file (untracked files follow the stat)")
        );
        assert_eq!(
            true,
            text.contains("H, M, L        Select top / middle / bottom file on page")
        );
        assert_eq!(
            true,
            text.contains("H, M, L        Select top / middle / bottom commit on page")
        );
        assert_eq!(
            true,
            text.contains("@              Select current commit (@)")
        );
        let command_line = text
            .lines()
            .find(|line| line.contains("Command line ("))
            .unwrap();
        for name in command_names() {
            assert_eq!(true, command_line.contains(&format!(":{name}")));
        }
    }

    #[test]
    fn test_help_draws_key_list() {
        let lines = help_lines();
        let cols = u16::try_from(cmp::max(
            lines.iter().map(|line| line.width().0).max().unwrap_or(80),
            80,
        ))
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
        assert_eq!(true, parser.screen().contents().contains("Toggle help"));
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
