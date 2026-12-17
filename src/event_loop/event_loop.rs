use std::io;
use std::io::Write;
use std::mem;

use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyEventKind;
use tokio::sync::mpsc::Receiver;
use tokio_util::task::AbortOnDropHandle;

use crate::arc_error;
use crate::arc_error::ArcResult;
use crate::diff::model::DiffOutput;
use crate::event_loop::capture::CaptureState;
use crate::event_loop::command::on_command_key;
use crate::event_loop::event::AppEvent;
use crate::event_loop::event::EventSource;
use crate::event_loop::files::FileListState;
use crate::event_loop::files::on_files_key;
use crate::event_loop::files::open_file_list;
use crate::event_loop::help::on_help_key;
use crate::event_loop::keys::KeyAction;
use crate::event_loop::mode::CommandBack;
use crate::event_loop::mode::ExternalCommand;
use crate::event_loop::mode::KeyResult;
use crate::event_loop::mode::Mode;
use crate::event_loop::output::OutputState;
use crate::event_loop::output::on_dash_key;
use crate::event_loop::output::on_mark_key;
use crate::event_loop::output::on_output_key;
use crate::event_loop::output::on_prompt_key;
use crate::event_loop::smartlog::SmartlogState;
use crate::event_loop::smartlog::enter_smartlog_with_view;
use crate::event_loop::smartlog::on_smartlog_key;
use crate::event_loop::smartlog::open_smartlog;
use crate::event_loop::smartlog::refresh_smartlog_after_command;
use crate::render::bar::StatusBar;
use crate::render::renderer::Renderer;
use crate::repo::pr_status::actor::PrStatusBatch;
use crate::repo::sl::command::WorkingCopyStatus;
use crate::repo::sl::smartlog::SmartlogView;
use crate::repo::sl::smartlog_actor::SmartlogPollMsg;
use crate::search::history::store::History;
use crate::term::bg::TerminalBg;
use crate::term::fullscreen::frame::Frame;
use crate::term::fullscreen::frame_renderer::FrameRenderer;
use crate::term::guard::TerminalGuard;
use crate::term::height::Height;
use crate::term::key_reader::KeyReader;
use crate::term::size::Size;
use crate::term::size::terminal_size;
use crate::term::width::Width;

enum EventResult {
    Continue,
    Quit,
    CaptureClosed,
    Refresh,
    RunExternal(ExternalCommand),
}

/// First snapshot captured on the primary screen before entering alt mode.
pub(crate) enum StartSnapshot {
    Diff(DiffOutput),
    Smartlog(SmartlogView),
}

/// Active base view whose pager occupies the screen body.
#[derive(Clone, Copy)]
enum BaseView {
    Output,
    Files,
    Smartlog,
    Help,
}

/// Which view to show when the pager starts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StartView {
    Diff,
    Stat,
    Tree,
}

/// On-screen state for output, help, and the search prompt.
pub(crate) struct EventLoop {
    pub(crate) output: OutputState,
    pub(crate) files: FileListState,
    pub(crate) smartlog: SmartlogState,
    pub(crate) help_renderer: Renderer,
    /// Terminal frame presenter shared by both renderers.
    pub(crate) frames: FrameRenderer,
    pub(crate) capture: CaptureState,
    /// Error message shown on the status bar until the next key press,
    /// surviving background refreshes.
    pub(crate) status_error: Option<String>,
    pub(crate) mode: Mode,
    pub(crate) size: Size,
    /// View to open after the first diff snapshot is applied.
    start_view: StartView,
}

impl EventLoop {
    pub(crate) fn new(
        terminal_bg: TerminalBg,
        history: History,
        size: Size,
        capture: CaptureState,
        initial_context: u32,
        start_view: StartView,
        smartlog: SmartlogState,
    ) -> EventLoop {
        EventLoop {
            output: OutputState::new(terminal_bg, size, history, initial_context),
            files: FileListState::new(),
            smartlog,
            help_renderer: Renderer::new(terminal_bg, size),
            frames: FrameRenderer::new(),
            capture,
            status_error: None,
            mode: Mode::Output,
            size,
            start_view,
        }
    }

    pub(crate) async fn run(
        mut self,
        guard: &mut TerminalGuard,
        first_snapshot: StartSnapshot,
        output_rx: Receiver<DiffOutput>,
        keys: KeyReader,
        capture_task: AbortOnDropHandle<()>,
        smartlog_rx: Option<Receiver<SmartlogPollMsg>>,
        smartlog_status_rx: Option<Receiver<WorkingCopyStatus>>,
        pr_result_rx: Receiver<PrStatusBatch>,
    ) -> ArcResult<()> {
        let result = self
            .run_loop(
                guard,
                first_snapshot,
                output_rx,
                keys,
                capture_task,
                smartlog_rx,
                smartlog_status_rx,
                pr_result_rx,
            )
            .await;
        self.output.history.shutdown().await;
        result
    }

