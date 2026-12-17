use std::cmp;
use std::mem;

use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyModifiers;

use crate::diff::model::DiffOutput;
use crate::event_loop::command::begin_command;
use crate::event_loop::event_loop::EventLoop;
use crate::event_loop::files::open_file_list;
use crate::event_loop::help::open_help;
use crate::event_loop::keys::KeyAction;
use crate::event_loop::keys::apply_scroll_action;
use crate::event_loop::keys::is_dismissable_status;
use crate::event_loop::keys::key_action;
use crate::event_loop::mode::CommandBack;
use crate::event_loop::mode::HelpBack;
use crate::event_loop::mode::KeyResult;
use crate::event_loop::mode::Mode;
use crate::event_loop::smartlog::open_smartlog;
use crate::render::anchor::ScrollAnchor;
use crate::render::renderer::Renderer;
use crate::repo::repo::MAX_CONTEXT;
use crate::repo::repo::step_context;
use crate::search::find::SearchOutcome;
use crate::search::find::compile_search;
use crate::search::find::fold_case;
use crate::search::find::search_next;
use crate::search::find::submit_prompt;
use crate::search::history::store::History;
use crate::search::prompt::Prompt;
use crate::search::prompt::PromptOutcome;
use crate::search::state::CaseMode;
use crate::search::state::INVALID_PATTERN;
use crate::search::state::NO_PREVIOUS_SEARCH;
use crate::search::state::PATTERN_NOT_FOUND;
use crate::search::state::Search;
use crate::search::state::status_after_output;
use crate::term::bg::TerminalBg;
use crate::term::size::Size;
use crate::util::mark::MarkOp;
use crate::util::mark::Marks;
use crate::util::mark::NOT_SET;

/// State for the diff pager view (renderer, search, history, marks, status).
pub(crate) struct OutputState {
    pub(crate) renderer: Renderer,
    search: Search,
    pub(crate) history: History,
    /// Persistent left-hand status for the diff view (search count,
    /// `Pattern not found`, `context N`, case mode, mark error).
    pub(crate) status: Option<String>,
    marks: Marks,
    /// Latest snapshot, kept so the file-list mode can list paths and stats
    /// and context changes can re-slice hunks without re-running the diff.
    pub(crate) diff: DiffOutput,
    /// True once `diff` came from a real capture rather than a loading placeholder.
    pub(crate) has_snapshot: bool,
    /// Displayed unified-diff context lines (`u`/`U`).
    pub(crate) context: u32,
}

impl OutputState {
    pub(crate) fn new(
        terminal_bg: TerminalBg,
        size: Size,
        history: History,
        context: u32,
    ) -> OutputState {
        OutputState {
            renderer: Renderer::new(terminal_bg, size),
            search: Search::new(),
            history,
            status: None,
            marks: Marks::default(),
            diff: DiffOutput::message(""),
            has_snapshot: false,
            context,
        }
    }

    /// Step displayed unified-diff context. Returns `(next, changed)`.
    pub(crate) fn step_context(&mut self, increase: bool) -> (u32, bool) {
        self.set_context(step_context(self.context, increase))
    }

    /// Set displayed unified-diff context (clamped to [`MAX_CONTEXT`]).
    /// Returns `(clamped, changed)`.
    pub(crate) fn set_context(&mut self, context: u32) -> (u32, bool) {
        let next = cmp::min(context, MAX_CONTEXT);
        let changed = next != self.context;
        self.context = next;
        (next, changed)
    }

    /// Replace the diff snapshot while preserving search and mark anchors.
    pub(crate) fn apply_output(&mut self, output: DiffOutput) {
        self.diff = output;
        self.has_snapshot = true;
        self.reproject_diff();
    }

