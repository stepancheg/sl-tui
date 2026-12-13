use std::cmp;

use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyEventKind;

use crate::diff::model::DiffOutput;
use crate::diff::model::file_header_text;
use crate::diff::preamble::CommitPreamble;
use crate::diff::stat::file_list_lines;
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
use crate::event_loop::smartlog::open_smartlog;
use crate::render::renderer::Renderer;
use crate::terminal::width::Width;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum FileListScroll {
    EnsureSelected,
    Keep,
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

/// Selection state for the diff-stat file list view.
pub(crate) struct FileListState {
    /// Selected row in the file list.
    pub(crate) index: usize,
}

impl FileListState {
    pub(crate) fn new() -> FileListState {
        FileListState { index: 0 }
    }

    pub(crate) fn hint(&self, output: &DiffOutput) -> &'static str {
        let files_len = output.files().len();
        if self.index >= files_len && !output.untracked().is_empty() {
            "untracked"
        } else {
            "Enter: go to file"
        }
    }

    pub(crate) fn retain_selection(&mut self, old: &DiffOutput, new: &DiffOutput) {
        let old_labels = stat_list_labels(old);
        let selected = old_labels.get(self.index).cloned();
        let new_labels = stat_list_labels(new);
        if let Some(label) = selected {
            if let Some(i) = new_labels.iter().position(|l| *l == label) {
                self.index = i;
                return;
            }
        }
        if new_labels.is_empty() {
            self.index = 0;
        } else if self.index >= new_labels.len() {
            self.index = new_labels.len() - 1;
        }
    }

    /// Rebuild the stat page lines for `renderer`.
    ///
    /// `force_scroll` is set when entering the stat page from another
    /// view so the selected row is scrolled into view even if the
    /// rendered lines did not change. On a background refresh of an
    /// unchanged list, `force_scroll` is false so the scroll position
    /// is left alone.
    pub(crate) fn sync(
        &mut self,
        output: &DiffOutput,
        show_preamble: bool,
        renderer: &mut Renderer,
        width: Width,
        force_scroll: bool,
    ) {
        self.sync_with_scroll(
            output,
            show_preamble,
            renderer,
            width,
            force_scroll,
            FileListScroll::EnsureSelected,
        );
    }

    fn selected_below_viewport(
        &self,
        output: &DiffOutput,
        show_preamble: bool,
        renderer: &Renderer,
    ) -> bool {
        let preamble = stat_commit_preamble(output, show_preamble);
        let row = preamble.row_count().saturating_add(self.index);
        row > renderer.bottom_line_index()
    }

    fn sync_with_scroll(
        &mut self,
        output: &DiffOutput,
        show_preamble: bool,
        renderer: &mut Renderer,
        width: Width,
        force_scroll: bool,
        scroll: FileListScroll,
    ) {
        let files = output.files();
        let untracked = output.untracked();
        let n = files.len().saturating_add(untracked.len());
        if n == 0 {
            self.index = 0;
        } else if self.index >= n {
            self.index = n - 1;
        }
        let preamble = stat_commit_preamble(output, show_preamble);
        let lines = file_list_lines(
            &files,
            untracked,
            self.index,
            renderer.terminal_bg(),
            width,
            &preamble,
        );
        let same_lines = renderer.lines() == lines.as_slice();
        if !same_lines {
            renderer.set_lines(lines);
        }
        match scroll {
            FileListScroll::EnsureSelected if force_scroll || !same_lines => {
                let row = preamble.row_count().saturating_add(self.index);
                renderer.ensure_line_visible(row);
            }
            FileListScroll::EnsureSelected => {}
            FileListScroll::Keep => {}
            FileListScroll::Top => {
                renderer.scroll_top();
            }
            FileListScroll::Bottom => {
                renderer.scroll_bottom();
            }
        }
    }

    fn apply_nav(
        &mut self,
        nav: FileListNav,
        output: &DiffOutput,
        show_preamble: bool,
        renderer: &mut Renderer,
        width: Width,
    ) {
        match nav {
            FileListNav::Select { index, scroll } => {
                let n = output.stat_row_count();
                if n == 0 {
                    self.index = 0;
                } else {
                    self.index = cmp::min(index, n - 1);
                }
                self.sync_with_scroll(output, show_preamble, renderer, width, false, scroll);
            }
            FileListNav::ScrollViewUp => {
                renderer.scroll_up();
            }
            FileListNav::ScrollViewDown => {
                renderer.scroll_down();
            }
            FileListNav::ScrollViewPageUp => {
                renderer.scroll_page_up();
            }
            FileListNav::ScrollViewPageDown => {
                renderer.scroll_page_down();
            }
        }
    }
}

