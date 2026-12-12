use std::collections::HashMap;
use std::io;
use std::io::Write;
use std::mem;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU32;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyEventKind;
use tokio::sync::mpsc::Receiver;
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::task::AbortOnDropHandle;

use crate::capture::CaptureSpec;
use crate::diff::model::DiffOutput;
use crate::event_loop::event::AppEvent;
use crate::event_loop::event::EventSource;
use crate::event_loop::keys::KeyAction;
use crate::event_loop::mode::CommandBack;
use crate::event_loop::mode::ExternalCommand;
use crate::event_loop::mode::KeyResult;
use crate::event_loop::mode::Mode;
use crate::event_loop::smartlog::smartlog_enter_hint;
use crate::render::bar::StatusBar;
use crate::render::frame::Frame;
use crate::render::frame_renderer::FrameRenderer;
use crate::render::renderer::Renderer;
use crate::render::renderer::ScrollAnchor;
use crate::render::renderer::terminal_size;
use crate::repo::forge::Forge;
use crate::repo::pr_status::PrStatus;
use crate::repo::pr_status_actor::PrStatusBatch;
use crate::repo::pr_status_actor::PrStatusJob;
use crate::repo::repo::DiffTool;
use crate::repo::repo::step_context;
use crate::repo::sl::smartlog::SmartlogView;
use crate::repo::sl::smartlog_actor::SmartlogPollMsg;
use crate::search::history::store::History;
use crate::search::state::Search;
use crate::search::state::status_after_output;
use crate::smartlog::SmartlogSelection;
use crate::terminal::guard::run_in_main_screen;
use crate::terminal::height::Height;
use crate::terminal::key_reader::KeyReader;
use crate::terminal::size::Size;
use crate::terminal::width::Width;
use crate::terminal_bg::TerminalBg;
use crate::util::mark::Marks;
use crate::util::notify_pair::NotifyTx;

/// Maximum queued events drained before painting a frame, so a sustained
/// input stream still repaints smoothly.
const MAX_DRAIN_PER_FRAME: usize = 64;

enum EventResult {
    Continue,
    Quit,
    CaptureClosed,
    Refresh,
    RunExternal(ExternalCommand),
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
    pub(crate) renderer: Renderer,
    pub(crate) help_renderer: Renderer,
    /// Terminal frame presenter shared by both renderers.
    pub(crate) frames: FrameRenderer,
    pub(crate) search: Search,
    pub(crate) history: History,
    /// Persistent left-hand status for the diff view (search count,
    /// `Pattern not found`, `context N`, case mode, mark error).
    pub(crate) output_status: Option<String>,
    /// Error message shown on the status bar until the next key press,
    /// surviving background refreshes.
    pub(crate) status_error: Option<String>,
    pub(crate) marks: Marks,
    pub(crate) mode: Mode,
    pub(crate) size: Size,
    /// Unified diff context (`-U`). The capture loop reads this each run.
    context: Arc<AtomicU32>,
    /// Latest snapshot, kept so the file-list mode can list paths and stats.
    pub(crate) output: DiffOutput,
    /// Selected row in the file list.
    pub(crate) file_list_index: usize,
    /// Capture command. Smartlog and `:` commands replace this and wake the capture loop.
    pub(crate) spec: Arc<Mutex<CaptureSpec>>,
    /// Repo tool for smartlog and `:diff` / `:show`. `None` when there is
    /// no repo (a PR diff started outside a working tree).
    pub(crate) tool: Option<DiffTool>,
    /// Latest smartlog snapshot for the `t` view.
    pub(crate) smartlog: Option<SmartlogView>,
    /// Selected commit in the smartlog view (digest and index).
    pub(crate) smartlog_sel: Option<SmartlogSelection>,
    /// True when smartlog was opened from the diffstat page, so Esc
    /// returns there.
    pub(crate) smartlog_from_files: bool,
    /// View to open after the first diff snapshot is applied.
    start_view: StartView,
    /// Set while the smartlog (or its help page) is open so the poll
    /// loop re-queries. Cleared when that view is left.
    pub(crate) smartlog_live: Arc<AtomicBool>,
    /// Bumped on each synchronous smartlog fetch so an in-flight poll
    /// cannot overwrite a newer `r` / open result.
    pub(crate) smartlog_epoch: Arc<AtomicU64>,
    pub(crate) smartlog_wake_tx: NotifyTx,
    /// Review/CI status for smartlog `#N` links. Filled in the
    /// background; the tree paints `#N` alone until a result arrives.
    pub(crate) pr_statuses: HashMap<u64, PrStatus>,
    pub(crate) pr_status_forge: Option<Forge>,
    pub(crate) pr_status_tx: UnboundedSender<PrStatusJob>,
}

