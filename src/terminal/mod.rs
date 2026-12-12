//! Generic terminal library: ANSI/SGR parsing, styled text, width calculation,
//! terminal size, background detection, raw-mode guard, and key reading.
//! App-specific styles, themes, and UI behavior live outside `terminal`.

pub(crate) mod bg;
pub(crate) mod color;
pub(crate) mod esc;
pub(crate) mod guard;
pub(crate) mod height;
pub(crate) mod key_reader;
pub(crate) mod line;
pub(crate) mod parse;
pub(crate) mod size;
pub(crate) mod span;
pub(crate) mod style;
mod terminal_char;
pub(crate) mod terminal_str;
pub(crate) mod width;
