use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyModifiers;

use crate::command::overlay::command_help_rows;
use crate::command::overlay::completion_list_rows;
use crate::command::spec::COMMANDS;
use crate::command::spec::CommandSpec;
use crate::command::spec::resolve_command_name;
use crate::render::frame::FrameRow;
use crate::search::prompt::Prompt;
use crate::search::prompt::PromptOutcome;
use crate::terminal::bg::TerminalBg;
use crate::terminal::width::Width;

/// Bottom-line `:` command prompt widget with prefix-filtered completion.
pub(crate) struct CommandWidget {
    prompt: Prompt,
    /// Selected index into the filtered command list.
    selected: Option<usize>,
}

impl CommandWidget {
    pub(crate) fn new() -> CommandWidget {
        CommandWidget {
            prompt: Prompt::new(':'),
            selected: None,
        }
    }

    pub(crate) fn status_label(&self) -> String {
        self.prompt.status_label()
    }

    pub(crate) fn is_shell(&self) -> bool {
        self.prompt.prefix() == '!'
    }

    pub(crate) fn caret_cols(&self) -> u32 {
        self.prompt.caret_cols()
    }

    pub(crate) fn insert_pasted(&mut self, text: &str) -> bool {
        if !self.is_shell() && self.prompt.query().is_empty() {
            let trimmed = text.trim_start_matches(char::is_control);
            if let Some(rest) = trimmed.strip_prefix('!') {
                self.prompt.set_prefix('!');
                self.selected = None;
                let _ = self.prompt.insert_pasted(rest);
                return true;
            }
        }
        if self.prompt.insert_pasted(text) {
            self.selected = None;
            true
        } else {
            false
        }
    }

    pub(crate) fn on_key(&mut self, key: &KeyEvent) -> PromptOutcome {
        let plain = !key.modifiers.contains(KeyModifiers::CONTROL)
            && !key.modifiers.contains(KeyModifiers::ALT);
        if self.is_shell() {
            if key.code == KeyCode::Backspace && self.prompt.query().is_empty() {
                self.prompt.set_prefix(':');
                return PromptOutcome::Editing;
            }
            return self.prompt.on_key(key, &[]);
        }
        if plain && key.code == KeyCode::Char('!') && self.prompt.query().is_empty() {
            self.prompt.set_prefix('!');
            self.selected = None;
            return PromptOutcome::Editing;
        }
        match key.code {
            KeyCode::Up if plain => return self.step_selection(false),
            KeyCode::Down if plain => return self.step_selection(true),
            KeyCode::Tab if plain => return self.complete_tab(),
            KeyCode::Enter if plain => {
                if self.apply_selected() {
                    return PromptOutcome::Editing;
                }
            }
            _ => {}
        }
        let before = self.prompt.query().to_owned();
        let outcome = self.prompt.on_key(key, &[]);
        if outcome == PromptOutcome::Editing && self.prompt.query() != before {
            self.selected = None;
        }
        outcome
    }

    fn apply_selected(&mut self) -> bool {
        let Some(idx) = self.selected else {
            return false;
        };
        let matches = self.matching_commands();
        self.selected = None;
        let Some(spec) = matches.get(idx) else {
            return false;
        };
        self.prompt.set_query(spec.name.to_owned());
        true
    }

    fn complete_tab(&mut self) -> PromptOutcome {
        if self.apply_selected() {
            return PromptOutcome::Editing;
        }
        let matches = self.matching_commands();
        let names: Vec<&str> = matches.iter().map(|spec| spec.name).collect();
        let prefix = longest_common_prefix(&names);
        if prefix.is_empty() || prefix == self.prompt.query() {
            return PromptOutcome::Ignore;
        }
        self.prompt.set_query(prefix.to_owned());
        PromptOutcome::Editing
    }

    pub(crate) fn take_input(&mut self) -> String {
        self.selected = None;
        self.prompt.take_query()
    }

