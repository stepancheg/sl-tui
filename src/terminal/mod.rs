//! Generic terminal code only. App-specific styles and behavior live elsewhere.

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
