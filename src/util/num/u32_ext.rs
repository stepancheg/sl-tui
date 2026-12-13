use std::mem::size_of;

#[expect(dead_code)]
pub(crate) trait U32Ext: Sized {
    fn this(this: Self) -> u32;

    fn to_usize(self) -> usize {
        let this = U32Ext::this(self);
        const { assert!(size_of::<usize>() >= size_of::<u32>()) };
        this as usize
    }
}

impl U32Ext for u32 {
    fn this(this: Self) -> u32 {
        this
    }
}
