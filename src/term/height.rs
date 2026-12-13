use std::convert::TryFrom;
use std::num::TryFromIntError;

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
pub(crate) struct Height(pub u32);

impl Height {
    #[expect(dead_code)]
    pub(crate) fn checked_add(self, other: u32) -> Option<Height> {
        self.0.checked_add(other).map(Height)
    }

    #[expect(dead_code)]
    pub(crate) fn checked_sub(self, other: u32) -> Option<Height> {
        self.0.checked_sub(other).map(Height)
    }

    #[expect(dead_code)]
    pub(crate) fn saturating_sub(self, other: Height) -> Height {
        Height(self.0.saturating_sub(other.0))
    }
}

impl TryFrom<usize> for Height {
    type Error = TryFromIntError;

    fn try_from(h: usize) -> Result<Height, TryFromIntError> {
        u32::try_from(h).map(Height)
    }
}