    async fn run_loop(
        &mut self,
        guard: &mut TerminalGuard,
        first_snapshot: StartSnapshot,
        output_rx: Receiver<DiffOutput>,
        keys: KeyReader,
        capture_task: AbortOnDropHandle<()>,
        smartlog_rx: Option<Receiver<SmartlogPollMsg>>,
        smartlog_status_rx: Option<Receiver<WorkingCopyStatus>>,
        pr_result_rx: Receiver<PrStatusBatch>,
    ) -> ArcResult<()> {
        let mut events = EventSource::new(
            output_rx,
            smartlog_rx,
            smartlog_status_rx,
            pr_result_rx,
            keys,
        );
        let mut out = io::stdout();
        match first_snapshot {
            StartSnapshot::Diff(first_lines) => {
                self.on_command_output(first_lines);
                self.open_start_view().await?;
            }
            StartSnapshot::Smartlog(view) => {
                let loading = format!("loading {}", self.capture.mode_status());
                self.output.show_loading(&loading);
                self.start_view = StartView::Diff;
                enter_smartlog_with_view(self, view);
            }
        }
        loop {
            self.draw(&mut out)?;
            let mut next = Some(events.next().await?);
            let mut drained = 0usize;
            while let Some(event) = next {
                match self.handle_event(event).await {
                    EventResult::Continue => {}
                    EventResult::Quit => {
                        // `capture_task` and the key reader abort on drop.
                        return Ok(());
                    }
                    EventResult::CaptureClosed => {
                        // Capture loop exited (receiver dropped or task ended).
                        capture_task.await?;
                        return Ok(());
                    }
                    EventResult::Refresh => {
                        // Wakes the interval wait. A permit is stored if a
                        // capture is in progress, so the next wait is skipped.
                        self.capture.refresh();
                        // Draw right away so loading/context state is visible.
                        break;
                    }
                    EventResult::RunExternal(cmd) => {
                        events.suspend_keys();
                        let succeeded =
                            guard.run_in_main_screen(&cmd.program, &cmd.args, &cmd.display)?;
                        events.resume_keys();
                        if let Ok(size) = terminal_size() {
                            self.size = size;
                            self.output.renderer.update_size(self.size);
                            self.help_renderer.update_size(self.size);
                        }
                        self.frames.invalidate();
                        self.capture.refresh();
                        if matches!(self.mode, Mode::Smartlog) {
                            refresh_smartlog_after_command(
                                self,
                                succeeded && cmd.select_current_smartlog,
                            )
                            .await;
                        }
                        break;
                    }
                }
                drained += 1;
                // Cap draining per frame so a sustained input stream still repaints smoothly.
                if drained >= 64 {
                    break;
                }
                next = events.try_next().await?;
            }
        }
    }

    async fn handle_event(&mut self, event: AppEvent) -> EventResult {
        match event {
            AppEvent::Output(output) => {
                self.on_command_output(output);
                EventResult::Continue
            }
            AppEvent::CaptureClosed => EventResult::CaptureClosed,
            AppEvent::SmartlogPoll(msg) => {
                self.smartlog.on_poll(
                    msg,
                    matches!(self.mode, Mode::Smartlog),
                    &mut self.help_renderer,
                    self.size.width,
                );
                EventResult::Continue
            }
            AppEvent::SmartlogStatus(status) => {
                self.smartlog.on_working_copy_status(status);
                EventResult::Continue
            }
            AppEvent::PrStatuses(batch) => {
                self.smartlog.on_pr_statuses(
                    batch,
                    matches!(self.mode, Mode::Smartlog),
                    &mut self.help_renderer,
                    self.size.width,
                );
                EventResult::Continue
            }
            AppEvent::PrStatusTick => {
                if self.smartlog.is_live() {
                    self.smartlog.request_pr_statuses();
                }
                EventResult::Continue
            }
            AppEvent::Key(key) => match self.on_key(key).await {
                KeyResult::Continue => EventResult::Continue,
                KeyResult::Quit => EventResult::Quit,
                KeyResult::Refresh => EventResult::Refresh,
                KeyResult::RunExternal(cmd) => EventResult::RunExternal(cmd),
            },
            AppEvent::Resize(cols, rows) => {
                self.on_resize(cols, rows);
                EventResult::Continue
            }
            AppEvent::Paste(text) => {
                self.on_paste(&text);
                EventResult::Continue
            }
        }
    }

    fn base_view(&self) -> BaseView {
        match self.mode {
            Mode::Output | Mode::Prompt(_) | Mode::Dash | Mode::Mark(_) => BaseView::Output,
            Mode::Files => BaseView::Files,
            Mode::Smartlog => BaseView::Smartlog,
            Mode::Help { .. } => BaseView::Help,
            Mode::Command { back, .. } => match back {
                CommandBack::Output => BaseView::Output,
                CommandBack::Files => BaseView::Files,
                CommandBack::Smartlog => BaseView::Smartlog,
                CommandBack::Help(_) => BaseView::Help,
            },
        }
    }

