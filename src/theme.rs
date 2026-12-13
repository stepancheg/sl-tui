use crate::terminal::bg::TerminalBg;
use crate::terminal::color::TerminalColor;
use crate::terminal::style::Style;

/// Neovim `NvimLightYellow`.
pub(crate) const NVIM_LIGHT_YELLOW: TerminalColor = TerminalColor::Rgb(0xfc, 0xe0, 0x94);
/// Neovim `NvimDarkYellow`.
pub(crate) const NVIM_DARK_YELLOW: TerminalColor = TerminalColor::Rgb(0x6b, 0x53, 0x00);
/// Neovim `NvimLightGrey1`.
const NVIM_LIGHT_GREY1: TerminalColor = TerminalColor::Rgb(0xee, 0xf1, 0xf8);
/// Neovim `NvimDarkGrey1`.
pub(crate) const NVIM_DARK_GREY1: TerminalColor = TerminalColor::Rgb(0x07, 0x08, 0x0d);

// Diff and diffstat styles follow Sapling's default 256-color scheme
// (`eden/scm/sapling/color.py`).

/// Sapling `diff.diffline` (`bold`).
pub(crate) const DIFF_FILE_HEADER_STYLE: Style = Style::BOLD;

/// Sapling `diff.hunk` (`magenta`).
pub(crate) const DIFF_HUNK_HEADER_STYLE: Style = Style::fg(TerminalColor::Magenta);

/// Sapling `diff.inserted` (`color40`): `+` prefix and pure-insert blocks.
pub(crate) const DIFF_INSERT_STYLE: Style = Style::fg(TerminalColor::Ansi256(40));

/// Sapling `diff.inserted.changed` (`color40`): changed words on inserted lines.
pub(crate) const DIFF_INSERT_CHANGED_STYLE: Style = Style::fg(TerminalColor::Ansi256(40));

/// Sapling `diff.inserted.unchanged` (`color28`): unchanged words on inserted lines.
pub(crate) const DIFF_INSERT_UNCHANGED_STYLE: Style = Style::fg(TerminalColor::Ansi256(28));

/// Sapling `diff.deleted` (`color160`): `-` prefix and pure-delete blocks.
pub(crate) const DIFF_DELETE_STYLE: Style = Style::fg(TerminalColor::Ansi256(160));

/// Sapling `diff.deleted.changed` (`color196`): changed words on deleted lines.
pub(crate) const DIFF_DELETE_CHANGED_STYLE: Style = Style::fg(TerminalColor::Ansi256(196));

/// Sapling `diff.deleted.unchanged` (`color124`): unchanged words on deleted lines.
pub(crate) const DIFF_DELETE_UNCHANGED_STYLE: Style = Style::fg(TerminalColor::Ansi256(124));

pub(crate) const DIFF_NOTE_STYLE: Style = Style::DIM;

/// Sapling `diffstat.inserted` (`green`).
pub(crate) const DIFFSTAT_INSERT_STYLE: Style = Style::fg(TerminalColor::Green);

/// Sapling `diffstat.deleted` (`red`).
pub(crate) const DIFFSTAT_DELETE_STYLE: Style = Style::fg(TerminalColor::Red);

// Smartlog PR status styles follow Sapling's `ssl.*` scheme.

/// Sapling `ssl.committed` (`cyan`).
pub(crate) const SSL_COMMITTED_STYLE: Style = Style::fg(TerminalColor::Cyan);

/// Sapling `ssl.landenqueued` (`brightcyan`).
pub(crate) const SSL_LAND_ENQUEUED_STYLE: Style = Style::fg(TerminalColor::BrightCyan);

/// Sapling `ssl.landing` (`green`).
pub(crate) const SSL_LANDING_STYLE: Style = Style::fg(TerminalColor::Green);

/// Sapling `ssl.landfailed` (`red`).
pub(crate) const SSL_LAND_FAILED_STYLE: Style = Style::fg(TerminalColor::Red);

