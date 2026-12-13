pub(crate) trait UsizeExt: Sized {
    fn this(this: Self) -> usize;

    /// `u32::MAX` when `self` does not fit in `u32`.
    fn sat_to_u32(self) -> u32 {
        let this = UsizeExt::this(self);
        u32::try_from(this).unwrap_or(u32::MAX)
    }
}

impl UsizeExt for usize {
    fn this(this: Self) -> usize {
        this
    }
}
