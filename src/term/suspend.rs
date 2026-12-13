use std::io;
use std::io::Write;

use crossterm::cursor::Show;
use crossterm::event::DisableBracketedPaste;
use crossterm::event::DisableFocusChange;
use crossterm::event::DisableMouseCapture;
use crossterm::queue;
use crossterm::terminal::disable_raw_mode;
use crossterm::terminal::enable_raw_mode;

/// ANSI reset so a child sees a normal terminal, not the TUI's modes.
///
/// Does not change termios and does not leave DEC 1049: a second
/// `?1049l` restores the cursor saved at alt-screen enter. The caller
/// leaves the alternate screen first, then parks any live frame, then
/// calls this. Does not home the cursor (`CSI r` would).
pub(crate) fn write_sane_terminal(w: &mut impl Write) -> io::Result<()> {
    // SGR reset.
    w.write_all(b"\x1b[0m")?;
    queue!(
        w,
        Show,
        DisableBracketedPaste,
        DisableMouseCapture,
        DisableFocusChange,
    )?;
    // DECRST application cursor keys, DECPNM (normal keypad),
    // DECSCUSR default cursor, X10 mouse off.
    // Do not send DECRST origin mode (`?6l`): vt100 (and some
    // terminals) home the cursor, which would overwrite the line above.
    w.write_all(b"\x1b[?1l\x1b>\x1b[0 q\x1b[?9l")?;
    w.flush()
}

/// Leave raw mode so a child can use the terminal as a normal tty.
/// ANSI modes are cleared by [`write_sane_terminal`] on the TUI writer
/// before this runs. Pair with [`resume_terminal`].
pub(crate) fn suspend_terminal() {
    let _ = disable_raw_mode();
}

/// Restore raw mode after [`suspend_terminal`].
pub(crate) fn resume_terminal() -> io::Result<()> {
    enable_raw_mode()
}

#[cfg(test)]
mod tests {
    use crate::term::suspend::write_sane_terminal;
    use crate::term::test_vt::new_parser;

    /// The TUI (or a previous program) may have left private modes and
    /// SGR set. The sane-terminal sequence must clear the ones vt100
    /// tracks.
    #[test]
    fn test_write_sane_terminal_clears_tui_modes() {
        let mut parser = new_parser(24, 80, 0);
        // Hide cursor, bracketed paste, app cursor, app keypad, mouse,
        // bold red-on-green inverse, steady underline cursor.
        parser.process(b"\x1b[?25l\x1b[?2004h\x1b[?1h\x1b=\x1b[?1000h\x1b[1;31;42m\x1b[7m\x1b[4 q");
        let screen = parser.screen();
        assert!(screen.hide_cursor());
        assert!(screen.bracketed_paste());
        assert!(screen.application_cursor());
        assert!(screen.application_keypad());
        assert_eq!(
            vt100::MouseProtocolMode::PressRelease,
            screen.mouse_protocol_mode(),
        );
        assert!(screen.bold());
        assert!(screen.inverse());

        let mut buf = Vec::new();
        write_sane_terminal(&mut buf).unwrap();
        parser.process(&buf);

        let screen = parser.screen();
        assert!(!screen.hide_cursor());
        assert!(!screen.bracketed_paste());
        assert!(!screen.application_cursor());
        assert!(!screen.application_keypad());
        assert_eq!(vt100::MouseProtocolMode::None, screen.mouse_protocol_mode());
        assert_eq!(vt100::Color::Default, screen.fgcolor());
        assert_eq!(vt100::Color::Default, screen.bgcolor());
        assert!(!screen.bold());
        assert!(!screen.inverse());
        assert!(!screen.underline());
        assert_eq!(vt100::CursorStyle::Default, screen.cursor_style());
    }

    /// The reset must not home the cursor. `?6l` does that in vt100 and
    /// would make the child overwrite the line above.
    #[test]
    fn test_write_sane_terminal_does_not_move_cursor() {
        let mut parser = new_parser(24, 80, 0);
        parser.process(b"ab\r\nc");
        assert_eq!((1, 1), parser.screen().cursor_position());
        let mut buf = Vec::new();
        write_sane_terminal(&mut buf).unwrap();
        parser.process(&buf);
        assert_eq!((1, 1), parser.screen().cursor_position());
        assert_eq!("ab\nc", parser.screen().contents());
    }
}
