use std::cmp;

use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyModifiers;

use crate::render::frame::FramePiece;
use crate::render::frame::FrameRow;
use crate::search::prompt::Prompt;
use crate::search::prompt::PromptOutcome;
use crate::terminal::style::Style;
use crate::terminal::width::Width;
use crate::terminal_bg::TerminalBg;
use crate::theme::diff_file_header_style;
use crate::theme::diff_note_style;

pub(crate) const UNKNOWN_COMMAND_PREFIX: &str = "unknown command: ";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Command {
    Help,
    Prev,
    Next,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct CommandSpec {
    name: &'static str,
    description: &'static str,
}

const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        name: "help",
        description: "Show help",
    },
    CommandSpec {
        name: "next",
        description: "Run sl next",
    },
    CommandSpec {
        name: "prev",
        description: "Run sl prev",
    },
];

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum CommandParse {
    Empty,
    Command(Command),
    Unknown(String),
}

pub(crate) fn parse_command(input: &str) -> CommandParse {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return CommandParse::Empty;
    }
    match trimmed {
        "h" | "help" => CommandParse::Command(Command::Help),
        "prev" => CommandParse::Command(Command::Prev),
        "next" => CommandParse::Command(Command::Next),
        other => CommandParse::Unknown(other.to_owned()),
    }
}

/// Bottom-line `:` command prompt widget with prefix-filtered completion.
pub(crate) struct CommandWidget {
    prompt: Prompt,
    /// User-typed prefix used to filter [`COMMANDS`]. Kept while Up/Down
    /// steps through completions so filling the prompt does not collapse the list.
    filter: String,
    /// Selected index into the filtered command list.
    selected: Option<usize>,
}

impl CommandWidget {
    pub(crate) fn new() -> CommandWidget {
        CommandWidget {
            prompt: Prompt::with_prefix(':'),
            filter: String::new(),
            selected: None,
        }
    }

    pub(crate) fn status_label(&self) -> String {
        self.prompt.status_label()
    }

    pub(crate) fn caret_cols(&self) -> u32 {
        self.prompt.caret_cols()
    }

    pub(crate) fn insert_pasted(&mut self, text: &str) -> bool {
        if self.prompt.insert_pasted(text) {
            self.sync_filter_from_prompt();
            true
        } else {
            false
        }
    }

    pub(crate) fn on_key(&mut self, key: &KeyEvent) -> PromptOutcome {
        let plain = !key.modifiers.contains(KeyModifiers::CONTROL)
            && !key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Up if plain => return self.step_selection(false),
            KeyCode::Down | KeyCode::Tab if plain => return self.step_selection(true),
            KeyCode::BackTab if plain => return self.step_selection(false),
            _ => {}
        }
        let before = self.prompt.query().to_owned();
        let outcome = self.prompt.on_key(key, &[]);
        if outcome == PromptOutcome::Editing && self.prompt.query() != before {
            self.sync_filter_from_prompt();
        }
        outcome
    }

    pub(crate) fn take_input(&mut self) -> String {
        self.filter.clear();
        self.selected = None;
        self.prompt.take_query()
    }

    /// Overlay rows for the matching commands, drawn directly above the bottom bar.
    pub(crate) fn completion_rows(
        &self,
        terminal_bg: TerminalBg,
        width: Width,
        max_rows: usize,
    ) -> Vec<FrameRow> {
        if width == Width(0) || max_rows == 0 {
            return Vec::new();
        }
        let matches = self.matching_commands();
        if matches.is_empty() {
            return Vec::new();
        }
        let show_separator = max_rows > 1;
        let item_budget = if show_separator {
            max_rows - 1
        } else {
            max_rows
        };
        let (start, end) = window_around_selection(matches.len(), self.selected, item_budget);
        let visible = &matches[start..end];
        let max_name = visible
            .iter()
            .map(|spec| Width::of_str(spec.name).0)
            .max()
            .unwrap_or(0);

        let mut rows = Vec::new();
        if show_separator {
            rows.push(separator_row(width));
        }
        for (offset, spec) in visible.iter().enumerate() {
            let selected = self.selected == Some(start + offset);
            rows.push(completion_item_row(
                *spec,
                max_name,
                selected,
                terminal_bg,
                width,
            ));
        }
        rows
    }

    fn matching_commands(&self) -> Vec<CommandSpec> {
        COMMANDS
            .iter()
            .copied()
            .filter(|spec| spec.name.starts_with(self.filter.as_str()))
            .collect()
    }

    fn step_selection(&mut self, forward: bool) -> PromptOutcome {
        let matches = self.matching_commands();
        if matches.is_empty() {
            return PromptOutcome::Ignore;
        }
        let next = match self.selected {
            None => {
                if forward {
                    0
                } else {
                    matches.len() - 1
                }
            }
            Some(i) => {
                if forward {
                    if i + 1 < matches.len() { i + 1 } else { 0 }
                } else if i > 0 {
                    i - 1
                } else {
                    matches.len() - 1
                }
            }
        };
        self.selected = Some(next);
        self.prompt.set_query(matches[next].name.to_owned());
        PromptOutcome::Editing
    }

    fn sync_filter_from_prompt(&mut self) {
        self.filter = self.prompt.query().trim_start().to_owned();
        self.selected = None;
    }
}