    /// Overlay rows for matching commands or flag help, drawn directly above the bottom bar.
    pub(crate) fn completion_rows(
        &self,
        terminal_bg: TerminalBg,
        width: Width,
        max_rows: usize,
    ) -> Vec<FrameRow> {
        if self.is_shell() || width == Width(0) || max_rows == 0 {
            return Vec::new();
        }
        if let Some(spec) = self.active_command_for_args() {
            return command_help_rows(spec, terminal_bg, width, max_rows);
        }
        let matches = self.matching_commands();
        if matches.is_empty() {
            return Vec::new();
        }
        completion_list_rows(&matches, self.selected, terminal_bg, width, max_rows)
    }

    fn active_command_for_args(&self) -> Option<CommandSpec> {
        let trimmed = self.prompt.query().trim_start();
        let sep = trimmed.find(char::is_whitespace)?;
        let name = &trimmed[..sep];
        let resolved = resolve_command_name(name);
        COMMANDS.iter().copied().find(|spec| spec.name == resolved)
    }

    fn matching_commands(&self) -> Vec<CommandSpec> {
        let prefix = self.prompt.query().trim_start();
        COMMANDS
            .iter()
            .copied()
            .filter(|spec| spec.name.starts_with(prefix))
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
        PromptOutcome::Editing
    }
}

