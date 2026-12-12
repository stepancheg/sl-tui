use std::io;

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
    pub(crate) fn open_help(
        &mut self,
        back: HelpBack,
        out: &mut io::Stdout,
    ) -> anyhow::Result<KeyResult> {
        self.mode = Mode::Help { back };
        self.help_renderer.set_lines(help_lines());
        self.help_renderer.scroll_top();
        self.draw(out)?;
        Ok(KeyResult::Continue)
    }

    /// Leave help for the view it was opened from. The stat page and
    /// help share `help_renderer`, so returning to the list must paint
    /// over the help text.
    fn close_help(&mut self, out: &mut io::Stdout) -> anyhow::Result<()> {
        let back = match self.mode {
            Mode::Help { back } => back,
            _ => HelpBack::Output,
        };
        match back {
            HelpBack::Files => {
                self.mode = Mode::Files;
                self.paint_file_list(true, out)?;
            }
            HelpBack::Smartlog => {
                self.mode = Mode::Smartlog;
                self.paint_smartlog(true, out)?;
            }
            HelpBack::Output => {
                self.mode = Mode::Output;
                self.draw(out)?;
            }
        }
        Ok(())
    }

    pub(crate) fn on_help_key(
        &mut self,
        key: KeyEvent,
        out: &mut io::Stdout,
    ) -> anyhow::Result<KeyResult> {
        let Some(action) = key_action(&key) else {
            return Ok(KeyResult::Continue);
        };
        match action {
            KeyAction::Quit | KeyAction::Help => {
                self.close_help(out)?;
                Ok(KeyResult::Continue)
            }
            KeyAction::Command => {
                let back = match self.mode {
                    Mode::Help { back } => back,
                    _ => HelpBack::Output,
                };
                self.begin_command(CommandBack::Help(back), out)
            }
            KeyAction::DismissMessage => {
                let Some(status) = self.output_status.as_deref() else {
                    return Ok(KeyResult::Continue);
                };
                if is_dismissable_status(status) {
                    self.output_status = self.search.match_label(self.renderer.lines());
                }
                Ok(KeyResult::Continue)
            }
            KeyAction::Refresh => Ok(KeyResult::Refresh),
            KeyAction::ContextLess | KeyAction::ContextMore => {
                let back = match self.mode {
                    Mode::Help { back } => back,
                    _ => HelpBack::Output,
                };
                match back {
                    HelpBack::Files => {
                        self.mode = Mode::Files;
                        let result = self.change_context(action, out)?;
                        self.paint_file_list(true, out)?;
                        Ok(result)
                    }
                    HelpBack::Smartlog => {
                        self.mode = Mode::Smartlog;
                        let result = self.change_context(action, out)?;
                        self.paint_smartlog(true, out)?;
                        Ok(result)
                    }
                    HelpBack::Output => {
                        self.mode = Mode::Output;
                        self.change_context(action, out)
                    }
                }
            }
            KeyAction::FileList | KeyAction::Smartlog => Ok(KeyResult::Continue),
            KeyAction::Dash => Ok(KeyResult::Continue),
            KeyAction::SearchForward
            | KeyAction::SearchBackward
            | KeyAction::SearchNext
            | KeyAction::SearchPrev
            | KeyAction::SetMark
            | KeyAction::GotoMark => Ok(KeyResult::Continue),
            KeyAction::Redraw => {
                self.frames.invalidate();
                self.draw(out)?;
                Ok(KeyResult::Continue)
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
                self.draw(out)?;
                Ok(KeyResult::Continue)
            }
        }
    }
}
