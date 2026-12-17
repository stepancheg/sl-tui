use std::mem;

use crossterm::event::KeyEvent;
use crossterm::event::KeyEventKind;

use crate::capture::spec::CaptureSpec;
use crate::command::parse::Command;
use crate::command::parse::CommandParse;
use crate::command::parse::DiffTarget;
use crate::command::parse::parse_command;
use crate::command::widget::CommandWidget;
use crate::event_loop::event_loop::EventLoop;
use crate::event_loop::help::open_help;
use crate::event_loop::mode::CommandBack;
use crate::event_loop::mode::ExternalCommand;
use crate::event_loop::mode::KeyResult;
use crate::event_loop::mode::Mode;
use crate::event_loop::smartlog::open_smartlog;
use crate::repo::forge::Forge;
use crate::repo::forge::detect_forge;
use crate::repo::repo::DiffTool;
use crate::search::prompt::PromptOutcome;
use crate::term::line::Line;
use crate::theme::DIFF_NOTE_STYLE;

pub(crate) fn begin_command(el: &mut EventLoop, back: CommandBack) -> KeyResult {
    el.mode = Mode::Command {
        widget: CommandWidget::new(),
        back,
    };
    KeyResult::Continue
}

fn close_command(el: &mut EventLoop, back: CommandBack) -> KeyResult {
    el.mode = back.into_mode();
    KeyResult::Continue
}

pub(crate) async fn on_command_key(el: &mut EventLoop, key: KeyEvent) -> KeyResult {
    let (mut widget, back) = match mem::replace(&mut el.mode, Mode::Output) {
        Mode::Command { widget, back } => (widget, back),
        other => {
            el.mode = other;
            return KeyResult::Continue;
        }
    };
    if key.kind != KeyEventKind::Press {
        el.mode = Mode::Command { widget, back };
        return KeyResult::Continue;
    }
    match widget.on_key(&key) {
        PromptOutcome::Editing => {
            el.mode = Mode::Command { widget, back };
            KeyResult::Continue
        }
        PromptOutcome::Redraw => {
            el.mode = Mode::Command { widget, back };
            el.frames.invalidate();
            KeyResult::Continue
        }
        PromptOutcome::Ignore => {
            el.mode = Mode::Command { widget, back };
            KeyResult::Continue
        }
        PromptOutcome::Cancel => close_command(el, back),
        PromptOutcome::Submit => {
            let is_shell = widget.is_shell();
            let input = widget.take_input();
            if is_shell {
                return run_shell_command(el, back, &input);
            }
            match parse_command(&input) {
                CommandParse::Empty => close_command(el, back),
                CommandParse::Command(Command::Addrm) => {
                    run_sl_command(el, back, vec![String::from("addrm")])
                }
                CommandParse::Command(Command::Context(n)) => {
                    el.set_context(n);
                    close_command(el, back)
                }
                CommandParse::Command(Command::Diff { target, stat }) => {
                    run_diff_command(el, back, target, stat)
                }
                CommandParse::Command(Command::Goto(rev)) => run_sl_goto(el, back, rev),
                CommandParse::Command(Command::Help) => open_help(el, back.help_back()),
                CommandParse::Command(Command::Land(pr)) => run_land_command(el, back, pr).await,
                CommandParse::Command(Command::Prev) => {
                    run_sl_command(el, back, vec![String::from("prev")])
                }
                CommandParse::Command(Command::Next) => {
                    run_sl_command(el, back, vec![String::from("next")])
                }
                CommandParse::Command(Command::Show { rev, stat }) => {
                    run_show_command(el, back, rev, stat)
                }
                CommandParse::Command(Command::Sl) => {
                    if matches!(back, CommandBack::Smartlog) {
                        close_command(el, back)
                    } else {
                        el.mode = back.into_mode();
                        open_smartlog(el).await
                    }
                }
                CommandParse::Error(msg) => {
                    el.status_error = Some(msg);
                    close_command(el, back)
                }
            }
        }
    }
}

fn open_capture_spec(el: &mut EventLoop, spec: CaptureSpec, stat: bool) -> KeyResult {
    let loading_label = format!("loading {}", spec.mode_status());
    el.capture.set_spec(spec);
    el.capture.enable();
    el.smartlog.disable_poll();
    el.smartlog.from_files = false;
    el.output.show_loading(&loading_label);
    if stat {
        el.files.index = 0;
        el.mode = Mode::Files;
        el.help_renderer
            .set_lines(vec![Line::from_styled(&loading_label, DIFF_NOTE_STYLE)]);
        el.help_renderer.scroll_top();
    } else {
        el.mode = Mode::Output;
    }
    KeyResult::Refresh
}