fn window_around_selection(total: usize, selected: Option<usize>, budget: usize) -> (usize, usize) {
    if total <= budget {
        return (0, total);
    }
    let Some(sel) = selected else {
        return (0, budget);
    };
    let start = if sel < budget {
        0
    } else {
        cmp::min(sel + 1 - budget, total - budget)
    };
    (start, start + budget)
}

fn separator_row(width: Width) -> FrameRow {
    let cols = usize::try_from(width.0).unwrap_or(0);
    let mut pieces = Vec::new();
    pieces.push(FramePiece {
        style: diff_note_style(),
        text: "-".repeat(cols),
        link: None,
    });
    FrameRow {
        pieces,
        width,
        wraps_to_next: false,
        fill_eol: false,
    }
}

fn completion_item_row(
    spec: CommandSpec,
    max_name: u32,
    selected: bool,
    terminal_bg: TerminalBg,
    width: Width,
) -> FrameRow {
    let mut prefix_style = Style::plain();
    let mut name_style = diff_file_header_style();
    let mut desc_style = diff_note_style();
    if selected {
        let bg = Some(terminal_bg.row_highlight());
        prefix_style.bg = bg;
        name_style.bg = bg;
        desc_style.bg = bg;
    }

    let mut pieces = Vec::new();
    let mut used = Width(0);
    push_clipped(
        &mut pieces,
        &mut used,
        width,
        if selected { "> " } else { "  " },
        prefix_style,
    );
    push_clipped(&mut pieces, &mut used, width, spec.name, name_style);
    let name_pad = max_name.saturating_sub(Width::of_str(spec.name).0);
    if name_pad > 0 {
        let spaces = " ".repeat(usize::try_from(name_pad).unwrap_or(0));
        push_clipped(&mut pieces, &mut used, width, &spaces, prefix_style);
    }
    push_clipped(&mut pieces, &mut used, width, "  ", prefix_style);
    push_clipped(&mut pieces, &mut used, width, spec.description, desc_style);

    if selected && used.0 < width.0 {
        let pad = usize::try_from(width.0 - used.0).unwrap_or(0);
        push_clipped(
            &mut pieces,
            &mut used,
            width,
            &" ".repeat(pad),
            prefix_style,
        );
    }

    FrameRow {
        pieces,
        width: used,
        wraps_to_next: false,
        fill_eol: selected,
    }
}

