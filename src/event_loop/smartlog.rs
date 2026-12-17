use std::cmp;
use std::collections::HashMap;

use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyEventKind;
use crossterm::event::KeyModifiers;
use tokio::sync::mpsc::UnboundedSender;

use crate::capture::spec::CaptureSpec;
use crate::event_loop::command::begin_command;
use crate::event_loop::event_loop::EventLoop;
use crate::event_loop::help::open_help;
use crate::event_loop::keys::KeyAction;
use crate::event_loop::keys::key_action;
use crate::event_loop::keys::list_page_size;
use crate::event_loop::mode::CommandBack;
use crate::event_loop::mode::HelpBack;
use crate::event_loop::mode::KeyResult;
use crate::event_loop::mode::Mode;
use crate::render::renderer::Renderer;
use crate::repo::forge::Forge;
use crate::repo::pr_status::actor::PrStatusBatch;
use crate::repo::pr_status::actor::PrStatusJob;
use crate::repo::pr_status::status::PrStatus;
use crate::repo::repo::DiffTool;
use crate::repo::sl::command::WorkingCopyStatus;
use crate::repo::sl::smartlog::SmartlogView;
use crate::repo::sl::smartlog::current_commit_index;
use crate::repo::sl::smartlog::fetch_smartlog;
use crate::repo::sl::smartlog::find_commit_index;
use crate::repo::sl::smartlog_actor::SmartlogPollControl;
use crate::repo::sl::smartlog_actor::SmartlogPollMsg;
use crate::smartlog::SmartlogSelection;
use crate::smartlog::commit_header_row;
use crate::smartlog::commit_row_range;
use crate::smartlog::page_bottom_commit;
use crate::smartlog::page_middle_commit;
use crate::smartlog::page_top_commit;
use crate::smartlog::render_lines;
use crate::term::width::Width;
use crate::theme::row_highlight;
use crate::util::time::ts_secs::TimestampsSecs;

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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SmartlogScroll {
    EnsureSelected,
    /// Leave the viewport scroll position untouched (`H` / `M` / `L`).
    Keep,
    /// Keeps the selected header row at the same distance from the viewport
    /// top when a background poll updates the tree.
    KeepOffset {
        old_row: usize,
        old_top: usize,
    },
    Top,
    Bottom,
}

/// Review/CI status cache for smartlog `#N` links. Filled in the
/// background; the tree paints `#N` alone until a result arrives.
struct PrStatusState {
    statuses: HashMap<u64, PrStatus>,
    forge: Option<Forge>,
    tx: UnboundedSender<PrStatusJob>,
}

impl PrStatusState {
    fn new(tx: UnboundedSender<PrStatusJob>) -> PrStatusState {
        PrStatusState {
            statuses: HashMap::new(),
            forge: None,
            tx,
        }
    }

    /// `bypass_cooldown` skips the [`PR_STATUS_REFRESH`] reuse window
    /// so open and `r` always hit the forge.
    fn enqueue(&mut self, view: &SmartlogView, bypass_cooldown: bool) {
        let Some(forge) = view.forge.clone() else {
            return;
        };
        if self.forge.as_ref() != Some(&forge) {
            self.statuses.clear();
            self.forge = Some(forge.clone());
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
        let _ = self.tx.send(PrStatusJob {
            forge,
            numbers,
            bypass_cooldown,
        });
    }

    fn apply(&mut self, batch: PrStatusBatch) -> bool {
        // A fetch started for the previous remote can finish after
        // the tree's forge changed. Its PR numbers are not this map.
        if self.forge.as_ref() != Some(&batch.forge) {
            return false;
        }
        for (number, status) in batch.statuses {
            self.statuses.insert(number, status);
        }
        true
    }
}

/// Smartlog view state, poll control, and PR status cache.
pub(crate) struct SmartlogState {
    /// Latest smartlog snapshot for the `t` view.
    view: Option<SmartlogView>,
    /// Selected commit in the smartlog view (digest and index).
    sel: Option<SmartlogSelection>,
    /// Latest working-copy status (`?`/`M`/`?M`) loaded asynchronously;
    /// `None` while loading.
    working_copy_status: Option<WorkingCopyStatus>,
    /// True when smartlog was opened from the diffstat page, so Esc
    /// returns there.
    pub(crate) from_files: bool,
    poll: SmartlogPollControl,
    pr: PrStatusState,
}

impl SmartlogState {
    pub(crate) fn new(
        poll: SmartlogPollControl,
        pr_status_tx: UnboundedSender<PrStatusJob>,
    ) -> SmartlogState {
        SmartlogState {
            view: None,
            sel: None,
            working_copy_status: None,
            from_files: false,
            poll,
            pr: PrStatusState::new(pr_status_tx),
        }
    }

