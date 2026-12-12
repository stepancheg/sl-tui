use std::cmp;
use std::future;
use std::io;
use std::sync::atomic::Ordering;

use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyEventKind;
use crossterm::event::KeyModifiers;
use tokio::sync::mpsc::Receiver;

use crate::capture::CaptureSpec;
use crate::diff::model::DiffOutput;
use crate::event_loop::event_loop::EventLoop;
use crate::event_loop::keys::KeyAction;
use crate::event_loop::keys::key_action;
use crate::event_loop::keys::list_page_size;
use crate::event_loop::mode::CommandBack;
use crate::event_loop::mode::HelpBack;
use crate::event_loop::mode::KeyResult;
use crate::event_loop::mode::Mode;
use crate::repo::pr_status_actor::PrStatusBatch;
use crate::repo::pr_status_actor::PrStatusJob;
use crate::repo::repo::DiffTool;
use crate::repo::sl::smartlog::SmartlogView;
use crate::repo::sl::smartlog::current_commit_index;
use crate::repo::sl::smartlog::fetch_smartlog;
use crate::repo::sl::smartlog::find_commit_index;
use crate::repo::sl::smartlog_actor::SmartlogPollMsg;
use crate::smartlog::SmartlogSelection;
use crate::smartlog::commit_header_row;
use crate::smartlog::commit_row_range;
use crate::smartlog::render_lines;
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
    /// Keeps the selected header row at the same distance from the viewport
    /// top when a background poll updates the tree.
    KeepOffset {
        old_row: usize,
        old_top: usize,
    },
    Top,
    Bottom,
}

impl EventLoop {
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

    pub(crate) fn request_pr_statuses(&mut self) {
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

    pub(crate) fn on_pr_statuses(
        &mut self,
        batch: PrStatusBatch,
        out: &mut io::Stdout,
    ) -> anyhow::Result<()> {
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

    pub(crate) fn disable_smartlog_poll(&self) {
        let was = self.smartlog_live.swap(false, Ordering::SeqCst);
        if was {
            self.smartlog_wake_tx.notify_one();
        }
    }

    pub(crate) fn on_smartlog_poll(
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

    pub(crate) async fn open_smartlog(
        &mut self,
        out: &mut io::Stdout,
    ) -> anyhow::Result<KeyResult> {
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

    pub(crate) fn paint_smartlog(
        &mut self,
        force: bool,
        out: &mut io::Stdout,
    ) -> anyhow::Result<()> {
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

    pub(crate) async fn on_smartlog_key(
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
            | KeyAction::Dash
            | KeyAction::SearchForward
            | KeyAction::SearchBackward
            | KeyAction::SearchNext
            | KeyAction::SearchPrev
            | KeyAction::SetMark
            | KeyAction::GotoMark => Ok(KeyResult::Continue),
        }
    }

    pub(crate) async fn refresh_smartlog_after_command(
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
}

pub(crate) async fn recv_smartlog_poll(
    rx: &mut Option<Receiver<SmartlogPollMsg>>,
) -> Option<SmartlogPollMsg> {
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
pub(crate) fn smartlog_enter_hint(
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
