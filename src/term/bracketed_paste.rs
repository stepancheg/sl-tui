use std::io;
use std::io::Write;

use crossterm::event::DisableBracketedPaste;
use crossterm::event::EnableBracketedPaste;
use crossterm::execute;

/// Ask the terminal to wrap pastes in bracketed-paste markers so newlines
/// arrive as one `Event::Paste` rather than as Enter keypresses.
#[expect(dead_code)]
pub(crate) fn enable_bracketed_paste() -> io::Result<()> {
    enable_bracketed_paste_to(&mut io::stderr())
}

pub(crate) fn enable_bracketed_paste_to(w: &mut impl Write) -> io::Result<()> {
    execute!(w, EnableBracketedPaste)?;
    Ok(())
}

/// Stop bracketed paste. Safe to call when it was never enabled.
pub(crate) fn disable_bracketed_paste() {
    disable_bracketed_paste_to(&mut io::stderr());
}

pub(crate) fn disable_bracketed_paste_to(w: &mut impl Write) {
    let _ = execute!(w, DisableBracketedPaste);
    let _ = w.flush();
}
