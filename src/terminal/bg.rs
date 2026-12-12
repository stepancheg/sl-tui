use std::env;

use terminal_colorsaurus::Error;
use terminal_colorsaurus::QueryOptions;
use terminal_colorsaurus::background_color;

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

/// Ask the terminal whether its background is light or dark.
/// Queries only `OSC 11` (background), retries once on parse/unsupported
/// errors (which can happen if stale input was queued on stdin), falls
/// back to `COLORFGBG`, and finally defaults to dark.
pub(crate) fn query_terminal_bg() -> TerminalBg {
    if let Some(bg) = query_osc11_bg() {
        return bg;
    }
    if let Ok(val) = env::var("COLORFGBG") {
        if let Some(bg) = terminal_bg_from_colorfgbg(&val) {
            return bg;
        }
    }
    TerminalBg::Dark
}

fn query_osc11_bg() -> Option<TerminalBg> {
    let first = background_color(QueryOptions::default());
    let color = match first {
        Ok(color) => color,
        Err(Error::Parse(_) | Error::UnsupportedTerminal(_)) => {
            background_color(QueryOptions::default()).ok()?
        }
        Err(_) => return None,
    };
    if color.perceived_lightness() > 0.5 {
        Some(TerminalBg::Light)
    } else {
        Some(TerminalBg::Dark)
    }
}

/// Parse the ANSI background index from `COLORFGBG` (e.g. `0;15` or `7;0`).
fn terminal_bg_from_colorfgbg(value: &str) -> Option<TerminalBg> {
    let last = value.rsplit(';').next()?.trim();
    let code: u8 = last.parse().ok()?;
    match code {
        0..=6 | 8 => Some(TerminalBg::Dark),
        7 | 9..=15 => Some(TerminalBg::Light),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use crate::terminal::bg::TerminalBg;
    use crate::terminal::bg::terminal_bg_from_colorfgbg;

    #[test]
    fn test_colorfgbg_parsing() {
        assert_eq!(Some(TerminalBg::Light), terminal_bg_from_colorfgbg("0;15"));
        assert_eq!(Some(TerminalBg::Light), terminal_bg_from_colorfgbg("0;7"));
        assert_eq!(
            Some(TerminalBg::Light),
            terminal_bg_from_colorfgbg("0;default;15")
        );
        assert_eq!(Some(TerminalBg::Dark), terminal_bg_from_colorfgbg("15;0"));
        assert_eq!(Some(TerminalBg::Dark), terminal_bg_from_colorfgbg("7;8"));
        assert_eq!(None, terminal_bg_from_colorfgbg(""));
        assert_eq!(None, terminal_bg_from_colorfgbg("default"));
    }
}
