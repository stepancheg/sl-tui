use crossterm::event::KeyEvent;

use crate::search::prompt::Prompt;
use crate::search::prompt::PromptOutcome;

pub(crate) const UNKNOWN_COMMAND_PREFIX: &str = "unknown command: ";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Command {
    Help,
    Prev,
    Next,
}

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

/// Bottom-line `:` command prompt widget.
pub(crate) struct CommandWidget {
    prompt: Prompt,
}

impl CommandWidget {
    pub(crate) fn new() -> CommandWidget {
        CommandWidget {
            prompt: Prompt::with_prefix(':'),
        }
    }

    pub(crate) fn status_label(&self) -> String {
        self.prompt.status_label()
    }

    pub(crate) fn caret_cols(&self) -> u32 {
        self.prompt.caret_cols()
    }

    pub(crate) fn insert_pasted(&mut self, text: &str) -> bool {
        self.prompt.insert_pasted(text)
    }

    pub(crate) fn on_key(&mut self, key: &KeyEvent, history: &[String]) -> PromptOutcome {
        self.prompt.on_key(key, history)
    }

    pub(crate) fn take_input(&mut self) -> String {
        self.prompt.take_query()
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
    use vt100::Parser;

    use crate::command::Command;
    use crate::command::CommandParse;
    use crate::command::CommandWidget;
    use crate::command::parse_command;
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
                widget.on_key(&press(KeyCode::Char(c), KeyModifiers::NONE), &[])
            );
        }
        assert_eq!(":help", widget.status_label());
        assert_eq!(5, widget.caret_cols());

        assert_eq!(
            PromptOutcome::Editing,
            widget.on_key(&press(KeyCode::Left, KeyModifiers::NONE), &[])
        );
        assert_eq!(4, widget.caret_cols());
        assert_eq!(
            PromptOutcome::Editing,
            widget.on_key(&press(KeyCode::Right, KeyModifiers::NONE), &[])
        );
        assert_eq!(5, widget.caret_cols());

        assert_eq!(
            PromptOutcome::Submit,
            widget.on_key(&press(KeyCode::Enter, KeyModifiers::NONE), &[])
        );
        assert_eq!("help", widget.take_input());
    }

    #[test]
    fn test_command_widget_cancel_and_history() {
        let mut widget = CommandWidget::new();
        assert_eq!(
            PromptOutcome::Cancel,
            widget.on_key(&press(KeyCode::Backspace, KeyModifiers::NONE), &[])
        );
        assert_eq!(
            PromptOutcome::Cancel,
            widget.on_key(&press(KeyCode::Esc, KeyModifiers::NONE), &[])
        );

        let history = vec![String::from("help")];
        assert_eq!(
            PromptOutcome::Editing,
            widget.on_key(&press(KeyCode::Up, KeyModifiers::NONE), &history)
        );
        assert_eq!(":help", widget.status_label());
        assert_eq!(5, widget.caret_cols());
    }

    #[test]
    fn test_command_widget_renders_on_status_bar() {
        let size = Size {
            width: Width(14),
            height: Height(3),
        };
        let mut renderer = Renderer::new(TerminalBg::Dark, size);
        let mut frames = FrameRenderer::new();
        renderer.set_lines(parse_command_output(b"a\nb\nc\nd\n"));
        let mut widget = CommandWidget::new();
        widget.insert_pasted("help");
        renderer.set_prompt_status(widget.status_label(), widget.caret_cols());

        let mut buf = Vec::new();
        renderer.draw(&mut buf, &mut frames).unwrap();

        let mut parser = Parser::new(NonZeroU16::new(3).unwrap(), NonZeroU16::new(14).unwrap(), 0);
        parser.process(&buf);
        let mut text = String::new();
        for col in 0..14 {
            let cell = parser.screen().cell(2, col).unwrap();
            if cell.has_contents() {
                text.push_str(cell.contents());
            } else {
                text.push(' ');
            }
        }
        assert_eq!(":help      Top", text.trim_end());
        assert_eq!(false, parser.screen().hide_cursor());
        assert_eq!((2, 5), parser.screen().cursor_position());
    }
}
