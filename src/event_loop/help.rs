use crossterm::event::KeyEvent;

use crate::event_loop::event_loop::EventLoop;
use crate::event_loop::keys::KeyAction;
use crate::event_loop::keys::apply_scroll_action;
use crate::event_loop::keys::is_dismissable_status;
use crate::event_loop::keys::key_action;
use crate::event_loop::mode::CommandBack;
use crate::event_loop::mode::HelpBack;
use crate::event_loop::mode::KeyResult;
use crate::event_loop::mode::Mode;
use crate::help::help_lines;

impl EventLoop {
    pub(crate) fn open_help(&mut self, back: HelpBack) -> KeyResult {
        self.mode = Mode::Help { back };
        self.help_renderer.set_lines(help_lines());
        self.help_renderer.scroll_top();
        KeyResult::Continue
    }

    /// Leave help for the view it was opened from. The stat page and
    /// help share `help_renderer`, so returning to the list must
    /// restore its lines over the help text.
    fn close_help(&mut self) {
        let back = match self.mode {
            Mode::Help { back } => back,
            _ => HelpBack::Output,
        };
        match back {
            HelpBack::Files => {
                self.mode = Mode::Files;
                self.sync_file_list(true);
            }
            HelpBack::Smartlog => {
                self.mode = Mode::Smartlog;
                self.sync_smartlog(true);
            }
            HelpBack::Output => {
                self.mode = Mode::Output;
            }
        }
    }

    pub(crate) fn on_help_key(&mut self, key: KeyEvent) -> KeyResult {
        let Some(action) = key_action(&key) else {
            return KeyResult::Continue;
        };
        match action {
            KeyAction::Quit | KeyAction::Help => {
                self.close_help();
                KeyResult::Continue
            }
            KeyAction::Command => {
                let back = match self.mode {
                    Mode::Help { back } => back,
                    _ => HelpBack::Output,
                };
                self.begin_command(CommandBack::Help(back))
            }
            KeyAction::DismissMessage => {
                let Some(status) = self.output_status.as_deref() else {
                    return KeyResult::Continue;
                };
                if is_dismissable_status(status) {
                    self.output_status = self.search.match_label(self.renderer.lines());
                }
                KeyResult::Continue
            }
            KeyAction::Refresh => KeyResult::Refresh,
            KeyAction::ContextLess | KeyAction::ContextMore => {
                let back = match self.mode {
                    Mode::Help { back } => back,
                    _ => HelpBack::Output,
                };
                match back {
                    HelpBack::Files => {
                        self.mode = Mode::Files;
                        let result = self.change_context(action);
                        self.sync_file_list(true);
                        result
                    }
                    HelpBack::Smartlog => {
                        self.mode = Mode::Smartlog;
                        let result = self.change_context(action);
                        self.sync_smartlog(true);
                        result
                    }
                    HelpBack::Output => {
                        self.mode = Mode::Output;
                        self.change_context(action)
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
            | KeyAction::GotoMark => KeyResult::Continue,
            KeyAction::Redraw => {
                self.frames.invalidate();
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
                apply_scroll_action(&mut self.help_renderer, action);
                KeyResult::Continue
            }
        }
    }
}
