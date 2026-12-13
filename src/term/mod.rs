//! Generic terminal library: ANSI/SGR parsing, styled text, width calculation,
//! terminal size, background detection, raw-mode guard, and key reading.
//! App-specific styles, themes, and UI behavior live outside `term`.

pub(crate) mod alt_screen;
pub(crate) mod bg;
pub(crate) mod bracketed_paste;
pub(crate) mod color;
pub(crate) mod esc;
pub(crate) mod fullscreen;
pub(crate) mod guard;
pub(crate) mod height;
pub(crate) mod key_reader;
pub(crate) mod line;
pub(crate) mod panic;
pub(crate) mod parse;
pub(crate) mod size;
pub(crate) mod span;
pub(crate) mod style;
pub(crate) mod suspend;
pub(crate) mod terminal_str;
#[cfg(test)]
pub(crate) mod test_vt;
pub(crate) mod width;
pub(crate) mod width_len;