/// Sapling `ssl.accepted` (`brightgreen bold`).
pub(crate) const SSL_ACCEPTED_STYLE: Style = Style::fg_bold(TerminalColor::BrightGreen);

/// Sapling `ssl.revision` (`#f21395 bold`).
pub(crate) const SSL_REVISION_STYLE: Style = Style::fg_bold(TerminalColor::Rgb(242, 19, 149));

/// Sapling `ssl.review` (`#f7923b bold`).
pub(crate) const SSL_REVIEW_STYLE: Style = Style::fg_bold(TerminalColor::Rgb(247, 146, 59));

/// Sapling `ssl.unpublished` (`#8d949e`).
pub(crate) const SSL_UNPUBLISHED_STYLE: Style = Style::fg(TerminalColor::Rgb(141, 148, 158));

/// Sapling `ssl.signal_okay` (`green`).
pub(crate) const SSL_SIGNAL_OKAY_STYLE: Style = Style::fg(TerminalColor::Green);

/// Sapling `ssl.signal_in_progress` (`cyan`).
pub(crate) const SSL_SIGNAL_IN_PROGRESS_STYLE: Style = Style::fg(TerminalColor::Cyan);

/// Sapling `ssl.signal_failed` (`red`).
pub(crate) const SSL_SIGNAL_FAILED_STYLE: Style = Style::fg(TerminalColor::Red);

/// Background for a selected row and the status bar: grey on a light
/// terminal, dark grey on a dark one (256-color 7 and 8).
pub(crate) fn row_highlight(terminal_bg: TerminalBg) -> TerminalColor {
    match terminal_bg {
        TerminalBg::Light => TerminalColor::Ansi256(7),
        TerminalBg::Dark => TerminalColor::Ansi256(8),
    }
}

/// Neovim Search / CurSearch: two yellow shades. The current hit uses the
/// shade that contrasts with the terminal background.
pub(crate) fn search_highlight(base: Style, terminal_bg: TerminalBg, current: bool) -> Style {
    // Light yellow background when it contrasts with the terminal:
    // current on dark, or a non-current match on light.
    let light_yellow_bg = match (terminal_bg, current) {
        (TerminalBg::Dark, true) | (TerminalBg::Light, false) => true,
        (TerminalBg::Dark, false) | (TerminalBg::Light, true) => false,
    };
    let mut style = base;
    if light_yellow_bg {
        style.fg = Some(NVIM_DARK_GREY1);
        style.bg = Some(NVIM_LIGHT_YELLOW);
    } else {
        style.fg = Some(NVIM_LIGHT_GREY1);
        style.bg = Some(NVIM_DARK_YELLOW);
    }
    style.reverse = false;
    style
}

#[cfg(test)]
mod tests {
    use crate::terminal::bg::TerminalBg;
    use crate::terminal::color::TerminalColor;
    use crate::terminal::style::Style;
    use crate::theme::NVIM_DARK_YELLOW;
    use crate::theme::NVIM_LIGHT_YELLOW;
    use crate::theme::row_highlight;
    use crate::theme::search_highlight;

    #[test]
    fn test_row_highlight_follows_terminal_bg() {
        assert_eq!(TerminalColor::Ansi256(7), row_highlight(TerminalBg::Light));
        assert_eq!(TerminalColor::Ansi256(8), row_highlight(TerminalBg::Dark));
    }

    #[test]
    fn test_search_highlight_is_two_yellow_shades() {
        let plain = Style::default();
        let dark_other = search_highlight(plain, TerminalBg::Dark, false);
        let dark_current = search_highlight(plain, TerminalBg::Dark, true);
        assert_eq!(Some(NVIM_DARK_YELLOW), dark_other.bg);
        assert_eq!(Some(NVIM_LIGHT_YELLOW), dark_current.bg);
        let light_other = search_highlight(plain, TerminalBg::Light, false);
        let light_current = search_highlight(plain, TerminalBg::Light, true);
        assert_eq!(Some(NVIM_LIGHT_YELLOW), light_other.bg);
        assert_eq!(Some(NVIM_DARK_YELLOW), light_current.bg);
    }
}