    /// Re-project the current diff snapshot at the current context size,
    /// preserving scroll, search, and mark anchors.
    pub(crate) fn reproject_diff(&mut self) {
        let anchor = self.search.anchor(self.renderer.lines());
        let mark_anchors: Vec<(char, ScrollAnchor)> = self
            .marks
            .rows
            .iter()
            .map(|(&name, &pos)| (name, self.renderer.anchor_at(pos)))
            .collect();
        self.renderer.set_diff(&self.diff, self.context);
        for (name, mark_anchor) in mark_anchors {
            self.marks
                .rows
                .insert(name, self.renderer.pos_for_anchor(&mark_anchor));
        }
        self.search.reattach(self.renderer.lines(), anchor);
        self.search.apply_highlight(&mut self.renderer);
        self.status = status_after_output(
            self.status.as_deref(),
            self.search.match_label(self.renderer.lines()),
        );
    }

    pub(crate) fn show_loading(&mut self, label: &str) {
        self.search.clear_match();
        self.diff = DiffOutput::message(label);
        self.has_snapshot = false;
        self.renderer.set_diff(&self.diff, self.context);
        self.search.apply_highlight(&mut self.renderer);
        self.renderer.scroll_top();
        self.status = None;
    }

    pub(crate) fn jump_to_file(&mut self, index: usize) {
        self.renderer.scroll_to_file(index);
        self.search.clear_match();
        self.search.apply_highlight(&mut self.renderer);
        self.status = None;
    }

    pub(crate) fn dismiss_status(&mut self) {
        let Some(status) = self.status.as_deref() else {
            return;
        };
        if is_dismissable_status(status) {
            self.status = self.search.match_label(self.renderer.lines());
        }
    }

    fn resume_search_pattern(&mut self) {
        let entries = self.history.entries();
        self.search.resume_from_history(entries);
    }

    fn show_search_outcome(&mut self, outcome: SearchOutcome) {
        self.status = match outcome {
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
    }
}

pub(crate) fn on_dash_key(el: &mut EventLoop, key: KeyEvent) -> KeyResult {
    el.mode = Mode::Output;
    let option = match key.code {
        KeyCode::Char('i') if !key.modifiers.contains(KeyModifiers::CONTROL) => Some(false),
        KeyCode::Char('I') if !key.modifiers.contains(KeyModifiers::CONTROL) => Some(true),
        _ => None,
    };
    if let Some(always) = option {
        let anchor = el.output.search.anchor(el.output.renderer.lines());
        if always {
            el.output.search.toggle_ignore_case_always();
        } else {
            el.output.search.toggle_ignore_case();
        }
        el.output
            .search
            .reattach(el.output.renderer.lines(), anchor);
        let top_line = el.output.renderer.top_line_index();
        let bottom_line = el.output.renderer.bottom_line_index();
        el.output
            .search
            .select_visible_match(el.output.renderer.lines(), top_line, bottom_line);
        el.output.search.apply_highlight(&mut el.output.renderer);
        let status = el.output.search.case_mode().status(
            el.output
                .search
                .match_label(el.output.renderer.lines())
                .as_deref(),
        );
        el.output.status = Some(status);
        return KeyResult::Continue;
    }
    // Unknown option or cancel: drop the `-` prompt.
    el.output.status = el.output.search.match_label(el.output.renderer.lines());
    KeyResult::Continue
}

pub(crate) fn on_prompt_key(el: &mut EventLoop, key: KeyEvent) {
    let mut prompt = match mem::replace(&mut el.mode, Mode::Output) {
        Mode::Prompt(prompt) => prompt,
        other => {
            el.mode = other;
            return;
        }
    };
    match prompt.on_key(&key, el.output.history.entries()) {
        PromptOutcome::Editing | PromptOutcome::Ignore => {
            el.mode = Mode::Prompt(prompt);
        }
        PromptOutcome::Redraw => {
            el.mode = Mode::Prompt(prompt);
            el.frames.invalidate();
        }
        PromptOutcome::Cancel => {
            el.output.status = el.output.search.match_label(el.output.renderer.lines());
        }
        PromptOutcome::Submit => {
            let forward = prompt.forward();
            let query = prompt.take_query();
            if query.is_empty() {
                el.output.resume_search_pattern();
            } else {
                let mode = el.output.search.case_mode();
                let fold = fold_case(
                    &query,
                    mode == CaseMode::IgnoreCase,
                    mode == CaseMode::IgnoreCaseAlways,
                );
                if compile_search(&query, fold).is_ok() {
                    el.output.history.record(&query);
                }
            }
            let outcome = submit_prompt(
                &mut el.output.renderer,
                &mut el.output.search,
                forward,
                query,
            );
            el.output.show_search_outcome(outcome);
        }
    }
}

fn begin_mark(el: &mut EventLoop, op: MarkOp) -> KeyResult {
    el.mode = Mode::Mark(op);
    KeyResult::Continue
}

pub(crate) fn on_mark_key(el: &mut EventLoop, key: KeyEvent, op: MarkOp) -> KeyResult {
    el.mode = Mode::Output;
    let name = match key.code {
        KeyCode::Char(c)
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            c
        }
        _ => {
            el.output.status = el.output.search.match_label(el.output.renderer.lines());
            return KeyResult::Continue;
        }
    };
    match op {
        MarkOp::Set => {
            el.output
                .marks
                .rows
                .insert(name, el.output.renderer.top_pos());
            el.output.status = el.output.search.match_label(el.output.renderer.lines());
        }
        MarkOp::Goto => {
            let Some(pos) = el.output.marks.rows.get(&name).copied() else {
                el.output.status = Some(NOT_SET.to_owned());
                return KeyResult::Continue;
            };
            el.output.search.clear_match();
            el.output.search.apply_highlight(&mut el.output.renderer);
            el.output.status = None;
            el.output.renderer.scroll_to_pos(pos);
        }
    }
    KeyResult::Continue
}

