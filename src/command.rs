use std::cmp;

use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyModifiers;

use crate::render::frame::FrameRow;
use crate::search::prompt::Prompt;
use crate::search::prompt::PromptOutcome;
use crate::terminal::span::Span;
use crate::terminal::style::Style;
use crate::terminal::terminal_str::str::TerminalStr;
use crate::terminal::terminal_str::string::TerminalString;
use crate::terminal::width::Width;
use crate::terminal_bg::TerminalBg;
use crate::theme::diff_file_header_style;
use crate::theme::diff_note_style;

pub(crate) const UNKNOWN_COMMAND_PREFIX: &str = "unknown command: ";

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum DiffTarget {
    Default,
    Rev(String),
    Change(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Command {
    Addrm,
    Diff { target: DiffTarget, stat: bool },
    Goto(Option<String>),
    Help,
    Prev,
    Next,
    Show { rev: Option<String>, stat: bool },
    Sl,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct FlagHelp {
    flag: &'static str,
    description: &'static str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct CommandSpec {
    name: &'static str,
    description: &'static str,
    flags: &'static [FlagHelp],
}

const DIFF_FLAGS: &[FlagHelp] = &[
    FlagHelp {
        flag: "-r, --rev <rev>",
        description: "Diff working copy against revision (default .)",
    },
    FlagHelp {
        flag: "-c, --change <rev>",
        description: "Show commit message and diff for revision",
    },
    FlagHelp {
        flag: "--stat",
        description: "Open diff stat view",
    },
];

const GOTO_FLAGS: &[FlagHelp] = &[FlagHelp {
    flag: "[rev]",
    description: "Revision to go to (selected commit in smartlog)",
}];

const SHOW_FLAGS: &[FlagHelp] = &[
    FlagHelp {
        flag: "[rev]",
        description: "Revision to show (default . or selected commit)",
    },
    FlagHelp {
        flag: "--stat",
        description: "Open diff stat view",
    },
];

const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        name: "addrm",
        description: "Run sl addrm",
        flags: &[],
    },
    CommandSpec {
        name: "diff",
        description: "Open diff [-r <rev> | -c <rev>] [--stat]",
        flags: DIFF_FLAGS,
    },
    CommandSpec {
        name: "goto",
        description: "Run sl goto [rev]",
        flags: GOTO_FLAGS,
    },
    CommandSpec {
        name: "help",
        description: "Show help",
        flags: &[],
    },
    CommandSpec {
        name: "next",
        description: "Run sl next",
        flags: &[],
    },
    CommandSpec {
        name: "prev",
        description: "Run sl prev",
        flags: &[],
    },
    CommandSpec {
        name: "show",
        description: "Show commit diff (--stat for stat)",
        flags: SHOW_FLAGS,
    },
    CommandSpec {
        name: "sl",
        description: "Open smartlog",
        flags: &[],
    },
];

pub(crate) fn command_names() -> impl Iterator<Item = &'static str> {
    COMMANDS.iter().map(|spec| spec.name)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum CommandParse {
    Empty,
    Command(Command),
    Error(String),
}

pub(crate) fn parse_command(input: &str) -> CommandParse {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return CommandParse::Empty;
    }
    let (name, rest) = match trimmed.find(char::is_whitespace) {
        Some(i) => (&trimmed[..i], trimmed[i..].trim()),
        None => (trimmed, ""),
    };
    match resolve_command_name(name) {
        "addrm" if rest.is_empty() => CommandParse::Command(Command::Addrm),
        "diff" => match parse_diff_command(rest) {
            Ok(cmd) => CommandParse::Command(cmd),
            Err(err) => CommandParse::Error(err),
        },
        "goto" | "co" | "checkout" => {
            let rev = if rest.is_empty() {
                None
            } else {
                Some(rest.to_owned())
            };
            CommandParse::Command(Command::Goto(rev))
        }
        "help" if rest.is_empty() => CommandParse::Command(Command::Help),
        "prev" if rest.is_empty() => CommandParse::Command(Command::Prev),
        "next" if rest.is_empty() => CommandParse::Command(Command::Next),
        "show" => match parse_show_command(rest) {
            Some(cmd) => CommandParse::Command(cmd),
            None => CommandParse::Error(format!("{UNKNOWN_COMMAND_PREFIX}{trimmed}")),
        },
        "sl" if rest.is_empty() => CommandParse::Command(Command::Sl),
        _ => CommandParse::Error(format!("{UNKNOWN_COMMAND_PREFIX}{trimmed}")),
    }
}