    pub(crate) fn is_live(&self) -> bool {
        self.poll.is_live()
    }

    pub(crate) fn disable_poll(&self) {
        self.poll.disable();
    }

    pub(crate) fn working_copy_status(&self) -> Option<WorkingCopyStatus> {
        self.working_copy_status
    }

    pub(crate) fn on_working_copy_status(&mut self, status: WorkingCopyStatus) {
        self.working_copy_status = Some(status);
    }

    pub(crate) fn request_pr_statuses(&mut self) {
        if let Some(view) = &self.view {
            self.pr.enqueue(view, false);
        }
    }

    pub(crate) fn enter_hint(&self, tool: Option<DiffTool>) -> String {
        match &self.view {
            Some(view) => smartlog_enter_hint(view, self.sel.as_ref(), tool),
            None => String::new(),
        }
    }

    /// Revision of the currently selected commit. When `dot_for_current`
    /// is true, row 0 `@` is returned as `"."`.
    pub(crate) fn selected_commit_rev(&self, dot_for_current: bool) -> Option<String> {
        let view = self.view.as_ref()?;
        let index = self.sel.as_ref()?.resolve(view)?;
        let commit = view.commits.get(index)?;
        if dot_for_current && index == 0 && commit.current {
            Some(String::from("."))
        } else {
            Some(commit.node.0.clone())
        }
    }

    /// Forge detected for the current smartlog snapshot, if any.
    pub(crate) fn forge(&self) -> Option<&Forge> {
        self.view.as_ref()?.forge.as_ref()
    }

    /// Selected commit's PR number. `None` when no commit is selected;
    /// `Some(None)` when the selected commit has no PR.
    pub(crate) fn selected_commit_pr(&self) -> Option<Option<u64>> {
        let view = self.view.as_ref()?;
        let index = self.sel.as_ref()?.resolve(view)?;
        let commit = view.commits.get(index)?;
        Some(commit.github_pr)
    }

    #[cfg(test)]
    pub(crate) fn set_view_for_test(&mut self, view: SmartlogView, index: usize) {
        self.sel = SmartlogSelection::at(&view, index);
        self.view = Some(view);
    }

    pub(crate) fn sync(&self, renderer: &mut Renderer, width: Width, force_scroll: bool) {
        self.sync_scroll(
            renderer,
            width,
            force_scroll,
            SmartlogScroll::EnsureSelected,
        );
    }

    pub(crate) fn on_pr_statuses(
        &mut self,
        batch: PrStatusBatch,
        in_smartlog_mode: bool,
        renderer: &mut Renderer,
        width: Width,
    ) {
        if !self.pr.apply(batch) {
            return;
        }
        if in_smartlog_mode {
            let scroll = self.keep_offset_scroll(renderer);
            self.sync_scroll(renderer, width, false, scroll);
        }
    }