fn run_diff_command(
    el: &mut EventLoop,
    back: CommandBack,
    target: DiffTarget,
    stat: bool,
) -> KeyResult {
    let Some(tool) = el.capture.tool else {
        el.status_error = Some(String::from("not an sl or git repository"));
        return close_command(el, back);
    };
    let spec = match target {
        DiffTarget::Default => CaptureSpec::Live { tool, rev: None },
        DiffTarget::Rev(rev) => CaptureSpec::Live {
            tool,
            rev: Some(rev),
        },
        DiffTarget::Change(commit) => CaptureSpec::Commit { tool, commit },
    };
    open_capture_spec(el, spec, stat)
}

fn run_show_command(
    el: &mut EventLoop,
    back: CommandBack,
    rev: Option<String>,
    stat: bool,
) -> KeyResult {
    let Some(tool) = el.capture.tool else {
        el.status_error = Some(String::from("not an sl or git repository"));
        return close_command(el, back);
    };
    let commit = match rev {
        Some(rev) => rev,
        None => match back {
            CommandBack::Smartlog => {
                let Some(rev) = el.smartlog.selected_commit_rev(true) else {
                    el.status_error = Some(String::from("no commit selected"));
                    return close_command(el, back);
                };
                rev
            }
            _ => match tool {
                DiffTool::Sl => String::from("."),
                DiffTool::Git => String::from("HEAD"),
            },
        },
    };
    let spec = CaptureSpec::Commit { tool, commit };
    open_capture_spec(el, spec, stat)
}

fn run_sl_goto(el: &mut EventLoop, back: CommandBack, rev: Option<String>) -> KeyResult {
    let rev = match rev {
        Some(rev) => rev,
        None => {
            if !matches!(back, CommandBack::Smartlog) {
                el.status_error = Some(String::from("goto requires smartlog"));
                return close_command(el, back);
            }
            let Some(rev) = el.smartlog.selected_commit_rev(false) else {
                el.status_error = Some(String::from("no commit selected"));
                return close_command(el, back);
            };
            rev
        }
    };
    run_sl_command(el, back, vec![String::from("goto"), rev])
}

/// Land an Origin PR stack up through `pr` (or the selected smartlog PR).
async fn run_land_command(el: &mut EventLoop, back: CommandBack, pr: Option<u64>) -> KeyResult {
    let pr = match pr {
        Some(pr) => pr,
        None => {
            if !matches!(back, CommandBack::Smartlog) {
                el.status_error = Some(String::from("land requires smartlog"));
                return close_command(el, back);
            }
            match el.smartlog.selected_commit_pr() {
                Some(Some(pr)) => pr,
                Some(None) => {
                    el.status_error = Some(String::from("selected commit has no PR"));
                    return close_command(el, back);
                }
                None => {
                    el.status_error = Some(String::from("no commit selected"));
                    return close_command(el, back);
                }
            }
        }
    };
    let forge = match el.smartlog.forge() {
        Some(forge) => Some(forge.clone()),
        None => detect_forge().await,
    };
    let (org, name) = match forge {
        Some(Forge::Origin { org, name }) => (org, name),
        Some(Forge::GitHub { .. }) => {
            el.status_error = Some(String::from("land requires an Origin repository"));
            return close_command(el, back);
        }
        None => {
            el.status_error = Some(String::from("not an Origin repository"));
            return close_command(el, back);
        }
    };
    let args = vec![
        String::from("pr"),
        String::from("merge"),
        pr.to_string(),
        String::from("-R"),
        format!("{org}/{name}"),
    ];
    let mut cmd = ExternalCommand::direct("origin", args);
    cmd.select_current_smartlog = false;
    el.mode = back.into_mode();
    KeyResult::RunExternal(cmd)
}

fn run_shell_command(el: &mut EventLoop, back: CommandBack, input: &str) -> KeyResult {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return close_command(el, back);
    }
    el.mode = back.into_mode();
    KeyResult::RunExternal(ExternalCommand::shell(trimmed.to_owned()))
}

fn run_sl_command(el: &mut EventLoop, back: CommandBack, args: Vec<String>) -> KeyResult {
    if el.capture.tool != Some(DiffTool::Sl) {
        el.status_error = Some(String::from("command requires sl"));
        return close_command(el, back);
    }
    el.mode = back.into_mode();
    KeyResult::RunExternal(ExternalCommand::direct("sl", args))
}