pub(crate) fn open_file_list(el: &mut EventLoop) -> KeyResult {
    let n = el.output.diff.files().len();
    el.files.index = match el.output.renderer.current_file_index() {
        Some(i) if i < n => i,
        _ => 0,
    };
    el.mode = Mode::Files;
    // Show the commit description (when present) from the top.
    // sync keeps the selected file on screen.
    el.help_renderer.scroll_top();
    el.files.sync(
        &el.output.diff,
        el.capture.shows_preamble(),
        &mut el.help_renderer,
        el.size.width,
        true,
    );
    KeyResult::Continue
}

fn close_file_list(el: &mut EventLoop) -> KeyResult {
    el.mode = Mode::Output;
    KeyResult::Continue
}

fn open_selected_file(el: &mut EventLoop) -> KeyResult {
    let n_files = el.output.diff.files().len();
    // Untracked rows have no diff to open; stay on the stat page.
    if el.files.index >= n_files {
        if el.files.index < el.output.diff.stat_row_count() {
            return KeyResult::Continue;
        }
    }
    if n_files > 0 {
        let index = cmp::min(el.files.index, n_files - 1);
        el.output.jump_to_file(index);
    }
    el.mode = Mode::Output;
    KeyResult::Continue
}

pub(crate) async fn on_files_key(el: &mut EventLoop, key: KeyEvent) -> KeyResult {
    if key.kind != KeyEventKind::Press {
        return KeyResult::Continue;
    }
    // Enter opens the file. key_action maps Enter to ScrollDown, so
    // handle it before that table.
    if key.code == KeyCode::Enter {
        return open_selected_file(el);
    }
    let Some(action) = key_action(&key) else {
        return KeyResult::Continue;
    };
    let n = el.output.diff.stat_row_count();
    let page = list_page_size(el.size);
    let show_preamble = el.capture.shows_preamble();
    let selected_below =
        el.files
            .selected_below_viewport(&el.output.diff, show_preamble, &el.help_renderer);
    if let Some(nav) = file_list_nav(action, el.files.index, n, page, selected_below) {
        el.files.apply_nav(
            nav,
            &el.output.diff,
            show_preamble,
            &mut el.help_renderer,
            el.size.width,
        );
        return KeyResult::Continue;
    }
    match action {
        KeyAction::Quit => KeyResult::Quit,
        KeyAction::FileList => open_selected_file(el),
        KeyAction::DismissMessage => close_file_list(el),
        KeyAction::Help => open_help(el, HelpBack::Files),
        KeyAction::Command => begin_command(el, CommandBack::Files),
        KeyAction::Refresh => KeyResult::Refresh,
        KeyAction::ContextLess | KeyAction::ContextMore => el.change_context(action),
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
        KeyAction::Smartlog => open_smartlog(el).await,
        KeyAction::CursorPageTop => {
            let preamble = stat_commit_preamble(&el.output.diff, show_preamble);
            let top = el.help_renderer.top_line_index();
            if let Some(index) = page_top_stat_index(n, preamble.row_count(), top) {
                el.files.apply_nav(
                    FileListNav::Select {
                        index,
                        scroll: FileListScroll::Keep,
                    },
                    &el.output.diff,
                    show_preamble,
                    &mut el.help_renderer,
                    el.size.width,
                );
            }
            KeyResult::Continue
        }
        KeyAction::CursorPageMiddle => {
            let preamble = stat_commit_preamble(&el.output.diff, show_preamble);
            let top = el.help_renderer.top_line_index();
            let bottom = el.help_renderer.bottom_line_index();
            if let Some(index) = page_middle_stat_index(n, preamble.row_count(), top, bottom) {
                el.files.apply_nav(
                    FileListNav::Select {
                        index,
                        scroll: FileListScroll::Keep,
                    },
                    &el.output.diff,
                    show_preamble,
                    &mut el.help_renderer,
                    el.size.width,
                );
            }
            KeyResult::Continue
        }
        KeyAction::CursorPageBottom => {
            let preamble = stat_commit_preamble(&el.output.diff, show_preamble);
            let bottom = el.help_renderer.bottom_line_index();
            if let Some(index) = page_bottom_stat_index(n, preamble.row_count(), bottom) {
                el.files.apply_nav(
                    FileListNav::Select {
                        index,
                        scroll: FileListScroll::Keep,
                    },
                    &el.output.diff,
                    show_preamble,
                    &mut el.help_renderer,
                    el.size.width,
                );
            }
            KeyResult::Continue
        }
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
        | KeyAction::GotoMark => KeyResult::Continue,
    }
}