    pub(crate) fn on_poll(
        &mut self,
        msg: SmartlogPollMsg,
        in_smartlog_mode: bool,
        renderer: &mut Renderer,
        width: Width,
    ) {
        if msg.epoch != self.poll.epoch() {
            return;
        }
        if !self.poll.is_live() {
            return;
        }
        let scroll = self.keep_offset_scroll(renderer);
        let next_sel = match &self.sel {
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
        self.sel = next_sel;
        self.view = Some(msg.view);
        self.request_pr_statuses();
        if in_smartlog_mode {
            self.sync_scroll(renderer, width, false, scroll);
        }
    }

    fn keep_offset_scroll(&self, renderer: &Renderer) -> SmartlogScroll {
        match (&self.view, self.sel.as_ref()) {
            (Some(old), Some(sel)) => sel
                .resolve(old)
                .map(|index| SmartlogScroll::KeepOffset {
                    old_row: commit_header_row(old, index),
                    old_top: renderer.top_line_index(),
                })
                .unwrap_or(SmartlogScroll::EnsureSelected),
            _ => SmartlogScroll::EnsureSelected,
        }
    }

    /// Commit to highlight when the tree opens. In `-c` mode that is
    /// the commit being viewed. A refresh keeps the selected digest
    /// when it is still present, otherwise the previous index.
    fn open_selection(
        &self,
        in_smartlog_mode: bool,
        commit_rev: Option<&str>,
        view: &SmartlogView,
    ) -> Option<SmartlogSelection> {
        if in_smartlog_mode {
            if let Some(sel) = &self.sel {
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
        if let Some(rev) = commit_rev {
            if let Some(i) = find_commit_index(view, rev) {
                return SmartlogSelection::at(view, i);
            }
        }
        let i = current_commit_index(view).unwrap_or(0);
        SmartlogSelection::at(view, i)
    }

    fn resolved_index(&self) -> Option<usize> {
        let view = self.view.as_ref()?;
        let sel = self.sel.as_ref()?;
        sel.resolve(view)
    }

    fn sync_scroll(
        &self,
        renderer: &mut Renderer,
        width: Width,
        force_scroll: bool,
        scroll: SmartlogScroll,
    ) {
        let Some(view) = &self.view else {
            return;
        };
        let lines = render_lines(
            view,
            self.sel.as_ref(),
            &self.pr.statuses,
            TimestampsSecs::now(),
            renderer.terminal_bg(),
            width,
        );
        let same_lines = renderer.lines() == lines.as_slice();
        if !same_lines {
            renderer.set_lines(lines);
        }
        let fill_eol = self
            .sel
            .as_ref()
            .and_then(|sel| sel.resolve(view))
            .map(|index| {
                let (first, last) = commit_row_range(view, index);
                (first, last, row_highlight(renderer.terminal_bg()))
            });
        renderer.set_fill_eol(fill_eol);
        match scroll {
            SmartlogScroll::Top => {
                renderer.scroll_top();
            }
            SmartlogScroll::Bottom => {
                renderer.scroll_bottom();
            }
            SmartlogScroll::KeepOffset { old_row, old_top } if force_scroll || !same_lines => {
                if let Some(index) = self.sel.as_ref().and_then(|sel| sel.resolve(view)) {
                    let row = commit_header_row(view, index);
                    let top = smartlog_top_for_offset(old_row, old_top, row);
                    renderer.scroll_to_line(top);
                }
            }
            SmartlogScroll::EnsureSelected if force_scroll || !same_lines => {
                if let Some(index) = self.sel.as_ref().and_then(|sel| sel.resolve(view)) {
                    let (first, last) = commit_row_range(view, index);
                    renderer.ensure_lines_visible(first, last);
                }
            }
            SmartlogScroll::KeepOffset { .. }
            | SmartlogScroll::EnsureSelected
            | SmartlogScroll::Keep => {}
        }
    }

    fn move_sel(
        &mut self,
        renderer: &mut Renderer,
        width: Width,
        target: usize,
        scroll: SmartlogScroll,
    ) {
        let Some(view) = &self.view else {
            return;
        };
        if view.commits.is_empty() {
            self.sel = None;
            self.sync_scroll(renderer, width, false, scroll);
            return;
        }
        let last = view.commits.len().saturating_sub(1);
        let index = cmp::min(target, last);
        self.sel = SmartlogSelection::at(view, index);
        self.sync_scroll(renderer, width, false, scroll);
    }

    fn select_current(&mut self, renderer: &mut Renderer, width: Width) {
        if let Some(view) = &self.view {
            let index = current_commit_index(view).unwrap_or(0);
            self.sel = SmartlogSelection::at(view, index);
            self.sync(renderer, width, true);
        }
    }

    /// Move selection to the current commit (`@`) and scroll it into view.
    fn jump_to_current(&mut self, renderer: &mut Renderer, width: Width) {
        let Some(view) = &self.view else {
            return;
        };
        let Some(index) = current_commit_index(view) else {
            return;
        };
        self.sel = SmartlogSelection::at(view, index);
        self.sync(renderer, width, true);
    }
}

pub(crate) fn enter_smartlog_with_view(el: &mut EventLoop, view: SmartlogView) {
    let was_smartlog = matches!(el.mode, Mode::Smartlog);
    let from_files = match el.mode {
        Mode::Files => true,
        Mode::Smartlog => el.smartlog.from_files,
        _ => false,
    };
    if !was_smartlog && el.capture.is_default_working_copy() && el.output.has_snapshot {
        el.smartlog.working_copy_status = Some(WorkingCopyStatus {
            modified: !el.output.diff.files().is_empty(),
            untracked: !el.output.diff.untracked().is_empty(),
        });
    } else {
        el.smartlog.working_copy_status = None;
    }
    el.capture.disable();
    let commit_rev = el.capture.commit_rev();
    el.smartlog.from_files = from_files;
    el.smartlog.sel = el
        .smartlog
        .open_selection(was_smartlog, commit_rev.as_deref(), &view);
    el.smartlog.pr.enqueue(&view, true);
    el.smartlog.view = Some(view);
    el.mode = Mode::Smartlog;
    // Drop any poll that started before this snapshot and trigger an
    // immediate async working-copy status scan.
    el.smartlog.poll.bump_epoch();
    el.smartlog.poll.enable();
    el.smartlog.sync(&mut el.help_renderer, el.size.width, true);
    // Put the selected commit's header at the top.
    if let Some(view) = &el.smartlog.view {
        if let Some(index) = el.smartlog.sel.as_ref().and_then(|sel| sel.resolve(view)) {
            let row = commit_header_row(view, index);
            el.help_renderer.scroll_to_line(row);
        }
    }
}

pub(crate) async fn open_smartlog(el: &mut EventLoop) -> KeyResult {
    if el.capture.tool != Some(DiffTool::Sl) {
        el.status_error = Some(String::from("smartlog requires sl"));
        return KeyResult::Continue;
    }
    match fetch_smartlog().await {
        Ok(view) => {
            enter_smartlog_with_view(el, view);
            KeyResult::Continue
        }
        Err(err) => {
            el.status_error = Some(format!("smartlog: {err}"));
            KeyResult::Continue
        }
    }
}

fn close_smartlog(el: &mut EventLoop) -> KeyResult {
    el.smartlog.disable_poll();
    el.capture.enable();
    if el.smartlog.from_files {
        el.smartlog.from_files = false;
        el.mode = Mode::Files;
        el.files.sync(
            &el.output.diff,
            el.capture.shows_preamble(),
            &mut el.help_renderer,
            el.size.width,
            true,
        );
    } else {
        el.mode = Mode::Output;
    }
    KeyResult::Continue
}

fn apply_smartlog_selection(el: &mut EventLoop, open: SmartlogOpen) -> KeyResult {
    let Some(view) = &el.smartlog.view else {
        return close_smartlog(el);
    };
    let Some(index) = el.smartlog.resolved_index() else {
        return close_smartlog(el);
    };
    let Some(commit) = view.commits.get(index) else {
        return close_smartlog(el);
    };
    // Top `@` is spelled `.`; every other row uses the full digest.
    let rev = if index == 0 && commit.current {
        String::from(".")
    } else {
        commit.node.0.clone()
    };
    let is_current = commit.current;
    let Some(tool) = el.capture.tool else {
        return close_smartlog(el);
    };
    let spec = match open {
        SmartlogOpen::Enter => {
            // `@` is the working-copy parent (the current PR). Show
            // the working copy against the previous commit, not the
            // default `diff -r .` (uncommitted changes only) and not
            // `show` of that commit.
            if is_current {
                CaptureSpec::rev_prev(tool)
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
    el.capture.set_spec(spec);
    el.capture.enable();
    el.smartlog.disable_poll();
    el.smartlog.from_files = false;
    el.mode = Mode::Output;
    el.output.show_loading(&loading_label);
    KeyResult::Refresh
}

pub(crate) async fn on_smartlog_key(el: &mut EventLoop, key: KeyEvent) -> KeyResult {
    if key.kind != KeyEventKind::Press {
        return KeyResult::Continue;
    }
    if key.code == KeyCode::Enter {
        return apply_smartlog_selection(el, SmartlogOpen::Enter);
    }
    // `c` / `v` open -c / -r for the selected commit; `@` jumps to `@`.
    // `r` stays refresh.
    if !key.modifiers.contains(KeyModifiers::CONTROL) && !key.modifiers.contains(KeyModifiers::ALT)
    {
        match key.code {
            KeyCode::Char('c') | KeyCode::Char('C') => {
                return apply_smartlog_selection(el, SmartlogOpen::Change);
            }
            KeyCode::Char('v') | KeyCode::Char('V') => {
                return apply_smartlog_selection(el, SmartlogOpen::Rev);
            }
            KeyCode::Char('@') => {
                el.smartlog
                    .jump_to_current(&mut el.help_renderer, el.size.width);
                return KeyResult::Continue;
            }
            _ => {}
        }
    }
    let Some(action) = key_action(&key) else {
        return KeyResult::Continue;
    };
    let n = match &el.smartlog.view {
        Some(view) => view.commits.len(),
        None => 0,
    };
    let page = list_page_size(el.size);
    match action {
        KeyAction::Quit => KeyResult::Quit,
        KeyAction::Smartlog | KeyAction::DismissMessage => close_smartlog(el),
        KeyAction::Help => open_help(el, HelpBack::Smartlog),
        KeyAction::Command => begin_command(el, CommandBack::Smartlog),
        KeyAction::Refresh => {
            // Re-query the tree.
            open_smartlog(el).await
        }
        KeyAction::ContextLess | KeyAction::ContextMore => el.change_context(action),
        KeyAction::ScrollDown => {
            match el.smartlog.resolved_index() {
                Some(i) if i + 1 < n => {
                    el.smartlog.move_sel(
                        &mut el.help_renderer,
                        el.size.width,
                        i + 1,
                        SmartlogScroll::EnsureSelected,
                    );
                }
                None if n > 0 => {
                    el.smartlog.move_sel(
                        &mut el.help_renderer,
                        el.size.width,
                        0,
                        SmartlogScroll::EnsureSelected,
                    );
                }
                _ => {
                    el.help_renderer.scroll_down();
                }
            }
            KeyResult::Continue
        }
        KeyAction::ScrollUp => {
            match el.smartlog.resolved_index() {
                Some(i) if i > 0 => {
                    el.smartlog.move_sel(
                        &mut el.help_renderer,
                        el.size.width,
                        i - 1,
                        SmartlogScroll::EnsureSelected,
                    );
                }
                _ => {
                    el.help_renderer.scroll_up();
                }
            }
            KeyResult::Continue
        }
        KeyAction::ScrollTop => {
            el.smartlog
                .move_sel(&mut el.help_renderer, el.size.width, 0, SmartlogScroll::Top);
            KeyResult::Continue
        }
        KeyAction::ScrollBottom => {
            el.smartlog.move_sel(
                &mut el.help_renderer,
                el.size.width,
                n.saturating_sub(1),
                SmartlogScroll::Bottom,
            );
            KeyResult::Continue
        }
        KeyAction::CursorPageTop => {
            let target = el.smartlog.view.as_ref().and_then(|view| {
                page_top_commit(
                    view,
                    el.help_renderer.top_line_index(),
                    el.help_renderer.bottom_line_index(),
                )
            });
            if let Some(target) = target {
                el.smartlog.move_sel(
                    &mut el.help_renderer,
                    el.size.width,
                    target,
                    SmartlogScroll::Keep,
                );
            }
            KeyResult::Continue
        }
        KeyAction::CursorPageMiddle => {
            let target = el.smartlog.view.as_ref().and_then(|view| {
                page_middle_commit(
                    view,
                    el.help_renderer.top_line_index(),
                    el.help_renderer.bottom_line_index(),
                )
            });
            if let Some(target) = target {
                el.smartlog.move_sel(
                    &mut el.help_renderer,
                    el.size.width,
                    target,
                    SmartlogScroll::Keep,
                );
            }
            KeyResult::Continue
        }
        KeyAction::CursorPageBottom => {
            let target = el.smartlog.view.as_ref().and_then(|view| {
                page_bottom_commit(
                    view,
                    el.help_renderer.top_line_index(),
                    el.help_renderer.bottom_line_index(),
                )
            });
            if let Some(target) = target {
                el.smartlog.move_sel(
                    &mut el.help_renderer,
                    el.size.width,
                    target,
                    SmartlogScroll::Keep,
                );
            }
            KeyResult::Continue
        }
        KeyAction::ScrollPageDown => {
            match el.smartlog.resolved_index() {
                Some(i) if i + 1 < n => {
                    el.smartlog.move_sel(
                        &mut el.help_renderer,
                        el.size.width,
                        i.saturating_add(page),
                        SmartlogScroll::EnsureSelected,
                    );
                }
                None if n > 0 => {
                    el.smartlog.move_sel(
                        &mut el.help_renderer,
                        el.size.width,
                        0,
                        SmartlogScroll::EnsureSelected,
                    );
                }
                _ => {
                    el.help_renderer.scroll_page_down();
                }
            }
            KeyResult::Continue
        }
        KeyAction::ScrollPageUp => {
            match el.smartlog.resolved_index() {
                Some(i) if i > 0 => {
                    el.smartlog.move_sel(
                        &mut el.help_renderer,
                        el.size.width,
                        i.saturating_sub(page),
                        SmartlogScroll::EnsureSelected,
                    );
                }
                _ => {
                    el.help_renderer.scroll_page_up();
                }
            }
            KeyResult::Continue
        }
        KeyAction::Redraw => {
            el.frames.invalidate();
            KeyResult::Continue
        }
        KeyAction::ScrollViewDown => {
            el.help_renderer.scroll_down();
            KeyResult::Continue
        }
        KeyAction::ScrollViewUp => {
            el.help_renderer.scroll_up();
            KeyResult::Continue
        }
        KeyAction::FileList
        | KeyAction::Dash
        | KeyAction::SearchForward
        | KeyAction::SearchBackward
        | KeyAction::SearchNext
        | KeyAction::SearchPrev
        | KeyAction::SetMark
        | KeyAction::GotoMark => KeyResult::Continue,
    }
}

pub(crate) async fn refresh_smartlog_after_command(el: &mut EventLoop, select_current: bool) {
    open_smartlog(el).await;
    if select_current {
        el.smartlog
            .select_current(&mut el.help_renderer, el.size.width);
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
        CaptureSpec::rev_prev(tool).mode_status()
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

#[cfg(test)]
mod tests {
    use crate::event_loop::smartlog::smartlog_enter_hint;
    use crate::event_loop::smartlog::smartlog_top_for_offset;
    use crate::repo::digest::CommitDigest;
    use crate::repo::repo::DiffTool;
    use crate::repo::sl::smartlog::SmartlogCommit;
    use crate::repo::sl::smartlog::SmartlogView;
    use crate::smartlog::SmartlogSelection;
    use crate::util::time::ts_secs::TimestampsSecs;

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
}
