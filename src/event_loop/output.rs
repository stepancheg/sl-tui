use std::io;
use std::mem;

use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyModifiers;

use crate::event_loop::event_loop::EventLoop;
use crate::event_loop::keys::KeyAction;
use crate::event_loop::keys::apply_scroll_action;
use crate::event_loop::keys::is_dismissable_status;
use crate::event_loop::keys::key_action;
use crate::event_loop::mode::CommandBack;
use crate::event_loop::mode::HelpBack;
use crate::event_loop::mode::KeyResult;
use crate::event_loop::mode::Mode;
use crate::search::find::SearchOutcome;
use crate::search::find::search_next;
use crate::search::find::submit_prompt;
use crate::search::prompt::Prompt;
use crate::search::prompt::PromptOutcome;
use crate::search::state::CaseMode;
use crate::search::state::INVALID_PATTERN;
use crate::search::state::NO_PREVIOUS_SEARCH;
use crate::search::state::PATTERN_NOT_FOUND;
use crate::terminal::line::compile_search;
use crate::terminal::line::fold_case;
use crate::util::mark::MarkOp;
use crate::util::mark::NOT_SET;

impl EventLoop {
    fn resume_search_pattern(&mut self) {
        let entries = self.history.entries();
        self.search.resume_from_history(entries);
    }

    pub(crate) fn on_dash_key(
        &mut self,
        key: KeyEvent,
        out: &mut io::Stdout,
    ) -> anyhow::Result<KeyResult> {
        self.mode = Mode::Output;
        let option = match key.code {
            KeyCode::Char('i') if !key.modifiers.contains(KeyModifiers::CONTROL) => Some(false),
            KeyCode::Char('I') if !key.modifiers.contains(KeyModifiers::CONTROL) => Some(true),
            _ => None,
        };
        if let Some(always) = option {
            let anchor = self.search.anchor(self.renderer.lines());
            if always {
                self.search.toggle_ignore_case_always();
            } else {
                self.search.toggle_ignore_case();
            }
            self.search.reattach(self.renderer.lines(), anchor);
            let top_line = self.renderer.top_line_index();
            let bottom_line = self.renderer.bottom_line_index();
            self.search
                .select_visible_match(self.renderer.lines(), top_line, bottom_line);
            self.search.apply_highlight(&mut self.renderer);
            let status = self
                .search
                .case_mode()
                .status(self.search.match_label(self.renderer.lines()).as_deref());
            self.output_status = Some(status);
            self.draw(out)?;
            return Ok(KeyResult::Continue);
        }
        // Unknown option or cancel: drop the `-` prompt.
        self.output_status = self.search.match_label(self.renderer.lines());
        self.draw(out)?;
        Ok(KeyResult::Continue)
    }

    pub(crate) fn on_prompt_key(
        &mut self,
        key: KeyEvent,
        out: &mut io::Stdout,
    ) -> anyhow::Result<()> {
        let mut prompt = match mem::replace(&mut self.mode, Mode::Output) {
            Mode::Prompt(prompt) => prompt,
            other => {
                self.mode = other;
                return Ok(());
            }
        };
        match prompt.on_key(&key, self.history.entries()) {
            PromptOutcome::Editing => {
                self.mode = Mode::Prompt(prompt);
                self.draw(out)?;
            }
            PromptOutcome::Redraw => {
                self.mode = Mode::Prompt(prompt);
                self.frames.invalidate();
                self.draw(out)?;
            }
            PromptOutcome::Ignore => {
                self.mode = Mode::Prompt(prompt);
            }
            PromptOutcome::Cancel => {
                self.output_status = self.search.match_label(self.renderer.lines());
                self.draw(out)?;
            }
            PromptOutcome::Submit => {
                let forward = prompt.forward();
                let query = prompt.take_query();
                if query.is_empty() {
                    self.resume_search_pattern();
                } else {
                    let mode = self.search.case_mode();
                    let fold = fold_case(
                        &query,
                        mode == CaseMode::IgnoreCase,
                        mode == CaseMode::IgnoreCaseAlways,
                    );
                    if compile_search(&query, fold).is_ok() {
                        self.history.record(&query);
                    }
                }
                let outcome = submit_prompt(&mut self.renderer, &mut self.search, forward, query);
                self.show_search_outcome(outcome, out)?;
            }
        }
        Ok(())
    }

    fn begin_mark(&mut self, op: MarkOp, out: &mut io::Stdout) -> anyhow::Result<KeyResult> {
        self.mode = Mode::Mark(op);
        self.draw(out)?;
        Ok(KeyResult::Continue)
    }