impl EventLoop {
    pub(crate) fn new(
        terminal_bg: TerminalBg,
        history: History,
        size: Size,
        context: Arc<AtomicU32>,
        spec: Arc<Mutex<CaptureSpec>>,
        tool: Option<DiffTool>,
        start_view: StartView,
        smartlog_live: Arc<AtomicBool>,
        smartlog_epoch: Arc<AtomicU64>,
        smartlog_wake_tx: NotifyTx,
        pr_status_tx: UnboundedSender<PrStatusJob>,
    ) -> EventLoop {
        EventLoop {
            renderer: Renderer::new(terminal_bg, size),
            help_renderer: Renderer::new(terminal_bg, size),
            frames: FrameRenderer::new(),
            search: Search::new(),
            history,
            output_status: None,
            status_error: None,
            marks: Marks::default(),
            mode: Mode::Output,
            size,
            context,
            output: DiffOutput::message(""),
            file_list_index: 0,
            spec,
            tool,
            smartlog: None,
            smartlog_sel: None,
            smartlog_from_files: false,
            start_view,
            smartlog_live,
            smartlog_epoch,
            smartlog_wake_tx,
            pr_statuses: HashMap::new(),
            pr_status_forge: None,
            pr_status_tx,
        }
    }

    pub(crate) async fn run(
        mut self,
        first_lines: DiffOutput,
        output_rx: Receiver<DiffOutput>,
        keys: KeyReader,
        refresh_tx: NotifyTx,
        capture_task: AbortOnDropHandle<()>,
        smartlog_rx: Option<Receiver<SmartlogPollMsg>>,
        pr_result_rx: Receiver<PrStatusBatch>,
    ) -> anyhow::Result<()> {
        let result = self
            .run_loop(
                first_lines,
                output_rx,
                keys,
                refresh_tx,
                capture_task,
                smartlog_rx,
                pr_result_rx,
            )
            .await;
        self.history.shutdown().await;
        result
    }

