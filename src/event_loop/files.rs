use std::cmp;
use std::io;

use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyEventKind;

use crate::capture::CaptureSpec;
use crate::diff::model::DiffOutput;
use crate::diff::model::file_header_text;
use crate::diff::preamble::CommitPreamble;
use crate::diff::stat::file_list_lines;
use crate::event_loop::event_loop::EventLoop;
use crate::event_loop::keys::KeyAction;
use crate::event_loop::keys::key_action;
use crate::event_loop::keys::list_page_size;
use crate::event_loop::mode::CommandBack;
use crate::event_loop::mode::HelpBack;
use crate::event_loop::mode::KeyResult;
use crate::event_loop::mode::Mode;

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

impl EventLoop {
    pub(crate) fn open_file_list(&mut self, out: &mut io::Stdout) -> anyhow::Result<KeyResult> {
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

    fn open_selected_file(&mut self, out: &mut io::Stdout) -> anyhow::Result<KeyResult> {
        let n_files = self.output.files().len();
        // Untracked rows have no diff to open; stay on the stat page.
        if self.file_list_index >= n_files {
            if self.file_list_index < self.output.stat_row_count() {
                return Ok(KeyResult::Continue);
            }
        }
        if n_files > 0 {
            let index = cmp::min(self.file_list_index, n_files - 1);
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
            Ok(spec) => matches!(*spec, CaptureSpec::Commit { .. }) || spec.is_rev_prev(),
            Err(err) => {
                let spec = err.into_inner();
                matches!(*spec, CaptureSpec::Commit { .. }) || spec.is_rev_prev()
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
    pub(crate) fn paint_file_list(
        &mut self,
        force: bool,
        out: &mut io::Stdout,
    ) -> anyhow::Result<()> {
        self.paint_file_list_with_scroll(force, FileListScroll::EnsureSelected, out)
    }

    pub(crate) fn file_list_hint(&self) -> &'static str {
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

    pub(crate) fn retain_file_list_selection(&mut self, output: &DiffOutput) {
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

    pub(crate) async fn on_files_key(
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
            | KeyAction::SearchForward
            | KeyAction::SearchBackward
            | KeyAction::SearchNext
            | KeyAction::SearchPrev
            | KeyAction::SetMark
            | KeyAction::GotoMark => Ok(KeyResult::Continue),
        }
    }
}

/// Identity of each diff-stat row, so a refresh can keep the same
/// selection. Diff files and untracked paths use different prefixes
/// because a path can match a header label.
fn stat_list_labels(output: &DiffOutput) -> Vec<String> {
    let mut labels = Vec::new();
    for file in output.files() {
        labels.push(format!("f:{}", file_header_text(file)));
    }
    for path in output.untracked() {
        labels.push(format!("u:{path}"));
    }
    labels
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
    use crate::event_loop::files::FileListNav;
    use crate::event_loop::files::FileListScroll;
    use crate::event_loop::files::file_list_nav;
    use crate::event_loop::keys::KeyAction;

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
}