    pub(crate) fn on_mark_key(
        &mut self,
        key: KeyEvent,
        op: MarkOp,
        out: &mut io::Stdout,
    ) -> anyhow::Result<KeyResult> {
        self.mode = Mode::Output;
        let name = match key.code {
            KeyCode::Char(c)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                c
            }
            _ => {
                self.output_status = self.search.match_label(self.renderer.lines());
                self.draw(out)?;
                return Ok(KeyResult::Continue);
            }
        };
        match op {
            MarkOp::Set => {
                self.marks.rows.insert(name, self.renderer.top_pos());
                self.output_status = self.search.match_label(self.renderer.lines());
                self.draw(out)?;
            }
            MarkOp::Goto => {
                let Some(pos) = self.marks.rows.get(&name).copied() else {
                    self.output_status = Some(NOT_SET.to_owned());
                    self.draw(out)?;
                    return Ok(KeyResult::Continue);
                };
                self.search.clear_match();
                self.search.apply_highlight(&mut self.renderer);
                self.output_status = None;
                self.renderer.scroll_to_pos(pos);
                self.draw(out)?;
            }
        }
        Ok(KeyResult::Continue)
    }

    pub(crate) async fn on_output_key(
        &mut self,
        key: KeyEvent,
        out: &mut io::Stdout,
    ) -> anyhow::Result<KeyResult> {
        let Some(action) = key_action(&key) else {
            return Ok(KeyResult::Continue);
        };
        match action {
            KeyAction::Dash => {
                self.mode = Mode::Dash;
                self.draw(out)?;
                Ok(KeyResult::Continue)
            }
            KeyAction::DismissMessage => {
                let Some(status) = self.output_status.as_deref() else {
                    return Ok(KeyResult::Continue);
                };
                if !is_dismissable_status(status) {
                    return Ok(KeyResult::Continue);
                }
                self.output_status = self.search.match_label(self.renderer.lines());
                self.draw(out)?;
                Ok(KeyResult::Continue)
            }
            KeyAction::Quit => Ok(KeyResult::Quit),
            KeyAction::Help => self.open_help(HelpBack::Output, out),
            KeyAction::Command => self.begin_command(CommandBack::Output, out),
            KeyAction::Refresh => Ok(KeyResult::Refresh),
            KeyAction::ContextLess | KeyAction::ContextMore => self.change_context(action, out),
            KeyAction::FileList => self.open_file_list(out),
            KeyAction::Smartlog => self.open_smartlog(out).await,
            KeyAction::SearchForward | KeyAction::SearchBackward => {
                let forward = matches!(action, KeyAction::SearchForward);
                self.mode = Mode::Prompt(Prompt::search(forward));
                self.draw(out)?;
                Ok(KeyResult::Continue)
            }
            KeyAction::SetMark => self.begin_mark(MarkOp::Set, out),
            KeyAction::GotoMark => self.begin_mark(MarkOp::Goto, out),
            KeyAction::SearchNext | KeyAction::SearchPrev => {
                let reverse = matches!(action, KeyAction::SearchPrev);
                self.resume_search_pattern();
                let outcome = search_next(&mut self.renderer, &mut self.search, reverse);
                self.show_search_outcome(outcome, out)?;
                Ok(KeyResult::Continue)
            }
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
                // Drop the selected hit so the next n/N searches from
                // the screen edge, like a fresh / or ?.
                self.search.clear_match();
                self.search.apply_highlight(&mut self.renderer);
                self.output_status = None;
                apply_scroll_action(&mut self.renderer, action);
                self.draw(out)?;
                Ok(KeyResult::Continue)
            }
        }
    }

    fn show_search_outcome(
        &mut self,
        outcome: SearchOutcome,
        out: &mut io::Stdout,
    ) -> anyhow::Result<()> {
        self.output_status = match outcome {
            SearchOutcome::Found => self.search.match_label(self.renderer.lines()),
            SearchOutcome::NotFound => match self.search.match_label(self.renderer.lines()) {
                Some(label) => {
                    let mut msg = String::from(PATTERN_NOT_FOUND);
                    msg.push(' ');
                    msg.push_str(&label);
                    Some(msg)
                }
                None => Some(PATTERN_NOT_FOUND.to_owned()),
            },
            SearchOutcome::NoPattern => Some(NO_PREVIOUS_SEARCH.to_owned()),
            SearchOutcome::InvalidPattern => Some(INVALID_PATTERN.to_owned()),
        };
        self.draw(out)?;
        Ok(())
    }
}