fn resolve_command_name(name: &str) -> &str {
    if let Some(exact) = COMMANDS.iter().find(|spec| spec.name == name) {
        return exact.name;
    }
    let mut matches = COMMANDS.iter().filter(|spec| spec.name.starts_with(name));
    match (matches.next(), matches.next()) {
        (Some(only), None) => only.name,
        _ => name,
    }
}

fn parse_diff_command(rest: &str) -> Result<Command, String> {
    let mut stat = false;
    let mut rev: Option<String> = None;
    let mut change: Option<String> = None;
    let mut tokens = rest.split_whitespace();
    while let Some(token) = tokens.next() {
        match token {
            "--stat" => {
                if stat {
                    return Err(String::from("diff: duplicate --stat"));
                }
                stat = true;
            }
            "-r" | "--rev" => {
                let Some(val) = tokens.next() else {
                    return Err(format!("diff: missing value for {token}"));
                };
                if rev.is_some() {
                    return Err(String::from("diff: duplicate -r"));
                }
                rev = Some(val.to_owned());
            }
            "-c" | "--change" => {
                let Some(val) = tokens.next() else {
                    return Err(format!("diff: missing value for {token}"));
                };
                if change.is_some() {
                    return Err(String::from("diff: duplicate -c"));
                }
                change = Some(val.to_owned());
            }
            other => {
                return Err(format!("diff: unexpected argument: {other}"));
            }
        }
    }
    match (rev, change) {
        (Some(_), Some(_)) => Err(String::from("diff: -r and -c cannot be used together")),
        (None, None) => Ok(Command::Diff {
            target: DiffTarget::Default,
            stat,
        }),
        (Some(rev), None) => Ok(Command::Diff {
            target: DiffTarget::Rev(rev),
            stat,
        }),
        (None, Some(change)) => Ok(Command::Diff {
            target: DiffTarget::Change(change),
            stat,
        }),
    }
}

