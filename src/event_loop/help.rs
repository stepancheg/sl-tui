use crossterm::event::KeyEvent;

use crate::event_loop::command::begin_command;
use crate::event_loop::event_loop::EventLoop;
use crate::event_loop::keys::KeyAction;
use crate::event_loop::keys::apply_scroll_action;
use crate::event_loop::keys::key_action;
use crate::event_loop::mode::CommandBack;
use crate::event_loop::mode::HelpBack;
use crate::event_loop::mode::KeyResult;
use crate::event_loop::mode::Mode;
use crate::help::help_lines;

pub(crate) fn open_help(el: &mut EventLoop, back: HelpBack) -> KeyResult {
    el.mode = Mode::Help { back };
    el.help_renderer.set_lines(help_lines());
    el.help_renderer.scroll_top();
    KeyResult::Continue
}

/// Leave help for the view it was opened from. The stat page and
/// help share `help_renderer`, so returning to the list must
/// restore its lines over the help text.
fn close_help(el: &mut EventLoop) {
    let back = match el.mode {
        Mode::Help { back } => back,
        _ => HelpBack::Output,
    };
    match back {
        HelpBack::Files => {
            el.mode = Mode::Files;
            el.files.sync(
                &el.output.diff,
                el.capture.shows_preamble(),
                &mut el.help_renderer,
                el.size.width,
                true,
            );
        }
        HelpBack::Smartlog => {
            el.mode = Mode::Smartlog;
            el.smartlog.sync(&mut el.help_renderer, el.size.width, true);
        }
        HelpBack::Output => {
            el.mode = Mode::Output;
        }
    }
}

pub(crate) fn on_help_key(el: &mut EventLoop, key: KeyEvent) -> KeyResult {
    let Some(action) = key_action(&key) else {
        return KeyResult::Continue;
    };
    match action {
        KeyAction::Quit | KeyAction::Help => {
            close_help(el);
            KeyResult::Continue
        }
        KeyAction::Command => {
            let back = match el.mode {
                Mode::Help { back } => back,
                _ => HelpBack::Output,
            };
            begin_command(el, CommandBack::Help(back))
        }
        KeyAction::DismissMessage => {
            el.output.dismiss_status();
            KeyResult::Continue
        }
        KeyAction::Refresh => KeyResult::Refresh,
        KeyAction::ContextLess | KeyAction::ContextMore => {
            let back = match el.mode {
                Mode::Help { back } => back,
                _ => HelpBack::Output,
            };
            match back {
                HelpBack::Files => {
                    el.mode = Mode::Files;
                    let result = el.change_context(action);
                    el.files.sync(
                        &el.output.diff,
                        el.capture.shows_preamble(),
                        &mut el.help_renderer,
                        el.size.width,
                        true,
                    );
                    result
                }
                HelpBack::Smartlog => {
                    el.mode = Mode::Smartlog;
                    let result = el.change_context(action);
                    el.smartlog.sync(&mut el.help_renderer, el.size.width, true);
                    result
                }
                HelpBack::Output => {
                    el.mode = Mode::Output;
                    el.change_context(action)
                }
            }
        }
        KeyAction::FileList | KeyAction::Smartlog => KeyResult::Continue,
        KeyAction::Dash => KeyResult::Continue,
        KeyAction::SearchForward
        | KeyAction::SearchBackward
        | KeyAction::SearchNext
        | KeyAction::SearchPrev
        | KeyAction::SetMark
        | KeyAction::GotoMark
        | KeyAction::CursorPageTop
        | KeyAction::CursorPageMiddle
        | KeyAction::CursorPageBottom => KeyResult::Continue,
        KeyAction::Redraw => {
            el.frames.invalidate();
            KeyResult::Continue
        }
        action @ (KeyAction::ScrollDown
        | KeyAction::ScrollUp
        | KeyAction::ScrollViewDown
        | KeyAction::ScrollViewUp
        | KeyAction::ScrollTop
        | KeyAction::ScrollBottom
        | KeyAction::ScrollPageDown
        | KeyAction::ScrollPageUp) => {
            apply_scroll_action(&mut el.help_renderer, action);
            KeyResult::Continue
        }
    }
}