    async fn run_loop(
        &mut self,
        first_lines: DiffOutput,
        output_rx: Receiver<DiffOutput>,
        keys: KeyReader,
        refresh_tx: NotifyTx,
        capture_task: AbortOnDropHandle<()>,
        smartlog_rx: Option<Receiver<SmartlogPollMsg>>,
        pr_result_rx: Receiver<PrStatusBatch>,
    ) -> anyhow::Result<()> {
        let mut events = EventSource::new(output_rx, smartlog_rx, pr_result_rx, keys);
        let mut out = io::stdout();
        self.on_command_output(first_lines);
        self.open_start_view().await?;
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
                        refresh_tx.notify_one();
                        // Draw right away so loading/context state is visible.
                        break;
                    }
                    EventResult::RunExternal(cmd) => {
                        events.suspend_keys();
                        let succeeded = run_in_main_screen(cmd.program, &cmd.args)?;
                        events.resume_keys();
                        if let Ok(size) = terminal_size() {
                            self.size = size;
                            self.renderer.update_size(self.size);
                            self.help_renderer.update_size(self.size);
                        }
                        self.frames.invalidate();
                        refresh_tx.notify_one();
                        if matches!(self.mode, Mode::Smartlog) {
                            self.refresh_smartlog_after_command(succeeded).await;
                        }
                        break;
                    }
                }
                drained += 1;
                if drained >= MAX_DRAIN_PER_FRAME {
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
                self.on_smartlog_poll(msg);
                EventResult::Continue
            }
            AppEvent::PrStatuses(batch) => {
                self.on_pr_statuses(batch);
                EventResult::Continue
            }
            AppEvent::PrStatusTick => {
                if self.smartlog_live.load(Ordering::SeqCst) {
                    self.request_pr_statuses();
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
                let left = self.output_status.clone().unwrap_or_default();
                let mode = self.spec.lock().unwrap().status_mode_text();
                let note = untracked_status_note(self.output.untracked().len()).unwrap_or_default();
                (&self.renderer, left, mode, note)
            }
            BaseView::Files => {
                let left = String::from(self.file_list_hint());
                let mode = self.spec.lock().unwrap().status_mode_text();
                (&self.help_renderer, left, mode, String::new())
            }
            BaseView::Smartlog => {
                let left = match &self.smartlog {
                    Some(view) => smartlog_enter_hint(view, self.smartlog_sel.as_ref(), self.tool),
                    None => String::new(),
                };
                (
                    &self.help_renderer,
                    left,
                    String::from("(R)"),
                    String::new(),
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

    fn draw(&mut self, out: &mut impl Write) -> io::Result<()> {
        let frame = self.compose_frame();
        self.frames.render(out, frame)
    }

    fn on_resize(&mut self, cols: u16, rows: u16) {
        self.size = Size {
            width: Width(u32::from(cols)),
            height: Height(u32::from(rows)),
        };
        self.renderer.update_size(self.size);
        self.help_renderer.update_size(self.size);
        self.frames.invalidate();
    }

    fn on_command_output(&mut self, output: DiffOutput) {
        let anchor = self.search.anchor(self.renderer.lines());
        let mark_anchors: Vec<(char, ScrollAnchor)> = self
            .marks
            .rows
            .iter()
            .map(|(&name, &pos)| (name, self.renderer.anchor_at(pos)))
            .collect();
        self.retain_file_list_selection(&output);
        self.output = output.clone();
        self.renderer.set_diff(output);
        for (name, mark_anchor) in mark_anchors {
            self.marks
                .rows
                .insert(name, self.renderer.pos_for_anchor(&mark_anchor));
        }
        self.search.reattach(self.renderer.lines(), anchor);
        self.search.apply_highlight(&mut self.renderer);
        self.output_status = status_after_output(
            self.output_status.as_deref(),
            self.search.match_label(self.renderer.lines()),
        );
        if matches!(self.base_view(), BaseView::Files) {
            self.sync_file_list(false);
        }
    }

    async fn open_start_view(&mut self) -> anyhow::Result<()> {
        let start = self.start_view;
        self.start_view = StartView::Diff;
        match start {
            StartView::Diff => Ok(()),
            StartView::Stat => {
                self.open_file_list();
                Ok(())
            }
            StartView::Tree => {
                self.open_smartlog().await;
                if matches!(self.mode, Mode::Smartlog) {
                    return Ok(());
                }
                match self.status_error.as_deref() {
                    Some(msg) => anyhow::bail!("{msg}"),
                    None => anyhow::bail!("smartlog failed"),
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
                self.on_prompt_key(key);
                KeyResult::Continue
            }
            Mode::Command { .. } => self.on_command_key(key).await,
            Mode::Dash => self.on_dash_key(key),
            Mode::Mark(op) => {
                let op = *op;
                self.on_mark_key(key, op)
            }
            Mode::Help { .. } => self.on_help_key(key),
            Mode::Files => self.on_files_key(key).await,
            Mode::Smartlog => self.on_smartlog_key(key).await,
            Mode::Output => self.on_output_key(key).await,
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
        let current = self.context.load(Ordering::SeqCst);
        let next = step_context(current, increase);
        self.context.store(next, Ordering::SeqCst);
        self.output_status = Some(format!("context {next}"));
        if next == current {
            KeyResult::Continue
        } else {
            KeyResult::Refresh
        }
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
    use std::sync::atomic::AtomicBool;
    use std::sync::atomic::AtomicU32;
    use std::sync::atomic::AtomicU64;
    use std::sync::atomic::Ordering;

    use crossterm::event::KeyCode;
    use crossterm::event::KeyEvent;
    use crossterm::event::KeyEventKind;
    use crossterm::event::KeyEventState;
    use crossterm::event::KeyModifiers;
    use tokio::sync::mpsc;

    use crate::capture::CaptureSpec;
    use crate::diff::parse::parse_diff;
    use crate::event_loop::event::AppEvent;
    use crate::event_loop::event_loop::EventLoop;
    use crate::event_loop::event_loop::EventResult;
    use crate::event_loop::event_loop::StartView;
    use crate::event_loop::mode::HelpBack;
    use crate::event_loop::mode::KeyResult;
    use crate::event_loop::mode::Mode;
    use crate::repo::repo::DiffTool;
    use crate::search::history::store::History;
    use crate::terminal::height::Height;
    use crate::terminal::size::Size;
    use crate::terminal::width::Width;
    use crate::terminal_bg::TerminalBg;
    use crate::util::notify_pair::NotifyTx;

    struct Harness {
        el: EventLoop,
        context: Arc<AtomicU32>,
        spec: Arc<Mutex<CaptureSpec>>,
    }

    impl Harness {
        fn new(diff_bytes: &[u8]) -> Harness {
            let context = Arc::new(AtomicU32::new(3));
            let spec = Arc::new(Mutex::new(CaptureSpec::Live {
                tool: DiffTool::Sl,
                rev: None,
            }));
            let smartlog_live = Arc::new(AtomicBool::new(false));
            let smartlog_epoch = Arc::new(AtomicU64::new(0));
            let (smartlog_wake_tx, _smartlog_wake_rx) = NotifyTx::pair();
            let (pr_status_tx, _pr_status_rx) = mpsc::unbounded_channel();
            let size = Size {
                width: Width(80),
                height: Height(12),
            };
            let mut el = EventLoop::new(
                TerminalBg::Dark,
                History::in_memory(),
                size,
                Arc::clone(&context),
                Arc::clone(&spec),
                Some(DiffTool::Sl),
                StartView::Diff,
                smartlog_live,
                smartlog_epoch,
                smartlog_wake_tx,
                pr_status_tx,
            );
            el.on_command_output(parse_diff(diff_bytes));
            Harness { el, context, spec }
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
        assert_eq!(0, h.el.file_list_index);

        h.press(KeyCode::Char('j')).await;
        assert_eq!(1, h.el.file_list_index);

        h.press(KeyCode::Enter).await;
        assert_eq!(true, matches!(h.el.mode, Mode::Output));
        assert_eq!(Some(1), h.el.renderer.current_file_index());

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
        assert_eq!(Some("[1/1]"), h.el.output_status.as_deref());
        assert_eq!(&[String::from("bbb.txt-line3")], h.el.history.entries());

        // `-i` toggles ignore-case and shows case status; Esc dismisses back to match label.
        h.press(KeyCode::Char('-')).await;
        assert_eq!(true, matches!(h.el.mode, Mode::Dash));
        h.press(KeyCode::Char('i')).await;
        assert_eq!(true, matches!(h.el.mode, Mode::Output));
        assert_eq!(
            true,
            h.el.output_status
                .as_deref()
                .is_some_and(|s| s.contains("case"))
        );

        h.press(KeyCode::Esc).await;
        assert_eq!(Some("[1/1]"), h.el.output_status.as_deref());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_marks_survive_output_refresh() {
        let mut h = Harness::new(&two_file_diff());

        // Jump to second file and step into its body, then set mark 'a'.
        h.el.renderer.scroll_to_file(1);
        h.press(KeyCode::Char('j')).await;
        h.press(KeyCode::Char('j')).await;
        let expected_line = h.el.renderer.lines()[h.el.renderer.top_pos().line].plain_text();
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
        let actual_line = h.el.renderer.lines()[h.el.renderer.top_pos().line].plain_text();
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
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_context_keys_step_and_refresh() {
        let mut h = Harness::new(&two_file_diff());

        let res = h.press(KeyCode::Char('U')).await;
        assert_eq!(true, matches!(res, KeyResult::Refresh));
        assert_eq!(4, h.context.load(Ordering::SeqCst));
        assert_eq!(Some("context 4"), h.el.output_status.as_deref());

        let res = h.press(KeyCode::Char('u')).await;
        assert_eq!(true, matches!(res, KeyResult::Refresh));
        assert_eq!(3, h.context.load(Ordering::SeqCst));
        assert_eq!(Some("context 3"), h.el.output_status.as_deref());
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
        assert_eq!(1, h.el.output.files().len());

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
}