fn parse_show_command(rest: &str) -> Option<Command> {
    let mut stat = false;
    let mut rev: Option<String> = None;
    for token in rest.split_whitespace() {
        if token == "--stat" {
            if stat {
                return None;
            }
            stat = true;
        } else if token.starts_with('-') {
            return None;
        } else if rev.is_none() {
            rev = Some(token.to_owned());
        } else {
            return None;
        }
    }
    Some(Command::Show { rev, stat })
}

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

    pub(crate) fn caret_cols(&self) -> u32 {
        self.prompt.caret_cols()
    }

    pub(crate) fn insert_pasted(&mut self, text: &str) -> bool {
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
        if width == Width(0) || max_rows == 0 {
            return Vec::new();
        }
        if let Some(spec) = self.active_command_for_args() {
            return command_help_rows(spec, terminal_bg, width, max_rows);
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

    fn active_command_for_args(&self) -> Option<CommandSpec> {
        let trimmed = self.prompt.query().trim_start();
        let sep = trimmed.find(char::is_whitespace)?;
        let name = &trimmed[..sep];
        let resolved = match resolve_command_name(name) {
            "co" | "checkout" => "goto",
            other => other,
        };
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
    let mut spans = Vec::new();
    spans.push(Span {
        style: diff_note_style(),
        content: TerminalString::from_str_and_width(&"-".repeat(cols), width),
        link: None,
    });
    FrameRow {
        spans,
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

    let mut spans = Vec::new();
    let mut used = Width(0);
    push_clipped(
        &mut spans,
        &mut used,
        width,
        if selected { "> " } else { "  " },
        prefix_style,
    );
    push_clipped(&mut spans, &mut used, width, spec.name, name_style);
    let name_pad = max_name.saturating_sub(Width::of_str(spec.name).0);
    if name_pad > 0 {
        let spaces = " ".repeat(usize::try_from(name_pad).unwrap_or(0));
        push_clipped(&mut spans, &mut used, width, &spaces, prefix_style);
    }
    push_clipped(&mut spans, &mut used, width, "  ", prefix_style);
    push_clipped(&mut spans, &mut used, width, spec.description, desc_style);

    if selected && used.0 < width.0 {
        let pad = usize::try_from(width.0 - used.0).unwrap_or(0);
        push_clipped(&mut spans, &mut used, width, &" ".repeat(pad), prefix_style);
    }

    FrameRow {
        spans,
        wraps_to_next: false,
        fill_eol: selected,
    }
}

fn command_help_rows(
    spec: CommandSpec,
    terminal_bg: TerminalBg,
    width: Width,
    max_rows: usize,
) -> Vec<FrameRow> {
    let show_separator = max_rows > 1;
    let item_budget = if show_separator {
        max_rows - 1
    } else {
        max_rows
    };
    let max_flag = spec
        .flags
        .iter()
        .map(|f| Width::of_str(f.flag).0)
        .max()
        .unwrap_or(0);

    let mut rows = Vec::new();
    if show_separator {
        rows.push(separator_row(width));
    }
    if item_budget == 0 {
        return rows;
    }
    rows.push(completion_item_row(
        spec,
        Width::of_str(spec.name).0,
        false,
        terminal_bg,
        width,
    ));
    for flag in spec.flags.iter().take(item_budget - 1) {
        rows.push(flag_help_row(*flag, max_flag, width));
    }
    rows
}

fn flag_help_row(flag: FlagHelp, max_flag: u32, width: Width) -> FrameRow {
    let prefix_style = Style::plain();
    let flag_style = diff_file_header_style();
    let desc_style = diff_note_style();

    let mut spans = Vec::new();
    let mut used = Width(0);
    push_clipped(&mut spans, &mut used, width, "    ", prefix_style);
    push_clipped(&mut spans, &mut used, width, flag.flag, flag_style);
    let pad = max_flag.saturating_sub(Width::of_str(flag.flag).0);
    if pad > 0 {
        let spaces = " ".repeat(usize::try_from(pad).unwrap_or(0));
        push_clipped(&mut spans, &mut used, width, &spaces, prefix_style);
    }
    push_clipped(&mut spans, &mut used, width, "  ", prefix_style);
    push_clipped(&mut spans, &mut used, width, flag.description, desc_style);

    FrameRow {
        spans,
        wraps_to_next: false,
        fill_eol: false,
    }
}

fn push_clipped(spans: &mut Vec<Span>, used: &mut Width, limit: Width, text: &str, style: Style) {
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
    let out_width = Width(taken);
    *used += out_width;
    match spans.last_mut() {
        Some(last) if last.style == style && last.link.is_none() => {
            last.content
                .push_str(TerminalStr::unchecked_new(&out, out_width));
        }
        _ => {
            spans.push(Span {
                style,
                content: TerminalString::from_str_and_width(&out, out_width),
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
    use crate::command::DiffTarget;
    use crate::command::longest_common_prefix;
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
        assert_eq!(
            CommandParse::Command(Command::Addrm),
            parse_command("addrm")
        );
        assert_eq!(
            CommandParse::Error(String::from("unknown command: addrm extra")),
            parse_command("addrm extra")
        );
        assert_eq!(
            CommandParse::Command(Command::Diff {
                target: DiffTarget::Rev(String::from("prev")),
                stat: false,
            }),
            parse_command("diff -r prev")
        );
        assert_eq!(
            CommandParse::Command(Command::Diff {
                target: DiffTarget::Change(String::from("abc123")),
                stat: false,
            }),
            parse_command("diff -c abc123")
        );
        assert_eq!(
            CommandParse::Command(Command::Diff {
                target: DiffTarget::Rev(String::from("prev")),
                stat: true,
            }),
            parse_command("diff --stat -r prev")
        );
        assert_eq!(
            CommandParse::Command(Command::Diff {
                target: DiffTarget::Change(String::from(".")),
                stat: true,
            }),
            parse_command("diff -c . --stat")
        );
        assert_eq!(
            CommandParse::Command(Command::Diff {
                target: DiffTarget::Default,
                stat: false,
            }),
            parse_command("diff")
        );
        assert_eq!(
            CommandParse::Command(Command::Diff {
                target: DiffTarget::Default,
                stat: false,
            }),
            parse_command("di")
        );
        assert_eq!(
            CommandParse::Command(Command::Diff {
                target: DiffTarget::Rev(String::from("prev")),
                stat: true,
            }),
            parse_command("di -r prev --stat")
        );
        assert_eq!(
            CommandParse::Command(Command::Diff {
                target: DiffTarget::Default,
                stat: true,
            }),
            parse_command("diff --stat")
        );
        assert_eq!(
            CommandParse::Error(String::from("diff: -r and -c cannot be used together")),
            parse_command("diff -r a -c b")
        );
        assert_eq!(
            CommandParse::Error(String::from("diff: missing value for -r")),
            parse_command("diff -r")
        );
        assert_eq!(
            CommandParse::Command(Command::Goto(None)),
            parse_command("goto")
        );
        assert_eq!(
            CommandParse::Command(Command::Goto(None)),
            parse_command("co")
        );
        assert_eq!(
            CommandParse::Command(Command::Goto(None)),
            parse_command("checkout")
        );
        assert_eq!(
            CommandParse::Command(Command::Goto(Some(String::from("aaaa")))),
            parse_command("goto aaaa")
        );
        assert_eq!(
            CommandParse::Command(Command::Goto(Some(String::from("main")))),
            parse_command("co   main ")
        );
        assert_eq!(
            CommandParse::Command(Command::Goto(Some(String::from("1234")))),
            parse_command("checkout 1234")
        );
        assert_eq!(CommandParse::Command(Command::Help), parse_command("h"));
        assert_eq!(CommandParse::Command(Command::Help), parse_command("help"));
        assert_eq!(
            CommandParse::Command(Command::Help),
            parse_command("  help  ")
        );
        assert_eq!(CommandParse::Command(Command::Prev), parse_command("prev"));
        assert_eq!(CommandParse::Command(Command::Next), parse_command("next"));
        assert_eq!(
            CommandParse::Command(Command::Show {
                rev: None,
                stat: false,
            }),
            parse_command("show")
        );
        assert_eq!(
            CommandParse::Command(Command::Show {
                rev: None,
                stat: true,
            }),
            parse_command("show --stat")
        );
        assert_eq!(
            CommandParse::Command(Command::Show {
                rev: Some(String::from("abc123")),
                stat: false,
            }),
            parse_command("show abc123")
        );
        assert_eq!(
            CommandParse::Command(Command::Show {
                rev: Some(String::from("abc123")),
                stat: true,
            }),
            parse_command("show --stat abc123")
        );
        assert_eq!(
            CommandParse::Command(Command::Show {
                rev: Some(String::from("abc123")),
                stat: true,
            }),
            parse_command("show abc123 --stat")
        );
        assert_eq!(
            CommandParse::Error(String::from("unknown command: show --bogus")),
            parse_command("show --bogus")
        );
        assert_eq!(CommandParse::Command(Command::Sl), parse_command("sl"));
        assert_eq!(
            CommandParse::Error(String::from("unknown command: foo")),
            parse_command("foo")
        );
        assert_eq!(
            CommandParse::Error(String::from("unknown command: help extra")),
            parse_command("help extra")
        );
    }

    #[test]
    fn test_parse_command_unique_prefix_and_ambiguous_error() {
        assert_eq!(CommandParse::Command(Command::Addrm), parse_command("a"));
        assert_eq!(
            CommandParse::Command(Command::Diff {
                target: DiffTarget::Default,
                stat: false,
            }),
            parse_command("d")
        );
        assert_eq!(
            CommandParse::Command(Command::Diff {
                target: DiffTarget::Rev(String::from("prev")),
                stat: false,
            }),
            parse_command("d -r prev")
        );
        assert_eq!(
            CommandParse::Command(Command::Goto(Some(String::from("main")))),
            parse_command("g main")
        );
        assert_eq!(CommandParse::Command(Command::Help), parse_command("he"));
        assert_eq!(CommandParse::Command(Command::Next), parse_command("n"));
        assert_eq!(CommandParse::Command(Command::Prev), parse_command("p"));
        assert_eq!(
            CommandParse::Command(Command::Show {
                rev: Some(String::from("abc123")),
                stat: false,
            }),
            parse_command("sh abc123")
        );
        // `s` matches both `show` and `sl`, so it is an error.
        assert_eq!(
            CommandParse::Error(String::from("unknown command: s")),
            parse_command("s")
        );
        assert_eq!(
            CommandParse::Error(String::from("unknown command: s --stat")),
            parse_command("s --stat")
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
        // Open `:`: all 8 commands match.
        let names = |w: &CommandWidget| -> Vec<&'static str> {
            w.matching_commands().into_iter().map(|c| c.name).collect()
        };
        assert_eq!(
            vec![
                "addrm", "diff", "goto", "help", "next", "prev", "show", "sl"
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
                "addrm", "diff", "goto", "help", "next", "prev", "show", "sl"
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
        assert_eq!(Some(7), widget.selected);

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
            width: Width(49),
            height: Height(12),
        };
        let mut renderer = Renderer::new(TerminalBg::Dark, size);
        let mut frames = FrameRenderer::new();
        renderer.set_lines(parse_command_output(b"line 0\nline 1\nline 2\nline 3\n"));
        let mut widget = CommandWidget::new();
        widget.on_key(&press(KeyCode::Down, KeyModifiers::NONE));
        let label = widget.status_label();
        let overlay = widget.completion_rows(TerminalBg::Dark, size.width, 11);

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
            NonZeroU16::new(12).unwrap(),
            NonZeroU16::new(49).unwrap(),
            0,
        );
        parser.process(&buf);
        assert_eq!("line 0", row_text(&parser, 0, 49));
        assert_eq!("line 1", row_text(&parser, 1, 49));
        assert_eq!("-".repeat(49), row_text(&parser, 2, 49));
        assert_eq!("> addrm  Run sl addrm", row_text(&parser, 3, 49));
        assert_eq!(
            "  diff   Open diff [-r <rev> | -c <rev>] [--stat]",
            row_text(&parser, 4, 49)
        );
        assert_eq!("  goto   Run sl goto [rev]", row_text(&parser, 5, 49));
        assert_eq!("  help   Show help", row_text(&parser, 6, 49));
        assert_eq!("  next   Run sl next", row_text(&parser, 7, 49));
        assert_eq!("  prev   Run sl prev", row_text(&parser, 8, 49));
        assert_eq!(
            "  show   Show commit diff (--stat for stat)",
            row_text(&parser, 9, 49)
        );
        assert_eq!("  sl     Open smartlog", row_text(&parser, 10, 49));
        assert_eq!(
            ":                                             Bot",
            row_text(&parser, 11, 49)
        );
        assert_eq!(Color::Idx(8), parser.screen().cell(3, 0).unwrap().bgcolor());
        assert_eq!(
            Color::Default,
            parser.screen().cell(4, 0).unwrap().bgcolor()
        );
        assert_eq!(false, parser.screen().hide_cursor());
        assert_eq!((11, 1), parser.screen().cursor_position());

        // Filtering to `:he` shrinks the overlay and restores body lines.
        let mut filtered = CommandWidget::new();
        filtered.insert_pasted("he");
        let label = filtered.status_label();
        let overlay = filtered.completion_rows(TerminalBg::Dark, size.width, 11);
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
        assert_eq!("line 0", row_text(&parser, 0, 49));
        assert_eq!("line 1", row_text(&parser, 1, 49));
        assert_eq!("line 2", row_text(&parser, 2, 49));
        assert_eq!("line 3", row_text(&parser, 3, 49));
        assert_eq!("", row_text(&parser, 4, 49));
        assert_eq!("", row_text(&parser, 5, 49));
        assert_eq!("", row_text(&parser, 6, 49));
        assert_eq!("", row_text(&parser, 7, 49));
        assert_eq!("", row_text(&parser, 8, 49));
        assert_eq!("-".repeat(49), row_text(&parser, 9, 49));
        assert_eq!("  help  Show help", row_text(&parser, 10, 49));
        assert_eq!(
            ":he                                           Bot",
            row_text(&parser, 11, 49)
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
        assert_eq!(Some(7), widget.selected);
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
}