    fn compose_frame(&self) -> Frame {
        let (pager, default_left, mode_str, note_str) = match self.base_view() {
            BaseView::Output => {
                let left = self.output.status.clone().unwrap_or_default();
                let mode = self.capture.status_mode_text();
                let note =
                    untracked_status_note(self.output.diff.untracked().len()).unwrap_or_default();
                (&self.output.renderer, left, mode, note)
            }
            BaseView::Files => {
                let left = String::from(self.files.hint(&self.output.diff));
                let mode = self.capture.status_mode_text();
                (&self.help_renderer, left, mode, String::new())
            }
            BaseView::Smartlog => {
                let left = self.smartlog.enter_hint(self.capture.tool);
                let note = match self.smartlog.working_copy_status() {
                    Some(status) => status.status_note().unwrap_or(""),
                    None => "L",
                };
                (
                    &self.help_renderer,
                    left,
                    String::from("(R)"),
                    note.to_owned(),
                )
            }
            BaseView::Help => (
                &self.help_renderer,
                String::new(),
                String::new(),
                String::new(),
            ),
        };

        let mut left = match &self.status_error {
            Some(err) => err.clone(),
            None => default_left,
        };
        let mut caret = None;
        let mut overlay = Vec::new();
        match &self.mode {
            Mode::Prompt(prompt) => {
                left = prompt.status_label();
                caret = Some(prompt.caret_cols());
            }
            Mode::Command { widget, .. } => {
                left = widget.status_label();
                caret = Some(widget.caret_cols());
                let max_rows = usize::try_from(self.size.height.0.saturating_sub(1)).unwrap_or(0);
                overlay = widget.completion_rows(pager.terminal_bg(), self.size.width, max_rows);
            }
            Mode::Dash => {
                left = String::from("-");
            }
            Mode::Mark(op) => {
                left = op.prompt_label().to_owned();
            }
            Mode::Output | Mode::Help { .. } | Mode::Files | Mode::Smartlog => {}
        }

        let bar = StatusBar {
            left: &left,
            caret,
            mode: &mode_str,
            note: &note_str,
        };
        pager.compose_frame(bar, &overlay)
    }

    fn draw(&mut self, out: &mut impl Write) -> ArcResult<()> {
        let frame = self.compose_frame();
        self.frames.render(out, frame)
    }

    fn on_resize(&mut self, cols: u16, rows: u16) {
        self.size = Size {
            width: Width(u32::from(cols)),
            height: Height(u32::from(rows)),
        };
        self.output.renderer.update_size(self.size);
        self.help_renderer.update_size(self.size);
        self.frames.invalidate();
    }

    fn on_command_output(&mut self, output: DiffOutput) {
        self.files.retain_selection(&self.output.diff, &output);
        self.output.apply_output(output);
        if matches!(self.base_view(), BaseView::Files) {
            self.files.sync(
                &self.output.diff,
                self.capture.shows_preamble(),
                &mut self.help_renderer,
                self.size.width,
                false,
            );
        }
    }

    async fn open_start_view(&mut self) -> ArcResult<()> {
        let start = self.start_view;
        self.start_view = StartView::Diff;
        match start {
            StartView::Diff => Ok(()),
            StartView::Stat => {
                open_file_list(self);
                Ok(())
            }
            StartView::Tree => {
                open_smartlog(self).await;
                if matches!(self.mode, Mode::Smartlog) {
                    return Ok(());
                }
                match self.status_error.as_deref() {
                    Some(msg) => Err(arc_error!("{msg}")),
                    None => Err(arc_error!("smartlog failed")),
                }
            }
        }
    }

    async fn on_key(&mut self, key: KeyEvent) -> KeyResult {
        if key.kind == KeyEventKind::Press && self.status_error.is_some() {
            mem::take(&mut self.status_error);
            if key.code == KeyCode::Esc {
                return KeyResult::Continue;
            }
        }
        match &self.mode {
            Mode::Prompt(_) => {
                on_prompt_key(self, key);
                KeyResult::Continue
            }
            Mode::Command { .. } => on_command_key(self, key).await,
            Mode::Dash => on_dash_key(self, key),
            Mode::Mark(op) => {
                let op = *op;
                on_mark_key(self, key, op)
            }
            Mode::Help { .. } => on_help_key(self, key),
            Mode::Files => on_files_key(self, key).await,
            Mode::Smartlog => on_smartlog_key(self, key).await,
            Mode::Output => on_output_key(self, key).await,
        }
    }

    fn on_paste(&mut self, text: &str) {
        match mem::replace(&mut self.mode, Mode::Output) {
            Mode::Prompt(mut prompt) => {
                prompt.insert_pasted(text);
                self.mode = Mode::Prompt(prompt);
            }
            Mode::Command { mut widget, back } => {
                widget.insert_pasted(text);
                self.mode = Mode::Command { widget, back };
            }
            other => {
                self.mode = other;
            }
        }
    }

    pub(crate) fn change_context(&mut self, action: KeyAction) -> KeyResult {
        let increase = matches!(action, KeyAction::ContextMore);
        let (next, changed) = self.output.step_context(increase);
        if changed {
            self.output.reproject_diff();
        }
        self.output.status = Some(format!("context {next}"));
        KeyResult::Continue
    }

    /// Set displayed unified-diff context and re-project immediately.
    pub(crate) fn set_context(&mut self, context: u32) {
        let (next, changed) = self.output.set_context(context);
        if changed {
            self.output.reproject_diff();
        }
        self.output.status = Some(format!("context {next}"));
    }
}

