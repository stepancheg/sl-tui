use std::cmp;
use std::collections::HashMap;
use std::future;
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
use crossterm::event::KeyModifiers;
use tokio::sync::mpsc::Receiver;
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::task::AbortOnDropHandle;

use crate::capture::CaptureSpec;
use crate::capture::DIFF_VIEW_KINDS;
use crate::capture::DiffViewKind;
use crate::command::Command;
use crate::command::CommandParse;
use crate::command::CommandWidget;
use crate::command::DiffTarget;
use crate::command::UNKNOWN_COMMAND_PREFIX;
use crate::command::parse_command;
use crate::diff::CommitPreamble;
use crate::diff::DiffOutput;
use crate::diff::file_list_lines;
use crate::help::help_lines;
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
use crate::repo::sl::smartlog::current_commit_index;
use crate::repo::sl::smartlog::fetch_smartlog;
use crate::repo::sl::smartlog::find_commit_index;
use crate::repo::sl::smartlog_actor::SmartlogPollMsg;
use crate::search::find::SearchOutcome;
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
use crate::search::state::is_case_mode_status;
use crate::search::state::status_after_output;
use crate::smartlog::SmartlogSelection;
use crate::smartlog::commit_header_row;
use crate::smartlog::commit_row_range;
use crate::smartlog::render_lines;
use crate::terminal::guard::run_in_main_screen;
use crate::terminal::height::Height;
use crate::terminal::key_reader::KeyReader;
use crate::terminal::line::Line;
use crate::terminal::line::compile_search;
use crate::terminal::line::fold_case;
use crate::terminal::size::Size;
use crate::terminal::width::Width;
use crate::terminal_bg::TerminalBg;
use crate::theme::diff_file_header_style;
use crate::theme::diff_note_style;
use crate::util::mark::MarkOp;
use crate::util::mark::Marks;
use crate::util::mark::NOT_SET;
use crate::util::notify_pair::NotifyTx;
use crate::util::time::ts_secs::TimestampsSecs;

struct ExternalCommand {
    program: &'static str,
    args: Vec<String>,
}

enum KeyResult {
    Continue,
    Quit,
    Refresh,
    RunExternal(ExternalCommand),
}

/// How Enter / `c` / `v` on a smartlog row opens a diff.
#[derive(Clone, Copy)]
enum SmartlogOpen {
    /// Enter: `-r prev` on `@`, otherwise `-c` that commit.
    Enter,
    /// `c`: `diff -c` that commit.
    Change,
    /// `v`: `diff -r` that commit.
    Rev,
}

/// Active base view whose pager occupies the screen body.
#[derive(Clone, Copy)]
enum BaseView {
    Output,
    Files,
    DiffSelect,
    Smartlog,
    Help,
}

/// Where help returns when it closes.
#[derive(Clone, Copy)]
enum HelpBack {
    Output,
    Files,
    DiffSelect,
    Smartlog,
}

/// Where the `:` command line returns when closed or cancelled.
#[derive(Clone, Copy)]
enum CommandBack {
    Output,
    Files,
    DiffSelect,
    Smartlog,
    Help(HelpBack),
}

impl CommandBack {
    fn help_back(self) -> HelpBack {
        match self {
            CommandBack::Output => HelpBack::Output,
            CommandBack::Files => HelpBack::Files,
            CommandBack::DiffSelect => HelpBack::DiffSelect,
            CommandBack::Smartlog => HelpBack::Smartlog,
            CommandBack::Help(back) => back,
        }
    }

    fn into_mode(self) -> Mode {
        match self {
            CommandBack::Output => Mode::Output,
            CommandBack::Files => Mode::Files,
            CommandBack::DiffSelect => Mode::DiffSelect,
            CommandBack::Smartlog => Mode::Smartlog,
            CommandBack::Help(back) => Mode::Help { back },
        }
    }
}

enum Mode {
    Output,
    /// Help page. q/h return to `back`.
    Help {
        back: HelpBack,
    },
    /// File list: one row per diff file. Enter jumps to that file.
    Files,
    /// Diff-mode menu (`d`): default, `-c .`, `-r prev`.
    DiffSelect,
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

/// Which view to show when the pager starts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StartView {
    Diff,
    Stat,
    Tree,
}

/// On-screen state for output, help, and the search prompt.
pub(crate) struct EventLoop {
    renderer: Renderer,
    help_renderer: Renderer,
    /// Terminal frame presenter shared by both renderers.
    frames: FrameRenderer,
    search: Search,
    history: History,
    /// Persistent left-hand status for the diff view (search count,
    /// `Pattern not found`, `context N`, case mode, mark error).
    output_status: Option<String>,
    /// Error message shown on the status bar until the next key press,
    /// surviving background refreshes.
    status_error: Option<String>,
    marks: Marks,
    mode: Mode,
    size: Size,
    /// Unified diff context (`-U`). The capture loop reads this each run.
    context: Arc<AtomicU32>,
    /// Latest snapshot, kept so the file-list mode can list paths and stats.
    output: DiffOutput,
    /// Selected row in the file list.
    file_list_index: usize,
    /// Capture command. `d` replaces this and wakes the capture loop.
    spec: Arc<Mutex<CaptureSpec>>,
    /// Repo tool for the diff-mode menu. `None` when there is no repo
    /// (a PR diff started outside a working tree).
    tool: Option<DiffTool>,
    /// Selected row in the diff-mode menu.
    diff_mode_index: usize,
    /// Latest smartlog snapshot for the `t` view.
    smartlog: Option<SmartlogView>,
    /// Selected commit in the smartlog view (digest and index).
    smartlog_sel: Option<SmartlogSelection>,
    /// True when smartlog was opened from the diffstat page, so Esc
    /// returns there.
    smartlog_from_files: bool,
    /// View to open after the first diff snapshot is applied.
    start_view: StartView,
    /// Set while the smartlog (or its help page) is open so the poll
    /// loop re-queries. Cleared when that view is left.
    smartlog_live: Arc<AtomicBool>,
    /// Bumped on each synchronous smartlog fetch so an in-flight poll
    /// cannot overwrite a newer `r` / open result.
    smartlog_epoch: Arc<AtomicU64>,
    smartlog_wake_tx: NotifyTx,
    /// Review/CI status for smartlog `#N` links. Filled in the
    /// background; the tree paints `#N` alone until a result arrives.
    pr_statuses: HashMap<u64, PrStatus>,
    pr_status_forge: Option<Forge>,
    pr_status_tx: UnboundedSender<PrStatusJob>,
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
            diff_mode_index: 0,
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
            Mode::DiffSelect => BaseView::DiffSelect,
            Mode::Smartlog => BaseView::Smartlog,
            Mode::Help { .. } => BaseView::Help,
            Mode::Command { back, .. } => match back {
                CommandBack::Output => BaseView::Output,
                CommandBack::Files => BaseView::Files,
                CommandBack::DiffSelect => BaseView::DiffSelect,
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
            BaseView::DiffSelect => (
                &self.help_renderer,
                String::from("Enter: select"),
                String::new(),
                String::new(),
            ),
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
            Mode::Output | Mode::Help { .. } | Mode::Files | Mode::DiffSelect | Mode::Smartlog => {}
        }