fn longest_common_prefix<'a>(items: &[&'a str]) -> &'a str {
    let Some(&first) = items.first() else {
        return "";
    };
    let mut len = first.len();
    for &item in &items[1..] {
        let mut common = 0usize;
        for (a, b) in first[..len].chars().zip(item.chars()) {
            if a != b {
                break;
            }
            common += a.len_utf8();
        }
        len = common;
        if len == 0 {
            break;
        }
    }
    &first[..len]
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

    use crate::command::widget::CommandWidget;
    use crate::command::widget::longest_common_prefix;
    use crate::render::bar::StatusBar;
    use crate::render::frame_renderer::FrameRenderer;
    use crate::render::renderer::Renderer;
    use crate::search::prompt::PromptOutcome;
    use crate::terminal::bg::TerminalBg;
    use crate::terminal::height::Height;
    use crate::terminal::parse::parse_command_output;
    use crate::terminal::size::Size;
    use crate::terminal::width::Width;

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
        // Open `:`: all 10 commands match.
        let names = |w: &CommandWidget| -> Vec<&'static str> {
            w.matching_commands().into_iter().map(|c| c.name).collect()
        };
        assert_eq!(
            vec![
                "addrm", "context", "diff", "goto", "help", "land", "next", "prev", "show", "sl"
            ],
            names(&widget)
        );

        // Down moves completion cursor without editing the command line.
        assert_eq!(
            PromptOutcome::Editing,
            widget.on_key(&press(KeyCode::Down, KeyModifiers::NONE))
        );
        assert_eq!(":", widget.status_label());
        assert_eq!(Some(0), widget.selected);
        assert_eq!(
            vec![
                "addrm", "context", "diff", "goto", "help", "land", "next", "prev", "show", "sl"
            ],
            names(&widget)
        );

        assert_eq!(
            PromptOutcome::Editing,
            widget.on_key(&press(KeyCode::Down, KeyModifiers::NONE))
        );
        assert_eq!(":", widget.status_label());
        assert_eq!(Some(1), widget.selected);

        assert_eq!(
            PromptOutcome::Editing,
            widget.on_key(&press(KeyCode::Up, KeyModifiers::NONE))
        );
        assert_eq!(":", widget.status_label());
        assert_eq!(Some(0), widget.selected);

        // Up from top wraps to bottom (`sl`).
        assert_eq!(
            PromptOutcome::Editing,
            widget.on_key(&press(KeyCode::Up, KeyModifiers::NONE))
        );
        assert_eq!(":", widget.status_label());
        assert_eq!(Some(9), widget.selected);

        // Enter populates the command line with the selected command, then a
        // second Enter submits it.
        assert_eq!(
            PromptOutcome::Editing,
            widget.on_key(&press(KeyCode::Enter, KeyModifiers::NONE))
        );
        assert_eq!(":sl", widget.status_label());
        assert_eq!(None, widget.selected);
        assert_eq!(
            PromptOutcome::Submit,
            widget.on_key(&press(KeyCode::Enter, KeyModifiers::NONE))
        );
        assert_eq!("sl", widget.take_input());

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
        assert_eq!(":he", filtered.status_label());
        assert_eq!(Some(0), filtered.selected);

        assert_eq!(
            PromptOutcome::Editing,
            filtered.on_key(&press(KeyCode::Enter, KeyModifiers::NONE))
        );
        assert_eq!(":help", filtered.status_label());
        assert_eq!(None, filtered.selected);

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
            width: Width(51),
            height: Height(14),
        };
        let mut renderer = Renderer::new(TerminalBg::Dark, size);
        let mut frames = FrameRenderer::new();
        renderer.set_lines(parse_command_output(b"line 0\nline 1\nline 2\nline 3\n"));
        let mut widget = CommandWidget::new();
        widget.on_key(&press(KeyCode::Down, KeyModifiers::NONE));
        let label = widget.status_label();
        let overlay = widget.completion_rows(TerminalBg::Dark, size.width, 13);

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

        let mut parser = Parser::new(
            NonZeroU16::new(14).unwrap(),
            NonZeroU16::new(51).unwrap(),
            0,
        );
        parser.process(&buf);
        assert_eq!("line 0", row_text(&parser, 0, 51));
        assert_eq!("line 1", row_text(&parser, 1, 51));
        assert_eq!("-".repeat(51), row_text(&parser, 2, 51));
        assert_eq!("> addrm    Run sl addrm", row_text(&parser, 3, 51));
        assert_eq!(
            "  context  Set diff context lines <n>",
            row_text(&parser, 4, 51)
        );
        assert_eq!(
            "  diff     Open diff [-r <rev> | -c <rev>] [--stat]",
            row_text(&parser, 5, 51)
        );
        assert_eq!("  goto     Run sl goto [rev]", row_text(&parser, 6, 51));
        assert_eq!("  help     Show help", row_text(&parser, 7, 51));
        assert_eq!(
            "  land     Land PR stack via origin pr merge [pr]",
            row_text(&parser, 8, 51)
        );
        assert_eq!("  next     Run sl next", row_text(&parser, 9, 51));
        assert_eq!("  prev     Run sl prev", row_text(&parser, 10, 51));
        assert_eq!(
            "  show     Show commit diff (--stat for stat)",
            row_text(&parser, 11, 51)
        );
        assert_eq!("  sl       Open smartlog", row_text(&parser, 12, 51));
        assert_eq!(
            ":                                               Bot",
            row_text(&parser, 13, 51)
        );
        assert_eq!(Color::Idx(8), parser.screen().cell(3, 0).unwrap().bgcolor());
        assert_eq!(
            Color::Default,
            parser.screen().cell(4, 0).unwrap().bgcolor()
        );
        assert_eq!(false, parser.screen().hide_cursor());
        assert_eq!((13, 1), parser.screen().cursor_position());

        // Filtering to `:he` shrinks the overlay and restores body lines.
        let mut filtered = CommandWidget::new();
        filtered.insert_pasted("he");
        let label = filtered.status_label();
        let overlay = filtered.completion_rows(TerminalBg::Dark, size.width, 13);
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
        assert_eq!("line 0", row_text(&parser, 0, 51));
        assert_eq!("line 1", row_text(&parser, 1, 51));
        assert_eq!("line 2", row_text(&parser, 2, 51));
        assert_eq!("line 3", row_text(&parser, 3, 51));
        assert_eq!("", row_text(&parser, 4, 51));
        assert_eq!("", row_text(&parser, 5, 51));
        assert_eq!("", row_text(&parser, 6, 51));
        assert_eq!("", row_text(&parser, 7, 51));
        assert_eq!("", row_text(&parser, 8, 51));
        assert_eq!("", row_text(&parser, 9, 51));
        assert_eq!("", row_text(&parser, 10, 51));
        assert_eq!("-".repeat(51), row_text(&parser, 11, 51));
        assert_eq!("  help  Show help", row_text(&parser, 12, 51));
        assert_eq!(
            ":he                                             Bot",
            row_text(&parser, 13, 51)
        );
    }

    #[test]
    fn test_command_widget_renders_flag_help_after_space() {
        let size = Size {
            width: Width(80),
            height: Height(10),
        };
        let mut renderer = Renderer::new(TerminalBg::Dark, size);
        let mut frames = FrameRenderer::new();
        renderer.set_lines(parse_command_output(b"line 0\nline 1\n"));

        let mut widget = CommandWidget::new();
        widget.insert_pasted("di ");
        let label = widget.status_label();
        let overlay = widget.completion_rows(TerminalBg::Dark, size.width, 9);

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

        let mut parser = Parser::new(
            NonZeroU16::new(10).unwrap(),
            NonZeroU16::new(80).unwrap(),
            0,
        );
        parser.process(&buf);
        assert_eq!("line 0", row_text(&parser, 0, 80));
        assert_eq!("line 1", row_text(&parser, 1, 80));
        assert_eq!("-".repeat(80), row_text(&parser, 4, 80));
        assert_eq!(
            "  diff  Open diff [-r <rev> | -c <rev>] [--stat]",
            row_text(&parser, 5, 80)
        );
        assert_eq!(
            "    -r, --rev <rev>     Diff working copy against revision (default .)",
            row_text(&parser, 6, 80)
        );
        assert_eq!(
            "    -c, --change <rev>  Show commit message and diff for revision",
            row_text(&parser, 7, 80)
        );
        assert_eq!(
            "    --stat              Open diff stat view",
            row_text(&parser, 8, 80)
        );
        assert_eq!(
            ":di                                                                          Bot",
            row_text(&parser, 9, 80)
        );

        // Typing arguments keeps the flag help visible.
        widget.insert_pasted("-r prev");
        assert_eq!(
            5,
            widget
                .completion_rows(TerminalBg::Dark, size.width, 9)
                .len()
        );

        // Respects max_rows budget.
        assert_eq!(
            3,
            widget
                .completion_rows(TerminalBg::Dark, size.width, 3)
                .len()
        );

        // Other commands with args show their flag help too (`show`, `goto`/`co`).
        let mut show_widget = CommandWidget::new();
        show_widget.insert_pasted("sh ");
        assert_eq!(
            4,
            show_widget
                .completion_rows(TerminalBg::Dark, size.width, 9)
                .len()
        );
        let mut co_widget = CommandWidget::new();
        co_widget.insert_pasted("co ");
        assert_eq!(
            3,
            co_widget
                .completion_rows(TerminalBg::Dark, size.width, 9)
                .len()
        );

        // Commands without flags still show their help line after a space.
        for input in ["addrm ", "sl ", "p ", "n ", "h "] {
            let mut w = CommandWidget::new();
            w.insert_pasted(input);
            assert_eq!(2, w.completion_rows(TerminalBg::Dark, size.width, 9).len());
        }

        // Ambiguous prefix (`:s `) or unknown command (`:foo `) shows no help.
        for input in ["s ", "foo "] {
            let mut w = CommandWidget::new();
            w.insert_pasted(input);
            assert_eq!(0, w.completion_rows(TerminalBg::Dark, size.width, 9).len());
        }
    }

    #[test]
    fn test_command_widget_tab_completion() {
        assert_eq!("", longest_common_prefix(&[]));
        assert_eq!("help", longest_common_prefix(&["help"]));
        assert_eq!("pr", longest_common_prefix(&["prev", "print"]));
        assert_eq!("", longest_common_prefix(&["help", "prev"]));

        // Tab with no selection and no common prefix is ignored.
        let mut widget = CommandWidget::new();
        assert_eq!(
            PromptOutcome::Ignore,
            widget.on_key(&press(KeyCode::Tab, KeyModifiers::NONE))
        );
        assert_eq!(":", widget.status_label());

        // Tab with a selected completion populates it.
        assert_eq!(
            PromptOutcome::Editing,
            widget.on_key(&press(KeyCode::Up, KeyModifiers::NONE))
        );
        assert_eq!(Some(9), widget.selected);
        assert_eq!(
            PromptOutcome::Editing,
            widget.on_key(&press(KeyCode::Tab, KeyModifiers::NONE))
        );
        assert_eq!(":sl", widget.status_label());
        assert_eq!(None, widget.selected);

        // Tab with no selection and a unique prefix populates the common prefix.
        let mut prefix_widget = CommandWidget::new();
        prefix_widget.on_key(&press(KeyCode::Char('h'), KeyModifiers::NONE));
        assert_eq!(
            PromptOutcome::Editing,
            prefix_widget.on_key(&press(KeyCode::Tab, KeyModifiers::NONE))
        );
        assert_eq!(":help", prefix_widget.status_label());
        assert_eq!(None, prefix_widget.selected);
        // Pressing Tab again when already equal to common prefix is ignored.
        assert_eq!(
            PromptOutcome::Ignore,
            prefix_widget.on_key(&press(KeyCode::Tab, KeyModifiers::NONE))
        );
    }

    #[test]
    fn test_command_widget_shell_mode_with_bang() {
        let mut widget = CommandWidget::new();
        // Move completion selection first, then press `!` at empty prompt.
        widget.on_key(&press(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(
            PromptOutcome::Editing,
            widget.on_key(&press(KeyCode::Char('!'), KeyModifiers::NONE))
        );
        assert_eq!(true, widget.is_shell());
        assert_eq!("!", widget.status_label());
        assert_eq!(1, widget.caret_cols());
        assert_eq!(
            0,
            widget
                .completion_rows(TerminalBg::Dark, Width(80), 10)
                .len()
        );
        // Up/Down/Tab do not open command completions in shell mode.
        assert_eq!(
            PromptOutcome::Ignore,
            widget.on_key(&press(KeyCode::Down, KeyModifiers::NONE))
        );
        assert_eq!(
            PromptOutcome::Ignore,
            widget.on_key(&press(KeyCode::Tab, KeyModifiers::NONE))
        );

        // Typing and submitting reads the arbitrary command without `!`.
        for c in "ls -la".chars() {
            assert_eq!(
                PromptOutcome::Editing,
                widget.on_key(&press(KeyCode::Char(c), KeyModifiers::NONE))
            );
        }
        assert_eq!("!ls -la", widget.status_label());
        assert_eq!(
            PromptOutcome::Submit,
            widget.on_key(&press(KeyCode::Enter, KeyModifiers::NONE))
        );
        assert_eq!(true, widget.is_shell());
        assert_eq!("ls -la", widget.take_input());

        // Backspace on empty `!` returns to `:` mode; second Backspace cancels.
        assert_eq!("!", widget.status_label());
        assert_eq!(
            PromptOutcome::Editing,
            widget.on_key(&press(KeyCode::Backspace, KeyModifiers::NONE))
        );
        assert_eq!(false, widget.is_shell());
        assert_eq!(":", widget.status_label());
        assert_eq!(
            PromptOutcome::Cancel,
            widget.on_key(&press(KeyCode::Backspace, KeyModifiers::NONE))
        );

        // `!` typed after other characters stays a normal `:` command character.
        let mut cmd_widget = CommandWidget::new();
        cmd_widget.insert_pasted("diff -r HEAD^");
        cmd_widget.on_key(&press(KeyCode::Char('!'), KeyModifiers::NONE));
        assert_eq!(false, cmd_widget.is_shell());
        assert_eq!(":diff -r HEAD^!", cmd_widget.status_label());

        // Pasting `!echo hi` into an empty `:` prompt enters shell mode.
        let mut pasted = CommandWidget::new();
        assert_eq!(true, pasted.insert_pasted("!echo hi"));
        assert_eq!(true, pasted.is_shell());
        assert_eq!("!echo hi", pasted.status_label());
    }
}
