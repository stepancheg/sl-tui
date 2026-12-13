use std::ops::Deref;

use compact_str::CompactString;
use unicode_segmentation::UnicodeSegmentation;

use crate::arc_error;
use crate::arc_error::ArcResult;
use crate::term::terminal_str::char_ref::TerminalCharRef;
use crate::term::width::Width;

/// One owned grapheme safe to print. No control characters, and display width is 1 or 2.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct TerminalChar(CompactString);

impl TerminalChar {
    pub(crate) fn unchecked_new(s: &str) -> TerminalChar {
        TerminalChar(CompactString::from(s))
    }

    pub(crate) fn new(s: &str) -> ArcResult<TerminalChar> {
        if s.chars().any(|c| c.is_control()) {
            return Err(arc_error!("invalid char: {s:?}"));
        }
        let mut graphemes = s.graphemes(true);
        if graphemes.next().is_none() || graphemes.next().is_some() {
            return Err(arc_error!("not exactly one grapheme"));
        }
        let w = Width::of_str(s);
        if w != Width(1) && w != Width(2) {
            return Err(arc_error!("width != 1 and != 2: {s:?}"));
        }
        Ok(TerminalChar::unchecked_new(s))
    }

    pub(crate) fn as_ref(&self) -> &TerminalCharRef {
        TerminalCharRef::unchecked_new(self.0.as_str())
    }

    #[expect(dead_code)]
    pub(crate) fn into_inner(self) -> CompactString {
        self.0
    }
}

impl Deref for TerminalChar {
    type Target = TerminalCharRef;

    fn deref(&self) -> &TerminalCharRef {
        self.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use crate::term::terminal_str::char::TerminalChar;
    use crate::term::width::Width;

    #[test]
    fn test_correct_single_ascii() {
        let c = TerminalChar::new("a").unwrap();
        assert_eq!(Width(1), c.width());
    }

    #[test]
    fn test_correct_double_width() {
        let c = TerminalChar::new("中").unwrap();
        assert_eq!(Width(2), c.width());
    }

    #[test]
    fn test_correct_combining_grapheme() {
        let c = TerminalChar::new("a\u{0308}").unwrap();
        assert_eq!(Width(1), c.width());
    }

    #[test]
    fn test_incorrect_empty() {
        assert!(TerminalChar::new("").is_err());
    }

    #[test]
    fn test_incorrect_multiple_graphemes() {
        assert!(TerminalChar::new("ab").is_err());
    }

    #[test]
    fn test_incorrect_control_char() {
        assert!(TerminalChar::new("\n").is_err());
        assert!(TerminalChar::new("\t").is_err());
    }

    #[test]
    fn test_incorrect_zero_width() {
        assert!(TerminalChar::new("\u{200B}").is_err());
    }

    #[test]
    fn test_all_control_chars_rejected() {
        for c in (0u32..=0x10_FFFF).filter_map(char::from_u32) {
            if c.is_control() {
                assert!(TerminalChar::new(&c.to_string()).is_err());
            }
        }
    }
}