        let bar = StatusBar {
            left: &left,
            caret,
            mode: &mode_str,
            note: &note_str,
        };
        pager.compose_frame(bar, &overlay)
    }

    fn draw(&mut self, out: &mut io::Stdout) -> io::Result<()> {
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

    fn resume_search_pattern(&mut self) {
        let entries = self.history.entries();
        self.search.resume_from_history(entries);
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
            BaseView::Help | BaseView::DiffSelect | BaseView::Smartlog => {}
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
            Mode::DiffSelect => self.on_diff_select_key(key, out),
            Mode::Smartlog => self.on_smartlog_key(key, out).await,
            Mode::Output => self.on_output_key(key, out).await,
        }?;
        if cleared_error && matches!(result, KeyResult::Continue) {
            self.draw(out)?;
        }
        Ok(result)
    }

    fn on_dash_key(&mut self, key: KeyEvent, out: &mut io::Stdout) -> anyhow::Result<KeyResult> {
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

    fn open_help(&mut self, back: HelpBack, out: &mut io::Stdout) -> anyhow::Result<KeyResult> {
        self.mode = Mode::Help { back };
        self.help_renderer.set_lines(help_lines());
        self.help_renderer.scroll_top();
        self.draw(out)?;
        Ok(KeyResult::Continue)
    }

    fn begin_command(
        &mut self,
        back: CommandBack,
        out: &mut io::Stdout,
    ) -> anyhow::Result<KeyResult> {
        self.mode = Mode::Command {
            widget: CommandWidget::new(),
            back,
        };
        self.draw(out)?;
        Ok(KeyResult::Continue)
    }

    fn close_command(
        &mut self,
        back: CommandBack,
        out: &mut io::Stdout,
    ) -> anyhow::Result<KeyResult> {
        self.mode = back.into_mode();
        self.draw(out)?;
        Ok(KeyResult::Continue)
    }

    async fn on_command_key(
        &mut self,
        key: KeyEvent,
        out: &mut io::Stdout,
    ) -> anyhow::Result<KeyResult> {
        let (mut widget, back) = match mem::replace(&mut self.mode, Mode::Output) {
            Mode::Command { widget, back } => (widget, back),
            other => {
                self.mode = other;
                return Ok(KeyResult::Continue);
            }
        };
        if key.kind != KeyEventKind::Press {
            self.mode = Mode::Command { widget, back };
            return Ok(KeyResult::Continue);
        }
        match widget.on_key(&key) {
            PromptOutcome::Editing => {
                self.mode = Mode::Command { widget, back };
                self.draw(out)?;
                Ok(KeyResult::Continue)
            }
            PromptOutcome::Redraw => {
                self.mode = Mode::Command { widget, back };
                self.frames.invalidate();
                self.draw(out)?;
                Ok(KeyResult::Continue)
            }
            PromptOutcome::Ignore => {
                self.mode = Mode::Command { widget, back };
                Ok(KeyResult::Continue)
            }
            PromptOutcome::Cancel => self.close_command(back, out),
            PromptOutcome::Submit => {
                let input = widget.take_input();
                match parse_command(&input) {
                    CommandParse::Empty => self.close_command(back, out),
                    CommandParse::Command(Command::Addrm) => {
                        self.run_sl_command(back, vec![String::from("addrm")], out)
                    }
                    CommandParse::Command(Command::Diff { target, stat }) => {
                        self.run_diff_command(back, target, stat, out)
                    }
                    CommandParse::Command(Command::Goto(rev)) => self.run_sl_goto(back, rev, out),
                    CommandParse::Command(Command::Help) => self.open_help(back.help_back(), out),
                    CommandParse::Command(Command::Prev) => {
                        self.run_sl_command(back, vec![String::from("prev")], out)
                    }
                    CommandParse::Command(Command::Next) => {
                        self.run_sl_command(back, vec![String::from("next")], out)
                    }
                    CommandParse::Command(Command::Show { rev, stat }) => {
                        self.run_show_command(back, rev, stat, out)
                    }
                    CommandParse::Command(Command::Sl) => {
                        if matches!(back, CommandBack::Smartlog) {
                            self.close_command(back, out)
                        } else {
                            self.mode = back.into_mode();
                            self.open_smartlog(out).await
                        }
                    }
                    CommandParse::Error(msg) => {
                        self.status_error = Some(msg);
                        self.close_command(back, out)
                    }
                }
            }
        }
    }

    fn open_capture_spec(
        &mut self,
        spec: CaptureSpec,
        stat: bool,
        out: &mut io::Stdout,
    ) -> anyhow::Result<KeyResult> {
        let loading_label = format!("loading {}", spec.mode_status());
        {
            let mut slot = self.spec.lock().unwrap();
            *slot = spec;
        }
        self.disable_smartlog_poll();
        self.smartlog_from_files = false;
        self.search.clear_match();
        let loading = DiffOutput::message(&loading_label);
        self.output = loading.clone();
        self.renderer.set_diff(loading);
        self.search.apply_highlight(&mut self.renderer);
        self.renderer.scroll_top();
        self.output_status = None;
        if stat {
            self.file_list_index = 0;
            self.mode = Mode::Files;
            self.help_renderer
                .set_lines(vec![Line::from_styled(&loading_label, diff_note_style())]);
            self.help_renderer.scroll_top();
        } else {
            self.mode = Mode::Output;
        }
        self.draw(out)?;
        Ok(KeyResult::Refresh)
    }

    fn run_diff_command(
        &mut self,
        back: CommandBack,
        target: DiffTarget,
        stat: bool,
        out: &mut io::Stdout,
    ) -> anyhow::Result<KeyResult> {
        let Some(tool) = self.tool else {
            self.status_error = Some(String::from("not an sl or git repository"));
            return self.close_command(back, out);
        };
        let spec = match target {
            DiffTarget::Default => CaptureSpec::Live { tool, rev: None },
            DiffTarget::Rev(rev) => CaptureSpec::Live {
                tool,
                rev: Some(rev),
            },
            DiffTarget::Change(commit) => CaptureSpec::Commit { tool, commit },
        };
        self.open_capture_spec(spec, stat, out)
    }

    fn run_show_command(
        &mut self,
        back: CommandBack,
        rev: Option<String>,
        stat: bool,
        out: &mut io::Stdout,
    ) -> anyhow::Result<KeyResult> {
        let Some(tool) = self.tool else {
            self.status_error = Some(String::from("not an sl or git repository"));
            return self.close_command(back, out);
        };
        let commit = match rev {
            Some(rev) => rev,
            None => match back {
                CommandBack::Smartlog => {
                    let selected = self.smartlog.as_ref().and_then(|view| {
                        let index = self.smartlog_sel.as_ref()?.resolve(view)?;
                        let commit = view.commits.get(index)?;
                        if index == 0 && commit.current {
                            Some(String::from("."))
                        } else {
                            Some(commit.node.0.clone())
                        }
                    });
                    let Some(rev) = selected else {
                        self.status_error = Some(String::from("no commit selected"));
                        return self.close_command(back, out);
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
        self.open_capture_spec(spec, stat, out)
    }

    fn run_sl_goto(
        &mut self,
        back: CommandBack,
        rev: Option<String>,
        out: &mut io::Stdout,
    ) -> anyhow::Result<KeyResult> {
        let rev = match rev {
            Some(rev) => rev,
            None => {
                if !matches!(back, CommandBack::Smartlog) {
                    self.status_error = Some(String::from("goto requires smartlog"));
                    return self.close_command(back, out);
                }
                let selected = self.smartlog.as_ref().and_then(|view| {
                    let index = self.smartlog_sel.as_ref()?.resolve(view)?;
                    Some(view.commits.get(index)?.node.0.clone())
                });
                let Some(rev) = selected else {
                    self.status_error = Some(String::from("no commit selected"));
                    return self.close_command(back, out);
                };
                rev
            }
        };
        self.run_sl_command(back, vec![String::from("goto"), rev], out)
    }

    fn run_sl_command(
        &mut self,
        back: CommandBack,
        args: Vec<String>,
        out: &mut io::Stdout,
    ) -> anyhow::Result<KeyResult> {
        if self.tool != Some(DiffTool::Sl) {
            self.status_error = Some(String::from("command requires sl"));
            return self.close_command(back, out);
        }
        self.close_command(back, out)?;
        Ok(KeyResult::RunExternal(ExternalCommand {
            program: "sl",
            args,
        }))
    }

    async fn refresh_smartlog_after_command(
        &mut self,
        select_current: bool,
        out: &mut io::Stdout,
    ) -> anyhow::Result<()> {
        self.open_smartlog(out).await?;
        if select_current {
            if let Some(view) = &self.smartlog {
                let index = current_commit_index(view).unwrap_or(0);
                self.smartlog_sel = SmartlogSelection::at(view, index);
                self.paint_smartlog(true, out)?;
            }
        }
        Ok(())
    }

    fn on_prompt_key(&mut self, key: KeyEvent, out: &mut io::Stdout) -> anyhow::Result<()> {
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

    fn on_mark_key(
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

    fn open_file_list(&mut self, out: &mut io::Stdout) -> anyhow::Result<KeyResult> {
        let n = self.output.files().len();
        self.file_list_index = match self.renderer.current_file_index() {
            Some(i) if i < n => i,
            _ => 0,
        };
        self.mode = Mode::Files;
        // Show the commit description (when present) from the top.
        // paint keeps the selected file on screen.
        self.help_renderer.scroll_top();
        self.paint_file_list(true, out)?;
        Ok(KeyResult::Continue)
    }

    fn close_file_list(&mut self, out: &mut io::Stdout) -> anyhow::Result<KeyResult> {
        self.mode = Mode::Output;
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
            HelpBack::DiffSelect => {
                self.mode = Mode::DiffSelect;
                self.paint_diff_select(true, out)?;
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

    fn open_selected_file(&mut self, out: &mut io::Stdout) -> anyhow::Result<KeyResult> {
        let n_files = self.output.files().len();
        // Untracked rows have no diff to open; stay on the stat page.
        if self.file_list_index >= n_files {
            if self.file_list_index < self.output.stat_row_count() {
                return Ok(KeyResult::Continue);
            }
        }
        if n_files > 0 {
            let index = self.file_list_index.min(n_files - 1);
            self.renderer.scroll_to_file(index);
            self.search.clear_match();
            self.search.apply_highlight(&mut self.renderer);
            self.output_status = None;
        }
        self.mode = Mode::Output;
        self.draw(out)?;
        Ok(KeyResult::Continue)
    }

    /// Commit header and message for the stat page, in `-c` / show-commit
    /// and `diff -r prev` modes.
    fn stat_commit_preamble(&self) -> CommitPreamble {
        let show_preamble = match self.spec.lock() {
            Ok(spec) => {
                matches!(*spec, CaptureSpec::Commit { .. })
                    || spec.view_kind() == Some(DiffViewKind::RevPrev)
            }
            Err(err) => {
                let spec = err.into_inner();
                matches!(*spec, CaptureSpec::Commit { .. })
                    || spec.view_kind() == Some(DiffViewKind::RevPrev)
            }
        };
        if !show_preamble {
            return CommitPreamble::empty();
        }
        CommitPreamble::from_preamble(&self.output.preamble_lines())
    }

    fn file_list_selected_below_viewport(&self) -> bool {
        let preamble = self.stat_commit_preamble();
        let row = preamble.row_count().saturating_add(self.file_list_index);
        row > self.help_renderer.bottom_line_index()
    }

    /// Build the stat page and paint it.
    ///
    /// `force` must be set when the diff (or another view) was just
    /// written to the screen: the help renderer's cache can still match
    /// this list, and a non-forced draw would leave that other view up.
    /// A refresh of an unchanged list does not write anything, so the
    /// terminal text selection is kept.
    fn paint_file_list(&mut self, force: bool, out: &mut io::Stdout) -> anyhow::Result<()> {
        self.paint_file_list_with_scroll(force, FileListScroll::EnsureSelected, out)
    }

    fn file_list_hint(&self) -> &'static str {
        let files_len = self.output.files().len();
        if self.file_list_index >= files_len && !self.output.untracked().is_empty() {
            "untracked"
        } else {
            "Enter: go to file"
        }
    }

    fn paint_file_list_with_scroll(
        &mut self,
        force: bool,
        scroll: FileListScroll,
        out: &mut io::Stdout,
    ) -> anyhow::Result<()> {
        let files = self.output.files();
        let untracked = self.output.untracked();
        let n = files.len().saturating_add(untracked.len());
        if n == 0 {
            self.file_list_index = 0;
        } else if self.file_list_index >= n {
            self.file_list_index = n - 1;
        }
        let preamble = self.stat_commit_preamble();
        let lines = file_list_lines(
            &files,
            untracked,
            self.file_list_index,
            self.help_renderer.terminal_bg(),
            self.size.width,
            &preamble,
        );
        let same_lines = self.help_renderer.lines() == lines.as_slice();
        if !same_lines {
            self.help_renderer.set_lines(lines);
        }
        match scroll {
            FileListScroll::EnsureSelected if force || !same_lines => {
                let row = preamble.row_count().saturating_add(self.file_list_index);
                self.help_renderer.ensure_line_visible(row);
            }
            FileListScroll::EnsureSelected => {}
            FileListScroll::Top => {
                self.help_renderer.scroll_top();
            }
            FileListScroll::Bottom => {
                self.help_renderer.scroll_bottom();
            }
        }
        self.draw(out)?;
        Ok(())
    }

    fn retain_file_list_selection(&mut self, output: &DiffOutput) {
        let old_labels = stat_list_labels(&self.output);
        let selected = old_labels.get(self.file_list_index).cloned();
        let new_labels = stat_list_labels(output);
        if let Some(label) = selected {
            if let Some(i) = new_labels.iter().position(|l| *l == label) {
                self.file_list_index = i;
                return;
            }
        }
        if new_labels.is_empty() {
            self.file_list_index = 0;
        } else if self.file_list_index >= new_labels.len() {
            self.file_list_index = new_labels.len() - 1;
        }
    }

    fn apply_file_list_nav(
        &mut self,
        nav: FileListNav,
        out: &mut io::Stdout,
    ) -> anyhow::Result<()> {
        match nav {
            FileListNav::Select { index, scroll } => {
                let n = self.output.stat_row_count();
                if n == 0 {
                    self.file_list_index = 0;
                } else {
                    self.file_list_index = cmp::min(index, n - 1);
                }
                self.paint_file_list_with_scroll(false, scroll, out)
            }
            FileListNav::ScrollViewUp => {
                self.help_renderer.scroll_up();
                self.draw(out)?;
                Ok(())
            }
            FileListNav::ScrollViewDown => {
                self.help_renderer.scroll_down();
                self.draw(out)?;
                Ok(())
            }
            FileListNav::ScrollViewPageUp => {
                self.help_renderer.scroll_page_up();
                self.draw(out)?;
                Ok(())
            }
            FileListNav::ScrollViewPageDown => {
                self.help_renderer.scroll_page_down();
                self.draw(out)?;
                Ok(())
            }
        }
    }

    async fn on_files_key(
        &mut self,
        key: KeyEvent,
        out: &mut io::Stdout,
    ) -> anyhow::Result<KeyResult> {
        if key.kind != KeyEventKind::Press {
            return Ok(KeyResult::Continue);
        }
        // Enter opens the file. key_action maps Enter to ScrollDown, so
        // handle it before that table.
        if key.code == KeyCode::Enter {
            return self.open_selected_file(out);
        }
        let Some(action) = key_action(&key) else {
            return Ok(KeyResult::Continue);
        };
        let n = self.output.stat_row_count();
        let page = list_page_size(self.size);
        let selected_below = self.file_list_selected_below_viewport();
        if let Some(nav) = file_list_nav(action, self.file_list_index, n, page, selected_below) {
            self.apply_file_list_nav(nav, out)?;
            return Ok(KeyResult::Continue);
        }
        match action {
            KeyAction::Quit => Ok(KeyResult::Quit),
            KeyAction::FileList => self.open_selected_file(out),
            KeyAction::DismissMessage => self.close_file_list(out),
            KeyAction::Help => self.open_help(HelpBack::Files, out),
            KeyAction::Command => self.begin_command(CommandBack::Files, out),
            KeyAction::Refresh => Ok(KeyResult::Refresh),
            KeyAction::ContextLess | KeyAction::ContextMore => self.change_context(action, out),
            KeyAction::Redraw => {
                self.frames.invalidate();
                self.draw(out)?;
                Ok(KeyResult::Continue)
            }
            KeyAction::ScrollViewDown => {
                self.help_renderer.scroll_down();
                self.draw(out)?;
                Ok(KeyResult::Continue)
            }
            KeyAction::ScrollViewUp => {
                self.help_renderer.scroll_up();
                self.draw(out)?;
                Ok(KeyResult::Continue)
            }
            KeyAction::Smartlog => self.open_smartlog(out).await,
            KeyAction::ScrollDown
            | KeyAction::ScrollUp
            | KeyAction::ScrollTop
            | KeyAction::ScrollBottom
            | KeyAction::ScrollPageDown
            | KeyAction::ScrollPageUp
            | KeyAction::Dash
            | KeyAction::DiffMode
            | KeyAction::SearchForward
            | KeyAction::SearchBackward
            | KeyAction::SearchNext
            | KeyAction::SearchPrev
            | KeyAction::SetMark
            | KeyAction::GotoMark => Ok(KeyResult::Continue),
        }
    }

    fn open_diff_select(&mut self, out: &mut io::Stdout) -> anyhow::Result<KeyResult> {
        if self.tool.is_none() {
            self.status_error = Some(String::from("not an sl or git repository"));
            self.draw(out)?;
            return Ok(KeyResult::Continue);
        }
        let current = self.spec.lock().unwrap().view_kind();
        self.diff_mode_index = match current {
            Some(kind) => DIFF_VIEW_KINDS
                .iter()
                .position(|item| *item == kind)
                .unwrap_or(0),
            None => 0,
        };
        self.mode = Mode::DiffSelect;
        self.help_renderer.scroll_top();
        self.paint_diff_select(true, out)?;
        Ok(KeyResult::Continue)
    }

    fn close_diff_select(&mut self, out: &mut io::Stdout) -> anyhow::Result<KeyResult> {
        self.mode = Mode::Output;
        self.draw(out)?;
        Ok(KeyResult::Continue)
    }

    fn paint_diff_select(&mut self, force: bool, out: &mut io::Stdout) -> anyhow::Result<()> {
        let current = self.spec.lock().unwrap().view_kind();
        let lines = diff_mode_lines(
            self.diff_mode_index,
            current,
            self.help_renderer.terminal_bg(),
        );
        let same_lines = self.help_renderer.lines() == lines.as_slice();
        if !same_lines {
            self.help_renderer.set_lines(lines);
        }
        if force || !same_lines {
            self.help_renderer.ensure_line_visible(self.diff_mode_index);
        }
        self.draw(out)?;
        Ok(())
    }

    fn move_diff_mode_selection(
        &mut self,
        target: usize,
        out: &mut io::Stdout,
    ) -> anyhow::Result<()> {
        let last = DIFF_VIEW_KINDS.len().saturating_sub(1);
        self.diff_mode_index = target.min(last);
        self.paint_diff_select(false, out)
    }

    fn apply_diff_mode_selection(&mut self, out: &mut io::Stdout) -> anyhow::Result<KeyResult> {
        let Some(tool) = self.tool else {
            return self.close_diff_select(out);
        };
        let Some(kind) = DIFF_VIEW_KINDS.get(self.diff_mode_index).copied() else {
            return self.close_diff_select(out);
        };
        {
            let mut spec = self.spec.lock().unwrap();
            *spec = CaptureSpec::for_kind(tool, kind);
        }
        self.mode = Mode::Output;
        self.search.clear_match();
        // Drop the previous diff immediately. The capture for the new
        // mode has not finished yet.
        let loading = DiffOutput::message(&format!("loading {}", kind.label()));
        self.output = loading.clone();
        self.renderer.set_diff(loading);
        self.search.apply_highlight(&mut self.renderer);
        self.renderer.scroll_top();
        self.output_status = None;
        self.draw(out)?;
        Ok(KeyResult::Refresh)
    }

    fn on_diff_select_key(
        &mut self,
        key: KeyEvent,
        out: &mut io::Stdout,
    ) -> anyhow::Result<KeyResult> {
        if key.kind != KeyEventKind::Press {
            return Ok(KeyResult::Continue);
        }
        if key.code == KeyCode::Enter {
            return self.apply_diff_mode_selection(out);
        }
        let Some(action) = key_action(&key) else {
            return Ok(KeyResult::Continue);
        };
        let n = DIFF_VIEW_KINDS.len();
        let page = list_page_size(self.size);
        match action {
            KeyAction::Quit => Ok(KeyResult::Quit),
            KeyAction::DiffMode | KeyAction::DismissMessage => self.close_diff_select(out),
            KeyAction::Help => self.open_help(HelpBack::DiffSelect, out),
            KeyAction::Command => self.begin_command(CommandBack::DiffSelect, out),
            KeyAction::Refresh => Ok(KeyResult::Refresh),
            KeyAction::ContextLess | KeyAction::ContextMore => self.change_context(action, out),
            KeyAction::ScrollDown => {
                let next = self.diff_mode_index.saturating_add(1);
                self.move_diff_mode_selection(next, out)?;
                Ok(KeyResult::Continue)
            }
            KeyAction::ScrollUp => {
                let prev = self.diff_mode_index.saturating_sub(1);
                self.move_diff_mode_selection(prev, out)?;
                Ok(KeyResult::Continue)
            }
            KeyAction::ScrollTop => {
                self.move_diff_mode_selection(0, out)?;
                Ok(KeyResult::Continue)
            }
            KeyAction::ScrollBottom => {
                self.move_diff_mode_selection(n.saturating_sub(1), out)?;
                Ok(KeyResult::Continue)
            }
            KeyAction::ScrollPageDown => {
                let next = self.diff_mode_index.saturating_add(page);
                self.move_diff_mode_selection(next, out)?;
                Ok(KeyResult::Continue)
            }
            KeyAction::ScrollPageUp => {
                let prev = self.diff_mode_index.saturating_sub(page);
                self.move_diff_mode_selection(prev, out)?;
                Ok(KeyResult::Continue)
            }
            KeyAction::Redraw => {
                self.frames.invalidate();
                self.draw(out)?;
                Ok(KeyResult::Continue)
            }
            KeyAction::ScrollViewDown => {
                self.help_renderer.scroll_down();
                self.draw(out)?;
                Ok(KeyResult::Continue)
            }
            KeyAction::ScrollViewUp => {
                self.help_renderer.scroll_up();
                self.draw(out)?;
                Ok(KeyResult::Continue)
            }
            KeyAction::FileList
            | KeyAction::Smartlog
            | KeyAction::Dash
            | KeyAction::SearchForward
            | KeyAction::SearchBackward
            | KeyAction::SearchNext
            | KeyAction::SearchPrev
            | KeyAction::SetMark
            | KeyAction::GotoMark => Ok(KeyResult::Continue),
        }
    }

    /// Commit to highlight when the tree opens. In `-c` mode that is
    /// the commit being viewed. A refresh keeps the selected digest
    /// when it is still present, otherwise the previous index.
    fn smartlog_open_selection(&self, view: &SmartlogView) -> Option<SmartlogSelection> {
        if matches!(self.mode, Mode::Smartlog) {
            if let Some(sel) = &self.smartlog_sel {
                if let Some(index) = sel.resolve(view) {
                    // Keep the digest even on index fallback so a later
                    // refresh can still find that commit if it returns.
                    return Some(SmartlogSelection {
                        digest: sel.digest.clone(),
                        index,
                    });
                }
            }
        }
        let rev = match self.spec.lock() {
            Ok(spec) => match &*spec {
                CaptureSpec::Commit { commit, .. } => Some(commit.clone()),
                _ => None,
            },
            Err(err) => match &*err.into_inner() {
                CaptureSpec::Commit { commit, .. } => Some(commit.clone()),
                _ => None,
            },
        };
        if let Some(rev) = rev {
            if let Some(i) = find_commit_index(view, &rev) {
                return SmartlogSelection::at(view, i);
            }
        }
        let i = current_commit_index(view).unwrap_or(0);
        SmartlogSelection::at(view, i)
    }

    fn request_pr_statuses(&mut self) {
        self.enqueue_pr_statuses(false);
    }

    fn request_pr_statuses_now(&mut self) {
        self.enqueue_pr_statuses(true);
    }

    /// `bypass_cooldown` skips the [`PR_STATUS_REFRESH`] reuse window
    /// so open and `r` always hit the forge.
    fn enqueue_pr_statuses(&mut self, bypass_cooldown: bool) {
        let Some(view) = &self.smartlog else {
            return;
        };
        let Some(forge) = view.forge.clone() else {
            return;
        };
        if self.pr_status_forge.as_ref() != Some(&forge) {
            self.pr_statuses.clear();
            self.pr_status_forge = Some(forge.clone());
        }
        let mut numbers = Vec::new();
        for commit in &view.commits {
            if let Some(number) = commit.github_pr {
                if !numbers.contains(&number) {
                    numbers.push(number);
                }
            }
        }
        if numbers.is_empty() {
            return;
        }
        let _ = self.pr_status_tx.send(PrStatusJob {
            forge,
            numbers,
            bypass_cooldown,
        });
    }

    fn on_pr_statuses(&mut self, batch: PrStatusBatch, out: &mut io::Stdout) -> anyhow::Result<()> {
        // A fetch started for the previous remote can finish after
        // the tree's forge changed. Its PR numbers are not this map.
        if self.pr_status_forge.as_ref() != Some(&batch.forge) {
            return Ok(());
        }
        for (number, status) in batch.statuses {
            self.pr_statuses.insert(number, status);
        }
        if matches!(self.mode, Mode::Smartlog) {
            let scroll = match (&self.smartlog, self.smartlog_sel.as_ref()) {
                (Some(old), Some(sel)) => sel
                    .resolve(old)
                    .map(|index| SmartlogScroll::KeepOffset {
                        old_row: commit_header_row(old, index),
                        old_top: self.help_renderer.top_line_index(),
                    })
                    .unwrap_or(SmartlogScroll::EnsureSelected),
                _ => SmartlogScroll::EnsureSelected,
            };
            self.paint_smartlog_scroll(false, scroll, out)?;
        }
        Ok(())
    }

    fn enable_smartlog_poll(&self) {
        let was = self.smartlog_live.swap(true, Ordering::SeqCst);
        if !was {
            self.smartlog_wake_tx.notify_one();
        }
    }

    fn disable_smartlog_poll(&self) {
        let was = self.smartlog_live.swap(false, Ordering::SeqCst);
        if was {
            self.smartlog_wake_tx.notify_one();
        }
    }

    fn on_smartlog_poll(
        &mut self,
        msg: SmartlogPollMsg,
        out: &mut io::Stdout,
    ) -> anyhow::Result<()> {
        if msg.epoch != self.smartlog_epoch.load(Ordering::SeqCst) {
            return Ok(());
        }
        if !self.smartlog_live.load(Ordering::SeqCst) {
            return Ok(());
        }
        let scroll = match (&self.smartlog, self.smartlog_sel.as_ref()) {
            (Some(old), Some(sel)) => sel
                .resolve(old)
                .map(|index| SmartlogScroll::KeepOffset {
                    old_row: commit_header_row(old, index),
                    old_top: self.help_renderer.top_line_index(),
                })
                .unwrap_or(SmartlogScroll::EnsureSelected),
            _ => SmartlogScroll::EnsureSelected,
        };
        let next_sel = match &self.smartlog_sel {
            Some(sel) => match sel.resolve(&msg.view) {
                Some(index) => Some(SmartlogSelection {
                    digest: sel.digest.clone(),
                    index,
                }),
                None => {
                    SmartlogSelection::at(&msg.view, current_commit_index(&msg.view).unwrap_or(0))
                }
            },
            None => SmartlogSelection::at(&msg.view, current_commit_index(&msg.view).unwrap_or(0)),
        };
        self.smartlog_sel = next_sel;
        self.smartlog = Some(msg.view);
        self.request_pr_statuses();
        if matches!(self.mode, Mode::Smartlog) {
            self.paint_smartlog_scroll(false, scroll, out)?;
        }
        Ok(())
    }

    async fn open_smartlog(&mut self, out: &mut io::Stdout) -> anyhow::Result<KeyResult> {
        let from_files = match self.mode {
            Mode::Files => true,
            Mode::Smartlog => self.smartlog_from_files,
            _ => false,
        };
        if self.tool != Some(DiffTool::Sl) {
            self.status_error = Some(String::from("smartlog requires sl"));
            self.draw(out)?;
            return Ok(KeyResult::Continue);
        }
        match fetch_smartlog().await {
            Ok(view) => {
                self.smartlog_from_files = from_files;
                self.smartlog_sel = self.smartlog_open_selection(&view);
                self.smartlog = Some(view);
                self.mode = Mode::Smartlog;
                // Drop any poll that started before this snapshot.
                self.smartlog_epoch.fetch_add(1, Ordering::SeqCst);
                self.enable_smartlog_poll();
                self.request_pr_statuses_now();
                self.paint_smartlog(true, out)?;
                // Put the selected commit's header at the top.
                if let Some(view) = &self.smartlog {
                    if let Some(index) =
                        self.smartlog_sel.as_ref().and_then(|sel| sel.resolve(view))
                    {
                        let row = commit_header_row(view, index);
                        self.help_renderer.scroll_to_line(row);
                        self.draw(out)?;
                    }
                }
                Ok(KeyResult::Continue)
            }
            Err(err) => {
                self.status_error = Some(format!("smartlog: {err}"));
                self.draw(out)?;
                Ok(KeyResult::Continue)
            }
        }
    }

    fn close_smartlog(&mut self, out: &mut io::Stdout) -> anyhow::Result<KeyResult> {
        self.disable_smartlog_poll();
        if self.smartlog_from_files {
            self.smartlog_from_files = false;
            self.mode = Mode::Files;
            self.paint_file_list(true, out)?;
        } else {
            self.mode = Mode::Output;
            self.draw(out)?;
        }
        Ok(KeyResult::Continue)
    }

    fn paint_smartlog(&mut self, force: bool, out: &mut io::Stdout) -> anyhow::Result<()> {
        self.paint_smartlog_scroll(force, SmartlogScroll::EnsureSelected, out)
    }

    fn paint_smartlog_scroll(
        &mut self,
        force: bool,
        scroll: SmartlogScroll,
        out: &mut io::Stdout,
    ) -> anyhow::Result<()> {
        let Some(view) = &self.smartlog else {
            return Ok(());
        };
        let lines = render_lines(
            view,
            self.smartlog_sel.as_ref(),
            &self.pr_statuses,
            TimestampsSecs::now(),
            self.help_renderer.terminal_bg(),
            self.size.width,
        );
        let same_lines = self.help_renderer.lines() == lines.as_slice();
        if !same_lines {
            self.help_renderer.set_lines(lines);
        }
        match scroll {
            SmartlogScroll::Top => {
                self.help_renderer.scroll_top();
            }
            SmartlogScroll::Bottom => {
                self.help_renderer.scroll_bottom();
            }
            SmartlogScroll::KeepOffset { old_row, old_top } if force || !same_lines => {
                if let Some(index) = self.smartlog_sel.as_ref().and_then(|sel| sel.resolve(view)) {
                    let row = commit_header_row(view, index);
                    let top = smartlog_top_for_offset(old_row, old_top, row);
                    self.help_renderer.scroll_to_line(top);
                }
            }
            SmartlogScroll::EnsureSelected if force || !same_lines => {
                if let Some(index) = self.smartlog_sel.as_ref().and_then(|sel| sel.resolve(view)) {
                    let (first, last) = commit_row_range(view, index);
                    self.help_renderer.ensure_lines_visible(first, last);
                }
            }
            SmartlogScroll::KeepOffset { .. } | SmartlogScroll::EnsureSelected => {}
        }
        self.draw(out)?;
        Ok(())
    }

    fn move_smartlog_sel(
        &mut self,
        target: usize,
        scroll: SmartlogScroll,
        out: &mut io::Stdout,
    ) -> anyhow::Result<()> {
        let Some(view) = &self.smartlog else {
            return Ok(());
        };
        if view.commits.is_empty() {
            self.smartlog_sel = None;
            return self.paint_smartlog_scroll(false, scroll, out);
        }
        let last = view.commits.len().saturating_sub(1);
        let index = cmp::min(target, last);
        self.smartlog_sel = SmartlogSelection::at(view, index);
        self.paint_smartlog_scroll(false, scroll, out)
    }

    fn resolved_smartlog_index(&self) -> Option<usize> {
        let view = self.smartlog.as_ref()?;
        let sel = self.smartlog_sel.as_ref()?;
        sel.resolve(view)
    }

    fn apply_smartlog_selection(
        &mut self,
        open: SmartlogOpen,
        out: &mut io::Stdout,
    ) -> anyhow::Result<KeyResult> {
        let Some(view) = &self.smartlog else {
            return self.close_smartlog(out);
        };
        let Some(index) = self.resolved_smartlog_index() else {
            return self.close_smartlog(out);
        };
        let Some(commit) = view.commits.get(index) else {
            return self.close_smartlog(out);
        };
        // Top `@` is spelled `.`; every other row uses the full digest.
        let rev = if index == 0 && commit.current {
            String::from(".")
        } else {
            commit.node.0.clone()
        };
        let is_current = commit.current;
        let Some(tool) = self.tool else {
            return self.close_smartlog(out);
        };
        let spec = match open {
            SmartlogOpen::Enter => {
                // `@` is the working-copy parent (the current PR). Show
                // the working copy against the previous commit, not the
                // default `diff -r .` (uncommitted changes only) and not
                // `show` of that commit.
                if is_current {
                    CaptureSpec::for_kind(tool, DiffViewKind::RevPrev)
                } else {
                    CaptureSpec::Commit { tool, commit: rev }
                }
            }
            SmartlogOpen::Change => CaptureSpec::Commit { tool, commit: rev },
            SmartlogOpen::Rev => CaptureSpec::Live {
                tool,
                rev: Some(rev),
            },
        };
        let loading_label = format!("loading {}", spec.mode_status());
        {
            let mut slot = self.spec.lock().unwrap();
            *slot = spec;
        }
        self.disable_smartlog_poll();
        self.smartlog_from_files = false;
        self.mode = Mode::Output;
        self.search.clear_match();
        let loading = DiffOutput::message(&loading_label);
        self.output = loading.clone();
        self.renderer.set_diff(loading);
        self.search.apply_highlight(&mut self.renderer);
        self.renderer.scroll_top();
        self.output_status = None;
        self.draw(out)?;
        Ok(KeyResult::Refresh)
    }

    async fn on_smartlog_key(
        &mut self,
        key: KeyEvent,
        out: &mut io::Stdout,
    ) -> anyhow::Result<KeyResult> {
        if key.kind != KeyEventKind::Press {
            return Ok(KeyResult::Continue);
        }
        if key.code == KeyCode::Enter {
            return self.apply_smartlog_selection(SmartlogOpen::Enter, out);
        }
        // `c` / `v` open -c / -r for the selected commit. `r` stays refresh.
        if !key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('c') | KeyCode::Char('C') => {
                    return self.apply_smartlog_selection(SmartlogOpen::Change, out);
                }
                KeyCode::Char('v') | KeyCode::Char('V') => {
                    return self.apply_smartlog_selection(SmartlogOpen::Rev, out);
                }
                _ => {}
            }
        }
        let Some(action) = key_action(&key) else {
            return Ok(KeyResult::Continue);
        };
        let n = match &self.smartlog {
            Some(view) => view.commits.len(),
            None => 0,
        };
        let page = list_page_size(self.size);
        match action {
            KeyAction::Quit => Ok(KeyResult::Quit),
            KeyAction::Smartlog | KeyAction::DismissMessage => self.close_smartlog(out),
            KeyAction::Help => self.open_help(HelpBack::Smartlog, out),
            KeyAction::Command => self.begin_command(CommandBack::Smartlog, out),
            KeyAction::Refresh => {
                // Re-query the tree.
                self.open_smartlog(out).await
            }
            KeyAction::ContextLess | KeyAction::ContextMore => self.change_context(action, out),
            KeyAction::ScrollDown => {
                match self.resolved_smartlog_index() {
                    Some(i) if i + 1 < n => {
                        self.move_smartlog_sel(i + 1, SmartlogScroll::EnsureSelected, out)?;
                    }
                    None if n > 0 => {
                        self.move_smartlog_sel(0, SmartlogScroll::EnsureSelected, out)?;
                    }
                    _ => {
                        self.help_renderer.scroll_down();
                        self.draw(out)?;
                    }
                }
                Ok(KeyResult::Continue)
            }
            KeyAction::ScrollUp => {
                match self.resolved_smartlog_index() {
                    Some(i) if i > 0 => {
                        self.move_smartlog_sel(i - 1, SmartlogScroll::EnsureSelected, out)?;
                    }
                    _ => {
                        self.help_renderer.scroll_up();
                        self.draw(out)?;
                    }
                }
                Ok(KeyResult::Continue)
            }
            KeyAction::ScrollTop => {
                self.move_smartlog_sel(0, SmartlogScroll::Top, out)?;
                Ok(KeyResult::Continue)
            }
            KeyAction::ScrollBottom => {
                self.move_smartlog_sel(n.saturating_sub(1), SmartlogScroll::Bottom, out)?;
                Ok(KeyResult::Continue)
            }
            KeyAction::ScrollPageDown => {
                match self.resolved_smartlog_index() {
                    Some(i) if i + 1 < n => {
                        self.move_smartlog_sel(
                            i.saturating_add(page),
                            SmartlogScroll::EnsureSelected,
                            out,
                        )?;
                    }
                    None if n > 0 => {
                        self.move_smartlog_sel(0, SmartlogScroll::EnsureSelected, out)?;
                    }
                    _ => {
                        self.help_renderer.scroll_page_down();
                        self.draw(out)?;
                    }
                }
                Ok(KeyResult::Continue)
            }
            KeyAction::ScrollPageUp => {
                match self.resolved_smartlog_index() {
                    Some(i) if i > 0 => {
                        self.move_smartlog_sel(
                            i.saturating_sub(page),
                            SmartlogScroll::EnsureSelected,
                            out,
                        )?;
                    }
                    _ => {
                        self.help_renderer.scroll_page_up();
                        self.draw(out)?;
                    }
                }
                Ok(KeyResult::Continue)
            }
            KeyAction::Redraw => {
                self.frames.invalidate();
                self.draw(out)?;
                Ok(KeyResult::Continue)
            }
            KeyAction::ScrollViewDown => {
                self.help_renderer.scroll_down();
                self.draw(out)?;
                Ok(KeyResult::Continue)
            }
            KeyAction::ScrollViewUp => {
                self.help_renderer.scroll_up();
                self.draw(out)?;
                Ok(KeyResult::Continue)
            }
            KeyAction::FileList
            | KeyAction::DiffMode
            | KeyAction::Dash
            | KeyAction::SearchForward
            | KeyAction::SearchBackward
            | KeyAction::SearchNext
            | KeyAction::SearchPrev
            | KeyAction::SetMark
            | KeyAction::GotoMark => Ok(KeyResult::Continue),
        }
    }

    fn change_context(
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

    fn on_help_key(&mut self, key: KeyEvent, out: &mut io::Stdout) -> anyhow::Result<KeyResult> {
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
                    HelpBack::DiffSelect => {
                        self.mode = Mode::DiffSelect;
                        let result = self.change_context(action, out)?;
                        self.paint_diff_select(true, out)?;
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
            KeyAction::FileList | KeyAction::DiffMode | KeyAction::Smartlog => {
                Ok(KeyResult::Continue)
            }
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

    async fn on_output_key(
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
            KeyAction::DiffMode => self.open_diff_select(out),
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

async fn recv_smartlog_poll(rx: &mut Option<Receiver<SmartlogPollMsg>>) -> Option<SmartlogPollMsg> {
    match rx.as_mut() {
        Some(rx) => rx.recv().await,
        None => future::pending().await,
    }
}

/// Viewport top that keeps the selected header at the same offset
/// after its row index changes.
fn smartlog_top_for_offset(old_row: usize, old_top: usize, new_row: usize) -> usize {
    if old_top >= old_row {
        new_row.saturating_add(old_top - old_row)
    } else {
        new_row.saturating_sub(old_row - old_top)
    }
}

/// Status-bar text for Enter on the selected smartlog row: the diff
/// that key opens. The hash is the 10-digit smartlog form so the
/// label fits; the open itself still uses the full digest.
fn smartlog_enter_hint(
    view: &SmartlogView,
    sel: Option<&SmartlogSelection>,
    tool: Option<DiffTool>,
) -> String {
    let Some(tool) = tool else {
        return String::from("Enter: open");
    };
    let Some(index) = sel.and_then(|sel| sel.resolve(view)) else {
        return String::from("Enter: open");
    };
    let Some(commit) = view.commits.get(index) else {
        return String::from("Enter: open");
    };
    let status = if commit.current {
        CaptureSpec::for_kind(tool, DiffViewKind::RevPrev).mode_status()
    } else {
        let rev = smartlog_status_rev(&commit.node.0);
        CaptureSpec::Commit {
            tool,
            commit: String::from(rev),
        }
        .mode_status()
    };
    format!("Enter: {status}")
}

/// Ten hex digits, the same width `sl sl` paints for a node.
fn smartlog_status_rev(node: &str) -> &str {
    match node.char_indices().nth(10) {
        Some((i, _)) => &node[..i],
        None => node,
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

/// Identity of each diff-stat row, so a refresh can keep the same
/// selection. Diff files and untracked paths use different prefixes
/// because a path can match a header label.
fn stat_list_labels(output: &DiffOutput) -> Vec<String> {
    let mut labels = Vec::new();
    for file in output.files() {
        labels.push(format!("f:{}", crate::diff::file_header_text(file)));
    }
    for path in output.untracked() {
        labels.push(format!("u:{path}"));
    }
    labels
}

fn apply_scroll_action(view: &mut Renderer, action: KeyAction) {
    match action {
        KeyAction::ScrollDown | KeyAction::ScrollViewDown => view.scroll_down(),
        KeyAction::ScrollUp | KeyAction::ScrollViewUp => view.scroll_up(),
        KeyAction::ScrollTop => view.scroll_top(),
        KeyAction::ScrollBottom => view.scroll_bottom(),
        KeyAction::ScrollPageDown => view.scroll_page_down(),
        KeyAction::ScrollPageUp => view.scroll_page_up(),
        KeyAction::Quit
        | KeyAction::Help
        | KeyAction::Command
        | KeyAction::DismissMessage
        | KeyAction::Dash
        | KeyAction::Refresh
        | KeyAction::Redraw
        | KeyAction::ContextLess
        | KeyAction::ContextMore
        | KeyAction::FileList
        | KeyAction::DiffMode
        | KeyAction::Smartlog
        | KeyAction::SearchForward
        | KeyAction::SearchBackward
        | KeyAction::SearchNext
        | KeyAction::SearchPrev
        | KeyAction::SetMark
        | KeyAction::GotoMark => {}
    }
}

#[derive(Clone, Copy)]
enum KeyAction {
    Quit,
    Help,
    Command,
    DismissMessage,
    Dash,
    Refresh,
    SearchForward,
    SearchBackward,
    SearchNext,
    SearchPrev,
    ScrollDown,
    ScrollUp,
    /// One-line scroll that does not move a list selection.
    ScrollViewDown,
    ScrollViewUp,
    ScrollTop,
    ScrollBottom,
    ScrollPageDown,
    ScrollPageUp,
    Redraw,
    SetMark,
    GotoMark,
    ContextLess,
    ContextMore,
    FileList,
    DiffMode,
    Smartlog,
}

fn diff_mode_lines(
    selected: usize,
    current: Option<DiffViewKind>,
    terminal_bg: TerminalBg,
) -> Vec<Line> {
    let mut lines = Vec::new();
    for (i, kind) in DIFF_VIEW_KINDS.iter().enumerate() {
        let selected_row = i == selected;
        let mut name_style = diff_file_header_style();
        let mut mark_style = diff_note_style();
        if selected_row {
            let bg = Some(terminal_bg.row_highlight());
            name_style.bg = bg;
            mark_style.bg = bg;
        }
        let mut line = Line::new();
        line.push_styled(if selected_row { "> " } else { "  " }, name_style);
        line.push_styled(kind.label(), name_style);
        if current == Some(*kind) {
            line.push_styled("  *", mark_style);
        }
        lines.push(line);
    }
    lines
}

fn list_page_size(size: Size) -> usize {
    let rows = size.height.0.saturating_sub(1).max(1);
    usize::try_from(rows).unwrap_or(1)
}

fn is_dismissable_status(status: &str) -> bool {
    status.starts_with(PATTERN_NOT_FOUND)
        || status == NO_PREVIOUS_SEARCH
        || status == INVALID_PATTERN
        || status == NOT_SET
        || status.starts_with("context ")
        || status.starts_with(UNKNOWN_COMMAND_PREFIX)
        || is_case_mode_status(status)
}

fn key_action(key: &KeyEvent) -> Option<KeyAction> {
    if key.kind != KeyEventKind::Press {
        return None;
    }
    if key.modifiers.contains(KeyModifiers::CONTROL)
        && matches!(
            key.code,
            KeyCode::Char('l') | KeyCode::Char('L') | KeyCode::Char('\u{c}')
        )
    {
        return Some(KeyAction::Redraw);
    }
    // less/vim: ^E forward one line, ^Y backward one line. The list
    // selection (cursor) stays on the same entry.
    if key.modifiers.contains(KeyModifiers::CONTROL) {
        match key.code {
            KeyCode::Char('e') | KeyCode::Char('E') => {
                return Some(KeyAction::ScrollViewDown);
            }
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                return Some(KeyAction::ScrollViewUp);
            }
            _ => {}
        }
    }
    match key.code {
        KeyCode::Esc => Some(KeyAction::DismissMessage),
        KeyCode::Char('-') => Some(KeyAction::Dash),
        KeyCode::Char('q') => Some(KeyAction::Quit),
        KeyCode::Char('h') => Some(KeyAction::Help),
        KeyCode::Char(':')
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            Some(KeyAction::Command)
        }
        KeyCode::Char('r') => Some(KeyAction::Refresh),
        KeyCode::Char('/') => Some(KeyAction::SearchForward),
        KeyCode::Char('?') => Some(KeyAction::SearchBackward),
        KeyCode::Char('n') => Some(KeyAction::SearchNext),
        KeyCode::Char('N') => Some(KeyAction::SearchPrev),
        KeyCode::Char('m') => Some(KeyAction::SetMark),
        KeyCode::Char('\'') => Some(KeyAction::GotoMark),
        KeyCode::Char('j') | KeyCode::Down | KeyCode::Enter => Some(KeyAction::ScrollDown),
        KeyCode::Char('k') | KeyCode::Up => Some(KeyAction::ScrollUp),
        KeyCode::Char('g') | KeyCode::Home => Some(KeyAction::ScrollTop),
        KeyCode::Char('G') | KeyCode::End => Some(KeyAction::ScrollBottom),
        KeyCode::Char(' ') | KeyCode::PageDown => Some(KeyAction::ScrollPageDown),
        KeyCode::PageUp => Some(KeyAction::ScrollPageUp),
        KeyCode::Char('s')
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            Some(KeyAction::FileList)
        }
        KeyCode::Char('d')
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            Some(KeyAction::DiffMode)
        }
        KeyCode::Char('t')
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            Some(KeyAction::Smartlog)
        }
        KeyCode::Char('u')
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            Some(KeyAction::ContextLess)
        }
        KeyCode::Char('U')
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            Some(KeyAction::ContextMore)
        }
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SmartlogScroll {
    EnsureSelected,
    /// Keeps the selected header row at the same distance from the viewport
    /// top when a background poll updates the tree.
    KeepOffset {
        old_row: usize,
        old_top: usize,
    },
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum FileListScroll {
    EnsureSelected,
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum FileListNav {
    Select {
        index: usize,
        scroll: FileListScroll,
    },
    ScrollViewUp,
    ScrollViewDown,
    ScrollViewPageUp,
    ScrollViewPageDown,
}

fn file_list_nav(
    action: KeyAction,
    selected: usize,
    stat_count: usize,
    page: usize,
    selected_below_viewport: bool,
) -> Option<FileListNav> {
    match action {
        KeyAction::ScrollTop => Some(FileListNav::Select {
            index: 0,
            scroll: FileListScroll::Top,
        }),
        KeyAction::ScrollBottom => Some(FileListNav::Select {
            index: stat_count.saturating_sub(1),
            scroll: FileListScroll::Bottom,
        }),
        KeyAction::ScrollUp => {
            if selected == 0 {
                Some(FileListNav::ScrollViewUp)
            } else {
                Some(FileListNav::Select {
                    index: selected - 1,
                    scroll: FileListScroll::EnsureSelected,
                })
            }
        }
        KeyAction::ScrollPageUp => {
            if selected == 0 {
                Some(FileListNav::ScrollViewPageUp)
            } else {
                Some(FileListNav::Select {
                    index: selected.saturating_sub(page),
                    scroll: FileListScroll::EnsureSelected,
                })
            }
        }
        KeyAction::ScrollDown => {
            if stat_count == 0 || selected_below_viewport || selected + 1 >= stat_count {
                Some(FileListNav::ScrollViewDown)
            } else {
                Some(FileListNav::Select {
                    index: selected + 1,
                    scroll: FileListScroll::EnsureSelected,
                })
            }
        }
        KeyAction::ScrollPageDown => {
            if stat_count == 0 || selected_below_viewport || selected + 1 >= stat_count {
                Some(FileListNav::ScrollViewPageDown)
            } else {
                Some(FileListNav::Select {
                    index: cmp::min(selected.saturating_add(page), stat_count - 1),
                    scroll: FileListScroll::EnsureSelected,
                })
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::KeyCode;
    use crossterm::event::KeyEvent;
    use crossterm::event::KeyEventKind;
    use crossterm::event::KeyEventState;
    use crossterm::event::KeyModifiers;

    use crate::capture::DiffViewKind;
    use crate::event_loop::FileListNav;
    use crate::event_loop::FileListScroll;
    use crate::event_loop::KeyAction;
    use crate::event_loop::diff_mode_lines;
    use crate::event_loop::file_list_nav;
    use crate::event_loop::key_action;
    use crate::event_loop::smartlog_enter_hint;
    use crate::event_loop::smartlog_top_for_offset;
    use crate::repo::digest::CommitDigest;
    use crate::repo::repo::DiffTool;
    use crate::repo::sl::smartlog::SmartlogCommit;
    use crate::repo::sl::smartlog::SmartlogView;
    use crate::smartlog::SmartlogSelection;
    use crate::terminal_bg::TerminalBg;
    use crate::util::time::ts_secs::TimestampsSecs;

    #[test]
    fn test_diff_mode_lines_mark_current_and_selection() {
        let lines = diff_mode_lines(1, Some(DiffViewKind::Default), TerminalBg::Dark);
        assert_eq!(3, lines.len());
        assert_eq!("  diff -r .  *", lines[0].plain_text());
        assert_eq!("> diff -c .", lines[1].plain_text());
        assert_eq!("  diff -r prev", lines[2].plain_text());
    }

    fn commit(node: &str, current: bool) -> SmartlogCommit {
        SmartlogCommit {
            node: CommitDigest(String::from(node)),
            parents: Vec::new(),
            phase: String::from("draft"),
            bookmarks: Vec::new(),
            desc: String::from("d"),
            github_pr: None,
            author: String::from("t"),
            date_unix: TimestampsSecs(0),
            current,
        }
    }

    #[test]
    fn test_smartlog_top_for_offset_keeps_selection_delta() {
        assert_eq!(12, smartlog_top_for_offset(10, 8, 14));
        assert_eq!(14, smartlog_top_for_offset(10, 10, 14));
        assert_eq!(16, smartlog_top_for_offset(10, 12, 14));
        assert_eq!(0, smartlog_top_for_offset(5, 0, 2));
    }

    #[test]
    fn test_smartlog_enter_hint_names_the_opened_diff() {
        let full = "0123456789abcdef0123456789abcdef01234567";
        let view = SmartlogView {
            commits: vec![commit(full, true)],
            rows: Vec::new(),
            forge: None,
        };
        let current = SmartlogSelection {
            digest: CommitDigest(String::from(full)),
            index: 0,
        };
        assert_eq!(
            "Enter: diff -r prev",
            smartlog_enter_hint(&view, Some(&current), Some(DiffTool::Sl))
        );
        let other_node = "abcdef0123456789abcdef0123456789abcdef01";
        let other_view = SmartlogView {
            commits: vec![commit(full, true), commit(other_node, false)],
            rows: Vec::new(),
            forge: None,
        };
        let other = SmartlogSelection {
            digest: CommitDigest(String::from(other_node)),
            index: 1,
        };
        assert_eq!(
            "Enter: diff -c abcdef0123",
            smartlog_enter_hint(&other_view, Some(&other), Some(DiffTool::Sl))
        );
        assert_eq!(
            "Enter: open",
            smartlog_enter_hint(&view, None, Some(DiffTool::Sl))
        );
    }

    #[test]
    fn test_file_list_nav_scrolls_to_top_and_up_past_first_file() {
        assert_eq!(
            Some(FileListNav::Select {
                index: 0,
                scroll: FileListScroll::Top,
            }),
            file_list_nav(KeyAction::ScrollTop, 3, 7, 10, false)
        );
        assert_eq!(
            Some(FileListNav::Select {
                index: 0,
                scroll: FileListScroll::Top,
            }),
            file_list_nav(KeyAction::ScrollTop, 0, 7, 10, false)
        );
        assert_eq!(
            Some(FileListNav::ScrollViewUp),
            file_list_nav(KeyAction::ScrollUp, 0, 7, 10, false)
        );
        assert_eq!(
            Some(FileListNav::ScrollViewPageUp),
            file_list_nav(KeyAction::ScrollPageUp, 0, 7, 10, false)
        );
        assert_eq!(
            Some(FileListNav::Select {
                index: 1,
                scroll: FileListScroll::EnsureSelected,
            }),
            file_list_nav(KeyAction::ScrollUp, 2, 7, 10, false)
        );
        // After scrolling up into a long commit message (file 0 below viewport),
        // Down scrolls down through the message until file 0 is back in view.
        assert_eq!(
            Some(FileListNav::ScrollViewDown),
            file_list_nav(KeyAction::ScrollDown, 0, 7, 10, true)
        );
        assert_eq!(
            Some(FileListNav::ScrollViewPageDown),
            file_list_nav(KeyAction::ScrollPageDown, 0, 7, 10, true)
        );
        assert_eq!(
            Some(FileListNav::Select {
                index: 1,
                scroll: FileListScroll::EnsureSelected,
            }),
            file_list_nav(KeyAction::ScrollDown, 0, 7, 10, false)
        );
        assert_eq!(
            Some(FileListNav::Select {
                index: 6,
                scroll: FileListScroll::Bottom,
            }),
            file_list_nav(KeyAction::ScrollBottom, 0, 7, 10, true)
        );
    }

    #[test]
    fn test_colon_maps_to_command_action() {
        let key = KeyEvent {
            code: KeyCode::Char(':'),
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        };
        assert_eq!(true, matches!(key_action(&key), Some(KeyAction::Command)));
    }
}