fn stat_commit_preamble(output: &DiffOutput, show_preamble: bool) -> CommitPreamble {
    if !show_preamble {
        return CommitPreamble::empty();
    }
    CommitPreamble::from_preamble(&output.preamble_lines())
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

/// First visible stat-row index for `H`, given the preamble height and
/// viewport top line. Returns `None` when the list is empty.
fn page_top_stat_index(stat_count: usize, preamble_rows: usize, top_line: usize) -> Option<usize> {
    if stat_count == 0 {
        return None;
    }
    Some(cmp::min(
        top_line.saturating_sub(preamble_rows),
        stat_count - 1,
    ))
}

/// Middle visible stat-row index for `M`, given the preamble height and
/// visible line range. Returns `None` when the list is empty.
fn page_middle_stat_index(
    stat_count: usize,
    preamble_rows: usize,
    top_line: usize,
    bottom_line: usize,
) -> Option<usize> {
    let top = page_top_stat_index(stat_count, preamble_rows, top_line)?;
    let bottom = page_bottom_stat_index(stat_count, preamble_rows, bottom_line)?;
    Some(top + bottom.saturating_sub(top) / 2)
}

/// Last visible stat-row index for `L`, given the preamble height and
/// viewport bottom line. Returns `None` when the list is empty.
fn page_bottom_stat_index(
    stat_count: usize,
    preamble_rows: usize,
    bottom_line: usize,
) -> Option<usize> {
    if stat_count == 0 {
        return None;
    }
    Some(cmp::min(
        bottom_line.saturating_sub(preamble_rows),
        stat_count - 1,
    ))
}

#[cfg(test)]
mod tests {
    use crate::event_loop::files::FileListNav;
    use crate::event_loop::files::FileListScroll;
    use crate::event_loop::files::file_list_nav;
    use crate::event_loop::files::page_bottom_stat_index;
    use crate::event_loop::files::page_middle_stat_index;
    use crate::event_loop::files::page_top_stat_index;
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

    #[test]
    fn test_stat_page_top_and_bottom_index() {
        assert_eq!(None, page_top_stat_index(0, 0, 0));
        assert_eq!(None, page_middle_stat_index(0, 0, 0, 10));
        assert_eq!(None, page_bottom_stat_index(0, 0, 10));

        // Plain list without preamble, scrolled to rows 5..=19 out of 30 files.
        assert_eq!(Some(5), page_top_stat_index(30, 0, 5));
        assert_eq!(Some(12), page_middle_stat_index(30, 0, 5, 19));
        assert_eq!(Some(19), page_bottom_stat_index(30, 0, 19));

        // Short list fitting within the viewport.
        assert_eq!(Some(0), page_top_stat_index(7, 0, 0));
        assert_eq!(Some(3), page_middle_stat_index(7, 0, 0, 20));
        assert_eq!(Some(6), page_bottom_stat_index(7, 0, 20));

        // Commit preamble of 5 rows visible at the top of the viewport (0..=19).
        assert_eq!(Some(0), page_top_stat_index(30, 5, 0));
        assert_eq!(Some(7), page_middle_stat_index(30, 5, 0, 19));
        assert_eq!(Some(14), page_bottom_stat_index(30, 5, 19));

        // Scrolled past the 5-row preamble (10..=29).
        assert_eq!(Some(5), page_top_stat_index(30, 5, 10));
        assert_eq!(Some(14), page_middle_stat_index(30, 5, 10, 29));
        assert_eq!(Some(24), page_bottom_stat_index(30, 5, 29));
    }
}