pub(crate) async fn on_output_key(el: &mut EventLoop, key: KeyEvent) -> KeyResult {
    let Some(action) = key_action(&key) else {
        return KeyResult::Continue;
    };
    match action {
        KeyAction::Dash => {
            el.mode = Mode::Dash;
            KeyResult::Continue
        }
        KeyAction::DismissMessage => {
            el.output.dismiss_status();
            KeyResult::Continue
        }
        KeyAction::Quit => KeyResult::Quit,
        KeyAction::Help => open_help(el, HelpBack::Output),
        KeyAction::Command => begin_command(el, CommandBack::Output),
        KeyAction::Refresh => KeyResult::Refresh,
        KeyAction::ContextLess | KeyAction::ContextMore => el.change_context(action),
        KeyAction::FileList => open_file_list(el),
        KeyAction::Smartlog => open_smartlog(el).await,
        KeyAction::SearchForward | KeyAction::SearchBackward => {
            let forward = matches!(action, KeyAction::SearchForward);
            el.mode = Mode::Prompt(Prompt::search(forward));
            KeyResult::Continue
        }
        KeyAction::SetMark => begin_mark(el, MarkOp::Set),
        KeyAction::GotoMark => begin_mark(el, MarkOp::Goto),
        KeyAction::SearchNext | KeyAction::SearchPrev => {
            let reverse = matches!(action, KeyAction::SearchPrev);
            el.output.resume_search_pattern();
            let outcome = search_next(&mut el.output.renderer, &mut el.output.search, reverse);
            el.output.show_search_outcome(outcome);
            KeyResult::Continue
        }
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
            // Drop the selected hit so the next n/N searches from
            // the screen edge, like a fresh / or ?.
            el.output.search.clear_match();
            el.output.search.apply_highlight(&mut el.output.renderer);
            el.output.status = None;
            apply_scroll_action(&mut el.output.renderer, action);
            KeyResult::Continue
        }
        KeyAction::CursorPageTop | KeyAction::CursorPageMiddle | KeyAction::CursorPageBottom => {
            KeyResult::Continue
        }
    }
}