fn push_clipped(
    pieces: &mut Vec<FramePiece>,
    used: &mut Width,
    limit: Width,
    text: &str,
    style: Style,
) {
    if used.0 >= limit.0 || text.is_empty() {
        return;
    }
    let remain = limit.0 - used.0;
    let mut out = String::new();
    let mut taken = 0u32;
    for c in text.chars() {
        let w = Width::of_char(c).0;
        if taken + w > remain {
            break;
        }
        out.push(c);
        taken += w;
    }
    if out.is_empty() {
        return;
    }
    *used += Width(taken);
    match pieces.last_mut() {
        Some(last) if last.style == style && last.link.is_none() => {
            last.text.push_str(&out);
        }
        _ => {
            pieces.push(FramePiece {
                style,
                text: out,
                link: None,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU16;

    use crossterm::event::KeyCode;
    use crossterm::event::KeyEvent;
    use crossterm::event::KeyEventKind;
    use crossterm::event::KeyEventState;
    use crossterm::event::KeyModifiers;
    use vt100::Color;
    use vt100::Parser;

    use crate::command::Command;
    use crate::command::CommandParse;
    use crate::command::CommandWidget;
    use crate::command::parse_command;
    use crate::render::bar::StatusBar;
    use crate::render::frame_renderer::FrameRenderer;
    use crate::render::renderer::Renderer;
    use crate::search::prompt::PromptOutcome;
    use crate::terminal::height::Height;
    use crate::terminal::parse::parse_command_output;
    use crate::terminal::size::Size;
    use crate::terminal::width::Width;
    use crate::terminal_bg::TerminalBg;

    fn press(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent {
            code,
            modifiers,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        }
    }

    fn row_text(parser: &Parser, row: u16, width: u16) -> String {
        let mut text = String::new();
        for col in 0..width {
            let cell = parser.screen().cell(row, col).unwrap();
            if cell.has_contents() {
                text.push_str(cell.contents());
            } else {
                text.push(' ');
            }
        }
        text.trim_end().to_owned()
    }

    #[test]
    fn test_parse_command() {
        assert_eq!(CommandParse::Empty, parse_command(""));
        assert_eq!(CommandParse::Empty, parse_command("   "));
        assert_eq!(CommandParse::Command(Command::Help), parse_command("h"));
        assert_eq!(CommandParse::Command(Command::Help), parse_command("help"));
        assert_eq!(
            CommandParse::Command(Command::Help),
            parse_command("  help  ")
        );
        assert_eq!(CommandParse::Command(Command::Prev), parse_command("prev"));
        assert_eq!(CommandParse::Command(Command::Next), parse_command("next"));
        assert_eq!(
            CommandParse::Unknown(String::from("foo")),
            parse_command("foo")
        );
        assert_eq!(
            CommandParse::Unknown(String::from("help extra")),
            parse_command("help extra")
        );
    }

    #[test]
    fn test_command_widget_editing_and_submit() {
        let mut widget = CommandWidget::new();
        assert_eq!(":", widget.status_label());
        assert_eq!(1, widget.caret_cols());

        for c in ['h', 'e', 'l', 'p'] {
            assert_eq!(
                PromptOutcome::Editing,
                widget.on_key(&press(KeyCode::Char(c), KeyModifiers::NONE))
            );
        }
        assert_eq!(":help", widget.status_label());
        assert_eq!(5, widget.caret_cols());

        assert_eq!(
            PromptOutcome::Editing,
            widget.on_key(&press(KeyCode::Left, KeyModifiers::NONE))
        );
        assert_eq!(4, widget.caret_cols());
        assert_eq!(
            PromptOutcome::Editing,
            widget.on_key(&press(KeyCode::Right, KeyModifiers::NONE))
        );
        assert_eq!(5, widget.caret_cols());

        assert_eq!(
            PromptOutcome::Submit,
            widget.on_key(&press(KeyCode::Enter, KeyModifiers::NONE))
        );
        assert_eq!("help", widget.take_input());
    }

    #[test]
    fn test_command_widget_completion_up_down_and_filter() {
        let mut widget = CommandWidget::new();
        // Open `:`: all 3 commands match.
        let names = |w: &CommandWidget| -> Vec<&'static str> {
            w.matching_commands().into_iter().map(|c| c.name).collect()
        };
        assert_eq!(vec!["help", "next", "prev"], names(&widget));

        // Down selects from top, fills status bar, keeps full list.
        assert_eq!(
            PromptOutcome::Editing,
            widget.on_key(&press(KeyCode::Down, KeyModifiers::NONE))
        );
        assert_eq!(":help", widget.status_label());
        assert_eq!(Some(0), widget.selected);
        assert_eq!(vec!["help", "next", "prev"], names(&widget));

        assert_eq!(
            PromptOutcome::Editing,
            widget.on_key(&press(KeyCode::Down, KeyModifiers::NONE))
        );
        assert_eq!(":next", widget.status_label());
        assert_eq!(Some(1), widget.selected);

        assert_eq!(
            PromptOutcome::Editing,
            widget.on_key(&press(KeyCode::Up, KeyModifiers::NONE))
        );
        assert_eq!(":help", widget.status_label());
        assert_eq!(Some(0), widget.selected);

        // Up from top wraps to bottom (`prev`).
        assert_eq!(
            PromptOutcome::Editing,
            widget.on_key(&press(KeyCode::Up, KeyModifiers::NONE))
        );
        assert_eq!(":prev", widget.status_label());
        assert_eq!(Some(2), widget.selected);

        // Prefix filtering: `:he` filters to only `help`.
        let mut filtered = CommandWidget::new();
        filtered.on_key(&press(KeyCode::Char('h'), KeyModifiers::NONE));
        filtered.on_key(&press(KeyCode::Char('e'), KeyModifiers::NONE));
        assert_eq!(":he", filtered.status_label());
        assert_eq!(vec!["help"], names(&filtered));
        assert_eq!(None, filtered.selected);

        assert_eq!(
            PromptOutcome::Editing,
            filtered.on_key(&press(KeyCode::Up, KeyModifiers::NONE))
        );
        assert_eq!(":help", filtered.status_label());
        assert_eq!(Some(0), filtered.selected);

        // Non-matching prefix hides completions and ignores Up/Down.
        filtered.on_key(&press(KeyCode::Char('z'), KeyModifiers::NONE));
        assert_eq!(Vec::<&str>::new(), names(&filtered));
        assert_eq!(
            PromptOutcome::Ignore,
            filtered.on_key(&press(KeyCode::Down, KeyModifiers::NONE))
        );
    }

    #[test]
    fn test_command_widget_cancel() {
        let mut widget = CommandWidget::new();
        assert_eq!(
            PromptOutcome::Cancel,
            widget.on_key(&press(KeyCode::Backspace, KeyModifiers::NONE))
        );
        assert_eq!(
            PromptOutcome::Cancel,
            widget.on_key(&press(KeyCode::Esc, KeyModifiers::NONE))
        );
    }

    #[test]
    fn test_command_widget_renders_completion_above_bar() {
        let size = Size {
            width: Width(24),
            height: Height(7),
        };
        let mut renderer = Renderer::new(TerminalBg::Dark, size);
        let mut frames = FrameRenderer::new();
        renderer.set_lines(parse_command_output(b"line 0\nline 1\nline 2\nline 3\n"));
        let mut widget = CommandWidget::new();
        widget.on_key(&press(KeyCode::Down, KeyModifiers::NONE));
        let label = widget.status_label();
        let overlay = widget.completion_rows(TerminalBg::Dark, size.width, 6);

        let mut buf = Vec::new();
        renderer
            .draw_with(
                &mut buf,
                &mut frames,
                StatusBar {
                    left: &label,
                    caret: Some(widget.caret_cols()),
                    ..StatusBar::EMPTY
                },
                &overlay,
            )
            .unwrap();

        let mut parser = Parser::new(NonZeroU16::new(7).unwrap(), NonZeroU16::new(24).unwrap(), 0);
        parser.process(&buf);
        assert_eq!("line 0", row_text(&parser, 0, 24));
        assert_eq!("line 1", row_text(&parser, 1, 24));
        assert_eq!("------------------------", row_text(&parser, 2, 24));
        assert_eq!("> help  Show help", row_text(&parser, 3, 24));
        assert_eq!("  next  Run sl next", row_text(&parser, 4, 24));
        assert_eq!("  prev  Run sl prev", row_text(&parser, 5, 24));
        assert_eq!(":help                Bot", row_text(&parser, 6, 24));
        assert_eq!(Color::Idx(8), parser.screen().cell(3, 0).unwrap().bgcolor());
        assert_eq!(
            Color::Default,
            parser.screen().cell(4, 0).unwrap().bgcolor()
        );
        assert_eq!(false, parser.screen().hide_cursor());
        assert_eq!((6, 5), parser.screen().cursor_position());

        // Filtering to `:he` shrinks the overlay and restores body lines.
        let mut filtered = CommandWidget::new();
        filtered.insert_pasted("he");
        let label = filtered.status_label();
        let overlay = filtered.completion_rows(TerminalBg::Dark, size.width, 6);
        buf.clear();
        renderer
            .draw_with(
                &mut buf,
                &mut frames,
                StatusBar {
                    left: &label,
                    caret: Some(filtered.caret_cols()),
                    ..StatusBar::EMPTY
                },
                &overlay,
            )
            .unwrap();
        parser.process(&buf);
        assert_eq!("line 0", row_text(&parser, 0, 24));
        assert_eq!("line 1", row_text(&parser, 1, 24));
        assert_eq!("line 2", row_text(&parser, 2, 24));
        assert_eq!("line 3", row_text(&parser, 3, 24));
        assert_eq!("------------------------", row_text(&parser, 4, 24));
        assert_eq!("  help  Show help", row_text(&parser, 5, 24));
        assert_eq!(":he                  Bot", row_text(&parser, 6, 24));
    }
}
