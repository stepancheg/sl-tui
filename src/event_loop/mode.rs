use crate::command::widget::CommandWidget;
use crate::search::prompt::Prompt;
use crate::util::mark::MarkOp;

pub(crate) struct ExternalCommand {
    pub(crate) program: &'static str,
    pub(crate) args: Vec<String>,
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
