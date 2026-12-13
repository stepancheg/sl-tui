use std::cmp;

use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyEventKind;
use crossterm::event::KeyModifiers;

use crate::command::parse::UNKNOWN_COMMAND_PREFIX;
use crate::render::renderer::Renderer;
use crate::search::state::INVALID_PATTERN;
use crate::search::state::NO_PREVIOUS_SEARCH;
use crate::search::state::PATTERN_NOT_FOUND;
use crate::search::state::is_case_mode_status;
use crate::terminal::size::Size;
use crate::util::mark::NOT_SET;

#[derive(Clone, Copy)]
pub(crate) enum KeyAction {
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
    /// Move list selection to the top / middle / bottom visible entry on the page (`H` / `M` / `L`).
    CursorPageTop,
    CursorPageMiddle,
    CursorPageBottom,
    Redraw,
    SetMark,
    GotoMark,
    ContextLess,
    ContextMore,
    FileList,
    Smartlog,
}

pub(crate) fn apply_scroll_action(view: &mut Renderer, action: KeyAction) {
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
        | KeyAction::Smartlog
        | KeyAction::SearchForward
        | KeyAction::SearchBackward
        | KeyAction::SearchNext
        | KeyAction::SearchPrev
        | KeyAction::SetMark
        | KeyAction::GotoMark
        | KeyAction::CursorPageTop
        | KeyAction::CursorPageMiddle
        | KeyAction::CursorPageBottom => {}
    }
}

pub(crate) fn list_page_size(size: Size) -> usize {
    let rows = cmp::max(size.height.0.saturating_sub(1), 1);
    usize::try_from(rows).unwrap_or(1)
}

pub(crate) fn is_dismissable_status(status: &str) -> bool {
    status.starts_with(PATTERN_NOT_FOUND)
        || status == NO_PREVIOUS_SEARCH
        || status == INVALID_PATTERN
        || status == NOT_SET
        || status.starts_with("context ")
        || status.starts_with(UNKNOWN_COMMAND_PREFIX)
        || is_case_mode_status(status)
}

pub(crate) fn key_action(key: &KeyEvent) -> Option<KeyAction> {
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
        KeyCode::Char('H')
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            Some(KeyAction::CursorPageTop)
        }
        KeyCode::Char('M')
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            Some(KeyAction::CursorPageMiddle)
        }
        KeyCode::Char('L')
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            Some(KeyAction::CursorPageBottom)
        }
        KeyCode::Char(' ') | KeyCode::PageDown => Some(KeyAction::ScrollPageDown),
        KeyCode::PageUp => Some(KeyAction::ScrollPageUp),
        KeyCode::Char('s')
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            Some(KeyAction::FileList)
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

#[cfg(test)]
mod tests {
    use crossterm::event::KeyCode;
    use crossterm::event::KeyEvent;
    use crossterm::event::KeyEventKind;
    use crossterm::event::KeyEventState;
    use crossterm::event::KeyModifiers;

    use crate::event_loop::keys::KeyAction;
    use crate::event_loop::keys::key_action;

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

    #[test]
    fn test_h_and_l_map_to_cursor_page_top_and_bottom() {
        let press = |code, modifiers| KeyEvent {
            code,
            modifiers,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        };
        assert_eq!(
            true,
            matches!(
                key_action(&press(KeyCode::Char('H'), KeyModifiers::SHIFT)),
                Some(KeyAction::CursorPageTop)
            )
        );
        assert_eq!(
            true,
            matches!(
                key_action(&press(KeyCode::Char('M'), KeyModifiers::SHIFT)),
                Some(KeyAction::CursorPageMiddle)
            )
        );
        assert_eq!(
            true,
            matches!(
                key_action(&press(KeyCode::Char('L'), KeyModifiers::SHIFT)),
                Some(KeyAction::CursorPageBottom)
            )
        );
        // Ctrl+L stays Redraw; Ctrl+H does not trigger CursorPageTop.
        assert_eq!(
            true,
            matches!(
                key_action(&press(
                    KeyCode::Char('L'),
                    KeyModifiers::CONTROL | KeyModifiers::SHIFT
                )),
                Some(KeyAction::Redraw)
            )
        );
        assert_eq!(
            true,
            key_action(&press(KeyCode::Char('H'), KeyModifiers::CONTROL)).is_none()
        );
    }
}
