use std::env;

use crate::command::widget::CommandWidget;
use crate::search::prompt::Prompt;
use crate::util::mark::MarkOp;

pub(crate) struct ExternalCommand {
    pub(crate) program: String,
    pub(crate) args: Vec<String>,
    /// Command line printed on the main screen (`$ <display>`).
    pub(crate) display: String,
    /// When true and returning to smartlog after success, move selection to `@`.
    pub(crate) select_current_smartlog: bool,
}

impl ExternalCommand {
    /// Run `program` directly with `args` (used for built-in `sl` commands).
    pub(crate) fn direct(program: &str, args: Vec<String>) -> ExternalCommand {
        let mut display = String::from(program);
        for arg in &args {
            display.push(' ');
            display.push_str(arg);
        }
        ExternalCommand {
            program: program.to_owned(),
            args,
            display,
            select_current_smartlog: true,
        }
    }

    /// Run an arbitrary command string through the user's shell (`$SHELL -c`).
    pub(crate) fn shell(command: String) -> ExternalCommand {
        let shell = env::var("SHELL")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| String::from("sh"));
        ExternalCommand {
            program: shell,
            args: vec![String::from("-c"), command.clone()],
            display: command,
            select_current_smartlog: false,
        }
    }
}

pub(crate) enum KeyResult {
    Continue,
    Quit,
    Refresh,
    RunExternal(ExternalCommand),
}

/// Where help returns when it closes.
#[derive(Clone, Copy)]
pub(crate) enum HelpBack {
    Output,
    Files,
    Smartlog,
}

/// Where the `:` command line returns when closed or cancelled.
#[derive(Clone, Copy)]
pub(crate) enum CommandBack {
    Output,
    Files,
    Smartlog,
    Help(HelpBack),
}

impl CommandBack {
    pub(crate) fn help_back(self) -> HelpBack {
        match self {
            CommandBack::Output => HelpBack::Output,
            CommandBack::Files => HelpBack::Files,
            CommandBack::Smartlog => HelpBack::Smartlog,
            CommandBack::Help(back) => back,
        }
    }

    pub(crate) fn into_mode(self) -> Mode {
        match self {
            CommandBack::Output => Mode::Output,
            CommandBack::Files => Mode::Files,
            CommandBack::Smartlog => Mode::Smartlog,
            CommandBack::Help(back) => Mode::Help { back },
        }
    }
}

pub(crate) enum Mode {
    Output,
    /// Help page. q/h return to `back`.
    Help {
        back: HelpBack,
    },
    /// File list: one row per diff file. Enter jumps to that file.
    Files,
    /// Sapling smartlog (`t`).
    Smartlog,
    Prompt(Prompt),
    /// Bottom `:` command line.
    Command {
        widget: CommandWidget,
        back: CommandBack,
    },
    /// Waiting for the option letter after `-`.
    Dash,
    /// Waiting for the mark name after `m` or `'`.
    Mark(MarkOp),
}
