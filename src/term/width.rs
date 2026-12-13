use std::convert::TryFrom;
use std::num::TryFromIntError;

use unicode_width::UnicodeWidthChar;
use unicode_width::UnicodeWidthStr;

use crate::util::num::usize_ext::UsizeExt;

/// Terminal columns. Not a byte or character count; a wide glyph counts as two.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    derive_more::Display,
    derive_more::Add,
    derive_more::Sub,
    derive_more::AddAssign,
    derive_more::SubAssign,
    derive_more::Sum,
)]
pub(crate) struct Width(pub u32);

impl Width {
    /// Display columns of `s`.
    ///
    /// Non-CJK `unicode_width` rules: East Asian Ambiguous characters
    /// (for example an em dash) are one column. `width_cjk` would
    /// count those as two.
    pub(crate) fn of_str(s: &str) -> Width {
        Width(UnicodeWidthStr::width(s).sat_to_u32())
    }

    pub(crate) fn of_char(c: char) -> Width {
        Width(UnicodeWidthChar::width(c).unwrap_or(0).sat_to_u32())
    }

    #[cfg_attr(not(test), expect(dead_code))]
    pub(crate) fn checked_sub(self, other: Width) -> Option<Width> {
        self.0.checked_sub(other.0).map(Width)
    }

    #[expect(dead_code)]
    pub(crate) fn saturating_sub(self, other: Width) -> Width {
        Width(self.0.saturating_sub(other.0))
    }
}

impl TryFrom<usize> for Width {
    type Error = TryFromIntError;

    fn try_from(w: usize) -> Result<Width, TryFromIntError> {
        u32::try_from(w).map(Width)
    }
}

impl PartialEq<u32> for Width {
    fn eq(&self, other: &u32) -> bool {
        self.0 == *other
    }
}

#[cfg(test)]
mod tests {
    use crate::term::width::Width;

    #[test]
    fn test_width_of_str_and_char() {
        assert_eq!(Width(0), Width::of_str(""));
        assert_eq!(Width(5), Width::of_str("hello"));
        assert_eq!(Width(2), Width::of_str("日"));
        assert_eq!(Width(1), Width::of_str("a\u{0308}"));
        assert_eq!(Width(1), Width::of_str("—"));
        assert_eq!(Width(1), Width::of_char('a'));
        assert_eq!(Width(2), Width::of_char('日'));
        assert_eq!(Width(0), Width::of_char('\u{0308}'));
        assert_eq!(Width(1), Width::of_char('—'));
    }
}
