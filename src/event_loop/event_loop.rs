use std::collections::HashMap;
use std::io;
use std::mem;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU32;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

use crossterm::event::Event;
use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyEventKind;
use tokio::sync::mpsc::Receiver;
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::task::AbortOnDropHandle;

use crate::capture::CaptureSpec;
use crate::diff::model::DiffOutput;
use crate::event_loop::keys::KeyAction;
use crate::event_loop::mode::CommandBack;
use crate::event_loop::mode::KeyResult;
use crate::event_loop::mode::Mode;
use crate::event_loop::smartlog::recv_smartlog_poll;
use crate::event_loop::smartlog::smartlog_enter_hint;
use crate::render::bar::StatusBar;
use crate::render::frame::Frame;
use crate::render::frame_renderer::FrameRenderer;
use crate::render::renderer::Renderer;
use crate::render::renderer::ScrollAnchor;
use crate::render::renderer::terminal_size;
use crate::repo::forge::Forge;
use crate::repo::pr_status::PR_STATUS_REFRESH;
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
        mut output_rx: Receiver<DiffOutput>,
        mut keys: KeyReader,
        refresh_tx: NotifyTx,
        capture_task: AbortOnDropHandle<()>,
        mut smartlog_rx: Option<Receiver<SmartlogPollMsg>>,
        mut pr_result_rx: Receiver<PrStatusBatch>,
    ) -> anyhow::Result<()> {
        let mut pr_status_tick = tokio::time::interval(PR_STATUS_REFRESH);
        pr_status_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // The first tick is immediate; open_smartlog requests the
        // first fetch itself.
        pr_status_tick.tick().await;
        let mut out = io::stdout();
        self.on_command_output(first_lines, &mut out)?;
        self.open_start_view(&mut out).await?;
        loop {
            tokio::select! {
                msg = output_rx.recv() => {
                    let Some(output) = msg else {
                        // Capture loop exited (receiver dropped or task ended).
                        capture_task.await?;
                        return Ok(());
                    };
                    self.on_command_output(output, &mut out)?;
                }
                poll = recv_smartlog_poll(&mut smartlog_rx) => {
                    match poll {
                        Some(msg) => self.on_smartlog_poll(msg, &mut out)?,
                        None => {
                            smartlog_rx = None;
                        }
                    }
                }
                result = pr_result_rx.recv() => {
                    match result {
                        Some(batch) => self.on_pr_statuses(batch, &mut out)?,
                        None => {}
                    }
                }
                _ = pr_status_tick.tick() => {
                    if self.smartlog_live.load(Ordering::SeqCst) {
                        self.request_pr_statuses();
                    }
                }
                event = keys.recv() => {
                    let Some(event) = event else {
                        return Err(io::Error::other("key reader stopped").into());
                    };
                    match event? {
                        Event::Key(key) if key.kind == KeyEventKind::Press => {
                            match self.on_key(key, &mut out).await? {
                                KeyResult::Continue => {}
                                KeyResult::Quit => {
                                    // `capture_task` and the key reader abort on drop.
                                    return Ok(());
                                }
                                KeyResult::Refresh => {
                                    // Wakes the interval wait. A permit is stored if a
                                    // capture is in progress, so the next wait is skipped.
                                    refresh_tx.notify_one();
                                }
                                KeyResult::RunExternal(cmd) => {
                                    keys.suspend();
                                    let succeeded = run_in_main_screen(cmd.program, &cmd.args)?;
                                    keys.resume();
                                    if let Ok(size) = terminal_size() {
                                        self.size = size;
                                        self.renderer.update_size(self.size);
                                        self.help_renderer.update_size(self.size);
                                    }
                                    self.frames.invalidate();
                                    refresh_tx.notify_one();
                                    if matches!(self.mode, Mode::Smartlog) {
                                        self.refresh_smartlog_after_command(succeeded, &mut out)
                                            .await?;
                                    } else {
                                        self.draw(&mut out)?;
                                    }
                                }
                            }
                        }
                        Event::Resize(cols, rows) => {
                            self.on_resize(cols, rows, &mut out)?;
                        }
                        Event::Paste(text) => {
                            self.on_paste(&text, &mut out)?;
                        }
                        _ => {}
                    }
                }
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

    pub(crate) fn draw(&mut self, out: &mut io::Stdout) -> io::Result<()> {
        let frame = self.compose_frame();
        self.frames.render(out, frame)
    }

    fn on_resize(&mut self, cols: u16, rows: u16, out: &mut io::Stdout) -> anyhow::Result<()> {
        self.size = Size {
            width: Width(u32::from(cols)),
            height: Height(u32::from(rows)),
        };
        self.renderer.update_size(self.size);
        self.help_renderer.update_size(self.size);
        self.frames.invalidate();
        self.draw(out)?;
        Ok(())
    }

    fn on_command_output(
        &mut self,
        output: DiffOutput,
        out: &mut io::Stdout,
    ) -> anyhow::Result<()> {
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
        match self.base_view() {
            BaseView::Files => self.paint_file_list(false, out)?,
            BaseView::Output => {
                // The start view replaces this frame; do not flash the diff.
                if self.start_view == StartView::Diff {
                    self.draw(out)?;
                }
            }
            BaseView::Help | BaseView::Smartlog => {}
        }
        Ok(())
    }

    async fn open_start_view(&mut self, out: &mut io::Stdout) -> anyhow::Result<()> {
        let start = self.start_view;
        self.start_view = StartView::Diff;
        match start {
            StartView::Diff => Ok(()),
            StartView::Stat => {
                self.open_file_list(out)?;
                Ok(())
            }
            StartView::Tree => {
                self.open_smartlog(out).await?;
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

    async fn on_key(&mut self, key: KeyEvent, out: &mut io::Stdout) -> anyhow::Result<KeyResult> {
        let cleared_error = if key.kind == KeyEventKind::Press && self.status_error.is_some() {
            mem::take(&mut self.status_error);
            if key.code == KeyCode::Esc {
                self.draw(out)?;
                return Ok(KeyResult::Continue);
            }
            true
        } else {
            false
        };
        let result = match &self.mode {
            Mode::Prompt(_) => {
                self.on_prompt_key(key, out)?;
                Ok(KeyResult::Continue)
            }
            Mode::Command { .. } => self.on_command_key(key, out).await,
            Mode::Dash => self.on_dash_key(key, out),
            Mode::Mark(op) => {
                let op = *op;
                self.on_mark_key(key, op, out)
            }
            Mode::Help { .. } => self.on_help_key(key, out),
            Mode::Files => self.on_files_key(key, out).await,
            Mode::Smartlog => self.on_smartlog_key(key, out).await,
            Mode::Output => self.on_output_key(key, out).await,
        }?;
        if cleared_error && matches!(result, KeyResult::Continue) {
            self.draw(out)?;
        }
        Ok(result)
    }

    fn on_paste(&mut self, text: &str, out: &mut io::Stdout) -> anyhow::Result<()> {
        match mem::replace(&mut self.mode, Mode::Output) {
            Mode::Prompt(mut prompt) => {
                let inserted = prompt.insert_pasted(text);
                self.mode = Mode::Prompt(prompt);
                if inserted {
                    self.draw(out)?;
                }
            }
            Mode::Command { mut widget, back } => {
                let inserted = widget.insert_pasted(text);
                self.mode = Mode::Command { widget, back };
                if inserted {
                    self.draw(out)?;
                }
            }
            other => {
                self.mode = other;
            }
        }
        Ok(())
    }

    pub(crate) fn change_context(
        &mut self,
        action: KeyAction,
        out: &mut io::Stdout,
    ) -> anyhow::Result<KeyResult> {
        let increase = matches!(action, KeyAction::ContextMore);
        let current = self.context.load(Ordering::SeqCst);
        let next = step_context(current, increase);
        self.context.store(next, Ordering::SeqCst);
        self.output_status = Some(format!("context {next}"));
        if matches!(self.mode, Mode::Output) {
            self.draw(out)?;
        }
        if next == current {
            Ok(KeyResult::Continue)
        } else {
            Ok(KeyResult::Refresh)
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