/// Status-bar note for the diff view. Hidden when there are none.
fn untracked_status_note(count: usize) -> Option<String> {
    if count == 0 {
        None
    } else {
        Some(format!("{count} untracked"))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::Mutex;

    use crossterm::event::KeyCode;
    use crossterm::event::KeyEvent;
    use crossterm::event::KeyEventKind;
    use crossterm::event::KeyEventState;
    use crossterm::event::KeyModifiers;
    use tokio::sync::mpsc;

    use crate::capture::spec::CaptureSpec;
    use crate::capture::worker::CaptureControl;
    use crate::diff::parse::parse_diff;
    use crate::event_loop::capture::CaptureState;
    use crate::event_loop::event::AppEvent;
    use crate::event_loop::event_loop::EventLoop;
    use crate::event_loop::event_loop::EventResult;
    use crate::event_loop::event_loop::StartView;
    use crate::event_loop::mode::HelpBack;
    use crate::event_loop::mode::KeyResult;
    use crate::event_loop::mode::Mode;
    use crate::event_loop::smartlog::SmartlogState;
    use crate::event_loop::smartlog::enter_smartlog_with_view;
    use crate::repo::digest::CommitDigest;
    use crate::repo::forge::Forge;
    use crate::repo::repo::DiffTool;
    use crate::repo::sl::command::WorkingCopyStatus;
    use crate::repo::sl::smartlog::SmartlogCommit;
    use crate::repo::sl::smartlog::SmartlogRow;
    use crate::repo::sl::smartlog::SmartlogRowKind;
    use crate::repo::sl::smartlog::SmartlogView;
    use crate::repo::sl::smartlog_actor::SmartlogPollControl;
    use crate::search::history::store::History;
    use crate::term::bg::TerminalBg;
    use crate::term::height::Height;
    use crate::term::size::Size;
    use crate::term::width::Width;
    use crate::util::time::ts_secs::TimestampsSecs;

    struct Harness {
        el: EventLoop,
        spec: Arc<Mutex<CaptureSpec>>,
    }

    impl Harness {
        fn new(diff_bytes: &[u8]) -> Harness {
            let spec = Arc::new(Mutex::new(CaptureSpec::Live {
                tool: DiffTool::Sl,
                rev: None,
            }));
            let (poll, _wake_rx, _status_wake_rx) = SmartlogPollControl::pair();
            let (capture_control, _capture_active, _refresh_rx) = CaptureControl::pair(true);
            let (pr_status_tx, _pr_status_rx) = mpsc::unbounded_channel();
            let size = Size {
                width: Width(80),
                height: Height(12),
            };
            let capture = CaptureState::new(Arc::clone(&spec), Some(DiffTool::Sl), capture_control);
            let smartlog = SmartlogState::new(poll, pr_status_tx);
            let mut el = EventLoop::new(
                TerminalBg::Dark,
                History::in_memory(),
                size,
                capture,
                3,
                StartView::Diff,
                smartlog,
            );
            el.on_command_output(parse_diff(diff_bytes));
            Harness { el, spec }
        }

        async fn press(&mut self, code: KeyCode) -> KeyResult {
            let key = KeyEvent {
                code,
                modifiers: KeyModifiers::NONE,
                kind: KeyEventKind::Press,
                state: KeyEventState::NONE,
            };
            self.el.on_key(key).await
        }

        async fn type_str(&mut self, text: &str) {
            for ch in text.chars() {
                let res = self.press(KeyCode::Char(ch)).await;
                assert_eq!(true, matches!(res, KeyResult::Continue));
            }
        }
    }

    fn two_file_diff() -> Vec<u8> {
        let mut text = String::new();
        for name in ["aaa.txt", "bbb.txt"] {
            text.push_str(&format!(
                "diff --git a/{name} b/{name}\n--- a/{name}\n+++ b/{name}\n@@ -1,20 +1,20 @@\n"
            ));
            for i in 0..20 {
                text.push_str(&format!(" {name}-line{i}\n"));
            }
        }
        text.into_bytes()
    }

    fn single_file_diff(name: &str) -> Vec<u8> {
        let mut text = format!(
            "diff --git a/{name} b/{name}\n--- a/{name}\n+++ b/{name}\n@@ -1,20 +1,20 @@\n"
        );
        for i in 0..20 {
            text.push_str(&format!(" {name}-line{i}\n"));
        }
        text.into_bytes()
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_mode_transitions_files_and_help() {
        let mut h = Harness::new(&two_file_diff());
        assert_eq!(true, matches!(h.el.mode, Mode::Output));

        // Open file list, move to file 1, Enter jumps to file 1 in Output.
        let res = h.press(KeyCode::Char('s')).await;
        assert_eq!(true, matches!(res, KeyResult::Continue));
        assert_eq!(true, matches!(h.el.mode, Mode::Files));
        assert_eq!(0, h.el.files.index);

        h.press(KeyCode::Char('j')).await;
        assert_eq!(1, h.el.files.index);

        h.press(KeyCode::Enter).await;
        assert_eq!(true, matches!(h.el.mode, Mode::Output));
        assert_eq!(Some(1), h.el.output.renderer.current_file_index());

        // Help from Output returns to Output on q (without quitting).
        h.press(KeyCode::Char('h')).await;
        assert_eq!(
            true,
            matches!(
                h.el.mode,
                Mode::Help {
                    back: HelpBack::Output
                }
            )
        );
        let res = h.press(KeyCode::Char('q')).await;
        assert_eq!(true, matches!(res, KeyResult::Continue));
        assert_eq!(true, matches!(h.el.mode, Mode::Output));

        // Help from Files returns to Files on q.
        h.press(KeyCode::Char('s')).await;
        h.press(KeyCode::Char('h')).await;
        assert_eq!(
            true,
            matches!(
                h.el.mode,
                Mode::Help {
                    back: HelpBack::Files
                }
            )
        );
        let res = h.press(KeyCode::Char('q')).await;
        assert_eq!(true, matches!(res, KeyResult::Continue));
        assert_eq!(true, matches!(h.el.mode, Mode::Files));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_search_prompt_paste_and_case_mode() {
        let mut h = Harness::new(&two_file_diff());

        h.press(KeyCode::Char('/')).await;
        assert_eq!(true, matches!(h.el.mode, Mode::Prompt(_)));
        h.el.on_paste("bbb.txt-line3");
        h.press(KeyCode::Enter).await;

        assert_eq!(true, matches!(h.el.mode, Mode::Output));
        assert_eq!(Some("[1/1]"), h.el.output.status.as_deref());
        assert_eq!(
            &[String::from("bbb.txt-line3")],
            h.el.output.history.entries()
        );

        // `-i` toggles ignore-case and shows case status; Esc dismisses back to match label.
        h.press(KeyCode::Char('-')).await;
        assert_eq!(true, matches!(h.el.mode, Mode::Dash));
        h.press(KeyCode::Char('i')).await;
        assert_eq!(true, matches!(h.el.mode, Mode::Output));
        assert_eq!(
            true,
            h.el.output
                .status
                .as_deref()
                .is_some_and(|s| s.contains("case"))
        );

        h.press(KeyCode::Esc).await;
        assert_eq!(Some("[1/1]"), h.el.output.status.as_deref());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_marks_survive_output_refresh() {
        let mut h = Harness::new(&two_file_diff());

        // Jump to second file and step into its body, then set mark 'a'.
        h.el.output.renderer.scroll_to_file(1);
        h.press(KeyCode::Char('j')).await;
        h.press(KeyCode::Char('j')).await;
        let expected_line =
            h.el.output.renderer.lines()[h.el.output.renderer.top_pos().line].plain_text();
        assert_eq!(" bbb.txt-line1", expected_line);

        h.press(KeyCode::Char('m')).await;
        assert_eq!(true, matches!(h.el.mode, Mode::Mark(_)));
        h.press(KeyCode::Char('a')).await;
        assert_eq!(true, matches!(h.el.mode, Mode::Output));

        // Scroll to top and refresh diff with first file removed.
        h.press(KeyCode::Char('g')).await;
        h.el.on_command_output(parse_diff(&single_file_diff("bbb.txt")));

        // `'a` jumps back to the anchored line in bbb.txt.
        h.press(KeyCode::Char('\'')).await;
        h.press(KeyCode::Char('a')).await;
        let actual_line =
            h.el.output.renderer.lines()[h.el.output.renderer.top_pos().line].plain_text();
        assert_eq!(expected_line, actual_line);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_colon_command_and_error_dismissal() {
        let mut h = Harness::new(&two_file_diff());

        // `:diff -c abc` updates CaptureSpec and requests refresh.
        h.press(KeyCode::Char(':')).await;
        assert_eq!(true, matches!(h.el.mode, Mode::Command { .. }));
        h.type_str("diff -c abc").await;
        let res = h.press(KeyCode::Enter).await;
        assert_eq!(true, matches!(res, KeyResult::Refresh));
        assert_eq!(true, matches!(h.el.mode, Mode::Output));
        assert_eq!(
            CaptureSpec::Commit {
                tool: DiffTool::Sl,
                commit: String::from("abc"),
            },
            *h.spec.lock().unwrap()
        );

        // Unknown command sets status_error; Esc clears it without closing the view.
        h.press(KeyCode::Char(':')).await;
        h.type_str("nosuchcmd").await;
        h.press(KeyCode::Enter).await;
        assert_eq!(true, h.el.status_error.is_some());
        assert_eq!(true, matches!(h.el.mode, Mode::Output));

        let res = h.press(KeyCode::Esc).await;
        assert_eq!(true, matches!(res, KeyResult::Continue));
        assert_eq!(None, h.el.status_error);

        // `:help` from Files opens Help returning to Files.
        h.press(KeyCode::Char('s')).await;
        h.press(KeyCode::Char(':')).await;
        h.type_str("help").await;
        h.press(KeyCode::Enter).await;
        assert_eq!(
            true,
            matches!(
                h.el.mode,
                Mode::Help {
                    back: HelpBack::Files
                }
            )
        );

        // `:!echo hi` switches prompt to `!` and runs the command in a shell.
        h.press(KeyCode::Char('q')).await;
        h.press(KeyCode::Char(':')).await;
        h.press(KeyCode::Char('!')).await;
        h.type_str("echo hi").await;
        let res = h.press(KeyCode::Enter).await;
        let KeyResult::RunExternal(cmd) = res else {
            panic!("expected RunExternal");
        };
        assert_eq!(vec![String::from("-c"), String::from("echo hi")], cmd.args);
        assert_eq!("echo hi", cmd.display);
        assert_eq!(false, cmd.select_current_smartlog);
        assert_eq!(true, matches!(h.el.mode, Mode::Files));

        // Empty `:!` closes without running anything.
        h.press(KeyCode::Char(':')).await;
        h.press(KeyCode::Char('!')).await;
        let res = h.press(KeyCode::Enter).await;
        assert_eq!(true, matches!(res, KeyResult::Continue));
        assert_eq!(true, matches!(h.el.mode, Mode::Files));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_land_command_uses_selected_pr_or_explicit_number() {
        let mut h = Harness::new(b"");

        // `:land` with no argument outside smartlog sets an error.
        h.press(KeyCode::Char(':')).await;
        h.type_str("land").await;
        let res = h.press(KeyCode::Enter).await;
        assert_eq!(true, matches!(res, KeyResult::Continue));
        assert_eq!(Some("land requires smartlog"), h.el.status_error.as_deref());
        h.el.status_error = None;

        let make_view = |forge: Option<Forge>| SmartlogView {
            commits: vec![
                SmartlogCommit {
                    node: CommitDigest(String::from("aaaa")),
                    parents: Vec::new(),
                    phase: String::from("draft"),
                    bookmarks: Vec::new(),
                    desc: String::from("with pr"),
                    github_pr: Some(2078530),
                    author: String::from("st"),
                    date_unix: TimestampsSecs(0),
                    current: true,
                },
                SmartlogCommit {
                    node: CommitDigest(String::from("bbbb")),
                    parents: Vec::new(),
                    phase: String::from("draft"),
                    bookmarks: Vec::new(),
                    desc: String::from("no pr"),
                    github_pr: None,
                    author: String::from("st"),
                    date_unix: TimestampsSecs(0),
                    current: false,
                },
            ],
            rows: Vec::new(),
            forge,
        };

        // In smartlog on Origin, `:land` merges the selected commit's PR.
        h.el.mode = Mode::Smartlog;
        h.el.smartlog.set_view_for_test(
            make_view(Some(Forge::Origin {
                org: String::from("spacexsi"),
                name: String::from("xai"),
            })),
            0,
        );
        h.press(KeyCode::Char(':')).await;
        h.type_str("land").await;
        let res = h.press(KeyCode::Enter).await;
        let KeyResult::RunExternal(cmd) = res else {
            panic!("expected RunExternal");
        };
        assert_eq!("origin", cmd.program);
        assert_eq!(
            vec![
                String::from("pr"),
                String::from("merge"),
                String::from("2078530"),
                String::from("-R"),
                String::from("spacexsi/xai"),
            ],
            cmd.args
        );
        assert_eq!("origin pr merge 2078530 -R spacexsi/xai", cmd.display);
        assert_eq!(false, cmd.select_current_smartlog);
        assert_eq!(true, matches!(h.el.mode, Mode::Smartlog));

        // Explicit PR number overrides selection (even on a commit with no PR).
        h.el.smartlog.set_view_for_test(
            make_view(Some(Forge::Origin {
                org: String::from("spacexsi"),
                name: String::from("xai"),
            })),
            1,
        );
        h.press(KeyCode::Char(':')).await;
        h.type_str("land #99").await;
        let res = h.press(KeyCode::Enter).await;
        let KeyResult::RunExternal(cmd) = res else {
            panic!("expected RunExternal");
        };
        assert_eq!("origin pr merge 99 -R spacexsi/xai", cmd.display);

        // Selected commit without a PR fails with a clear message.
        h.press(KeyCode::Char(':')).await;
        h.type_str("land").await;
        let res = h.press(KeyCode::Enter).await;
        assert_eq!(true, matches!(res, KeyResult::Continue));
        assert_eq!(
            Some("selected commit has no PR"),
            h.el.status_error.as_deref()
        );
        h.el.status_error = None;

        // GitHub repo is rejected.
        h.el.smartlog.set_view_for_test(
            make_view(Some(Forge::GitHub {
                owner: String::from("stepancheg"),
                repo: String::from("sl-tui"),
            })),
            0,
        );
        h.press(KeyCode::Char(':')).await;
        h.type_str("land").await;
        let res = h.press(KeyCode::Enter).await;
        assert_eq!(true, matches!(res, KeyResult::Continue));
        assert_eq!(
            Some("land requires an Origin repository"),
            h.el.status_error.as_deref()
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_smartlog_at_key_selects_and_scrolls_to_current_commit() {
        let mut h = Harness::new(b"");

        let make_view = |current_index: Option<usize>| {
            let mut commits = Vec::new();
            let mut rows = Vec::new();
            for i in 0..10 {
                let is_cur = current_index == Some(i);
                commits.push(SmartlogCommit {
                    node: CommitDigest(format!("commit{i}")),
                    parents: Vec::new(),
                    phase: String::from("draft"),
                    bookmarks: Vec::new(),
                    desc: format!("subject {i}"),
                    github_pr: None,
                    author: String::from("st"),
                    date_unix: TimestampsSecs(0),
                    current: is_cur,
                });
                rows.push(SmartlogRow {
                    commit: Some(i),
                    graph: String::from(if is_cur { "@  " } else { "o  " }),
                    kind: SmartlogRowKind::Header,
                });
                rows.push(SmartlogRow {
                    commit: Some(i),
                    graph: String::from("│  "),
                    kind: SmartlogRowKind::Desc,
                });
                rows.push(SmartlogRow {
                    commit: None,
                    graph: String::from("│"),
                    kind: SmartlogRowKind::Edge,
                });
            }
            SmartlogView {
                commits,
                rows,
                forge: None,
            }
        };

        async fn press_at(el: &mut EventLoop) -> KeyResult {
            let key = KeyEvent {
                code: KeyCode::Char('@'),
                modifiers: KeyModifiers::SHIFT,
                kind: KeyEventKind::Press,
                state: KeyEventState::NONE,
            };
            el.on_key(key).await
        }

        h.el.mode = Mode::Smartlog;
        h.el.smartlog.set_view_for_test(make_view(Some(7)), 0);
        h.el.smartlog
            .sync(&mut h.el.help_renderer, h.el.size.width, true);
        // Commit 7 occupies rows 21..=22, off-screen for the 12-row viewport.
        assert_eq!(0, h.el.help_renderer.top_line_index());
        assert_eq!(true, h.el.help_renderer.bottom_line_index() < 21);

        let res = press_at(&mut h.el).await;
        assert_eq!(true, matches!(res, KeyResult::Continue));
        assert_eq!(
            Some(String::from("commit7")),
            h.el.smartlog.selected_commit_rev(false)
        );
        assert_eq!(true, h.el.help_renderer.top_line_index() <= 21);
        assert_eq!(true, h.el.help_renderer.bottom_line_index() >= 22);

        // Scrolling away while `@` stays selected still scrolls back on `@`.
        h.el.help_renderer.scroll_top();
        assert_eq!(0, h.el.help_renderer.top_line_index());
        let res = press_at(&mut h.el).await;
        assert_eq!(true, matches!(res, KeyResult::Continue));
        assert_eq!(true, h.el.help_renderer.top_line_index() <= 21);
        assert_eq!(true, h.el.help_renderer.bottom_line_index() >= 22);

        // When no commit is marked `@`, pressing `@` is a no-op.
        h.el.smartlog.set_view_for_test(make_view(None), 1);
        h.el.smartlog
            .sync(&mut h.el.help_renderer, h.el.size.width, true);
        let top_before = h.el.help_renderer.top_line_index();
        let res = press_at(&mut h.el).await;
        assert_eq!(true, matches!(res, KeyResult::Continue));
        assert_eq!(
            Some(String::from("commit1")),
            h.el.smartlog.selected_commit_rev(false)
        );
        assert_eq!(top_before, h.el.help_renderer.top_line_index());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_context_keys_reproject_without_refresh() {
        let diff = b"\
diff --git a/a.rs b/a.rs
--- a/a.rs
+++ a/a.rs
@@ -1,11 +1,11 @@
 fn demo() {
     let a = 1;
     let b = 2;
     let c = 3;
     let d = 4;
-    let e = 5;
+    let e = 50;
     let f = 6;
     let g = 7;
     let h = 8;
     let i = 9;
 }
";
        let mut h = Harness::new(diff);
        let len_at_3 = h.el.output.renderer.lines().len();

        let res = h.press(KeyCode::Char('U')).await;
        assert_eq!(true, matches!(res, KeyResult::Continue));
        assert_eq!(4, h.el.output.context);
        assert_eq!(Some("context 4"), h.el.output.status.as_deref());
        assert_eq!(len_at_3 + 2, h.el.output.renderer.lines().len());

        let res = h.press(KeyCode::Char('u')).await;
        assert_eq!(true, matches!(res, KeyResult::Continue));
        assert_eq!(3, h.el.output.context);
        assert_eq!(Some("context 3"), h.el.output.status.as_deref());
        assert_eq!(len_at_3, h.el.output.renderer.lines().len());

        // `:context 0` sets context directly and re-projects immediately.
        h.press(KeyCode::Char(':')).await;
        h.type_str("context 0").await;
        let res = h.press(KeyCode::Enter).await;
        assert_eq!(true, matches!(res, KeyResult::Continue));
        assert_eq!(true, matches!(h.el.mode, Mode::Output));
        assert_eq!(0, h.el.output.context);
        assert_eq!(Some("context 0"), h.el.output.status.as_deref());
        assert_eq!(len_at_3 - 6, h.el.output.renderer.lines().len());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_resize_updates_size_and_redraws() {
        let mut h = Harness::new(&two_file_diff());
        let mut out = Vec::new();
        h.el.draw(&mut out).unwrap();
        assert_eq!(false, out.is_empty());

        // Drawing again with unchanged state writes nothing.
        out.clear();
        h.el.draw(&mut out).unwrap();
        assert_eq!(true, out.is_empty());

        // Resize updates size, invalidates the cached frame, and repaints.
        h.el.on_resize(60, 20);
        assert_eq!(
            Size {
                width: Width(60),
                height: Height(20),
            },
            h.el.size
        );
        h.el.draw(&mut out).unwrap();
        assert_eq!(false, out.is_empty());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_handle_event_dispatches_app_events() {
        let mut h = Harness::new(&two_file_diff());
        let res = h.el.handle_event(AppEvent::Resize(90, 24)).await;
        assert_eq!(true, matches!(res, EventResult::Continue));
        assert_eq!(
            Size {
                width: Width(90),
                height: Height(24),
            },
            h.el.size
        );

        let res =
            h.el.handle_event(AppEvent::Output(parse_diff(&single_file_diff("bbb.txt"))))
                .await;
        assert_eq!(true, matches!(res, EventResult::Continue));
        assert_eq!(1, h.el.output.diff.files().len());

        let quit_key = KeyEvent {
            code: KeyCode::Char('q'),
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        };
        let res = h.el.handle_event(AppEvent::Key(quit_key)).await;
        assert_eq!(true, matches!(res, EventResult::Quit));

        let res = h.el.handle_event(AppEvent::CaptureClosed).await;
        assert_eq!(true, matches!(res, EventResult::CaptureClosed));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_smartlog_status_bar_shows_async_working_copy_flags_and_pauses_capture() {
        let mut h = Harness::new(b"");

        let make_view = || SmartlogView {
            commits: vec![SmartlogCommit {
                node: CommitDigest(String::from("aaaa11112222")),
                parents: Vec::new(),
                phase: String::from("draft"),
                bookmarks: Vec::new(),
                desc: String::from("hello"),
                github_pr: None,
                author: String::from("st"),
                date_unix: TimestampsSecs(0),
                current: true,
            }],
            rows: vec![
                SmartlogRow {
                    commit: Some(0),
                    graph: String::from("@  "),
                    kind: SmartlogRowKind::Header,
                },
                SmartlogRow {
                    commit: Some(0),
                    graph: String::from("   "),
                    kind: SmartlogRowKind::Desc,
                },
            ],
            forge: None,
        };

        let status_bar_text = |el: &EventLoop| -> String {
            let frame = el.compose_frame();
            frame
                .rows
                .last()
                .map(|row| {
                    row.line
                        .spans
                        .iter()
                        .map(|s| s.content.as_ref().as_str())
                        .collect::<String>()
                })
                .unwrap_or_default()
        };

        // Start in smartlog with no diff snapshot yet (as `StartView::Tree` does):
        // capture is paused, smartlog poll is active, and status shows `L` while loading.
        h.el.output.show_loading("loading diff -r .");
        enter_smartlog_with_view(&mut h.el, make_view());
        assert_eq!(true, matches!(h.el.mode, Mode::Smartlog));
        assert_eq!(false, h.el.capture.is_active());
        assert_eq!(true, h.el.smartlog.is_live());
        assert_eq!(None, h.el.smartlog.working_copy_status());
        assert_eq!(true, status_bar_text(&h.el).ends_with("(R) L Bot"));

        // Async working-copy status updates the smartlog status bar with ? / M / ?M.
        let res =
            h.el.handle_event(AppEvent::SmartlogStatus(WorkingCopyStatus {
                modified: false,
                untracked: true,
            }))
            .await;
        assert_eq!(true, matches!(res, EventResult::Continue));
        assert_eq!(true, status_bar_text(&h.el).ends_with("(R) ? Bot"));

        let res =
            h.el.handle_event(AppEvent::SmartlogStatus(WorkingCopyStatus {
                modified: true,
                untracked: false,
            }))
            .await;
        assert_eq!(true, matches!(res, EventResult::Continue));
        assert_eq!(true, status_bar_text(&h.el).ends_with("(R) M Bot"));

        let res =
            h.el.handle_event(AppEvent::SmartlogStatus(WorkingCopyStatus {
                modified: true,
                untracked: true,
            }))
            .await;
        assert_eq!(true, matches!(res, EventResult::Continue));
        assert_eq!(true, status_bar_text(&h.el).ends_with("(R) ?M Bot"));

        // Clean working copy hides the indicator.
        let res =
            h.el.handle_event(AppEvent::SmartlogStatus(WorkingCopyStatus::default()))
                .await;
        assert_eq!(true, matches!(res, EventResult::Continue));
        assert_eq!(true, status_bar_text(&h.el).ends_with("(R)  Bot"));

        // Explicit smartlog refresh shows `L` again until the new scan finishes.
        enter_smartlog_with_view(&mut h.el, make_view());
        assert_eq!(None, h.el.smartlog.working_copy_status());
        assert_eq!(true, status_bar_text(&h.el).ends_with("(R) L Bot"));

        // Leaving smartlog via Esc stops smartlog polling and resumes capture.
        let res = h.press(KeyCode::Esc).await;
        assert_eq!(true, matches!(res, KeyResult::Continue));
        assert_eq!(true, matches!(h.el.mode, Mode::Output));
        assert_eq!(false, h.el.smartlog.is_live());
        assert_eq!(true, h.el.capture.is_active());

        // Re-entering smartlog after a live `diff -r .` snapshot seeds both
        // modified and untracked flags immediately while the async scan refreshes.
        let mut diff = parse_diff(&single_file_diff("a.rs"));
        diff.set_untracked(vec![String::from("new_a.rs")]);
        h.el.on_command_output(diff);
        enter_smartlog_with_view(&mut h.el, make_view());
        assert_eq!(
            Some(WorkingCopyStatus {
                modified: true,
                untracked: true,
            }),
            h.el.smartlog.working_copy_status()
        );
        assert_eq!(true, status_bar_text(&h.el).ends_with("(R) ?M Bot"));
    }
}
