use crossterm::style::Color;
use terminal_colorsaurus::QueryOptions;
use terminal_colorsaurus::ThemeMode;
use terminal_colorsaurus::theme_mode;

use crate::terminal::color::TerminalColor;

/// Terminal background, from a color query.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TerminalBg {
    /// Dark background, or the query failed.
    Dark,
    /// Light background.
    Light,
}

impl Default for TerminalBg {
    fn default() -> TerminalBg {
        TerminalBg::Dark
    }
}

impl TerminalBg {
    /// Background for the status bar: light grey on white, dark grey on black.
    fn highlight_color(self) -> Color {
        match self {
            TerminalBg::Light => Color::Grey,
            TerminalBg::Dark => Color::DarkGrey,
        }
    }

    /// Background for a selected row and the status bar, matching
    /// grog's menu highlight: grey on a light terminal, dark grey on
    /// a dark one (256-color 7 and 8).
    pub(crate) fn row_highlight(self) -> TerminalColor {
        match self.highlight_color() {
            Color::Grey => TerminalColor::Ansi256(7),
            Color::DarkGrey => TerminalColor::Ansi256(8),
            _ => TerminalColor::Ansi256(8),
        }
    }
}

/// Ask the terminal whether its background is light or dark.
/// Failure counts as dark.
pub(crate) fn query_terminal_bg() -> TerminalBg {
    match theme_mode(QueryOptions::default()) {
        Ok(ThemeMode::Light) => TerminalBg::Light,
        Ok(ThemeMode::Dark) | Err(_) => TerminalBg::Dark,
    }
}

#[cfg(test)]
mod tests {
    use crossterm::style::Color;

    use crate::terminal_bg::TerminalBg;

    #[test]
    fn test_highlight_color_follows_terminal_bg() {
        assert_eq!(Color::Grey, TerminalBg::Light.highlight_color());
        assert_eq!(Color::DarkGrey, TerminalBg::Dark.highlight_color());
    }

    #[test]
    fn test_row_highlight_follows_terminal_bg() {
        assert_eq!(
            crate::terminal::color::TerminalColor::Ansi256(7),
            TerminalBg::Light.row_highlight()
        );
        assert_eq!(
            crate::terminal::color::TerminalColor::Ansi256(8),
            TerminalBg::Dark.row_highlight()
        );
    }
}
