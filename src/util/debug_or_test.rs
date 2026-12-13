/// True in debug builds and in test builds (including `cargo test --release`).
pub(crate) const DEBUG_OR_TEST: bool = cfg!(debug_assertions) || cfg!(test);

/// Like `debug_assert!` but active in debug and test builds (`DEBUG_OR_TEST`).
#[allow(unused_macros)]
macro_rules! test_assert {
    ($($tt:tt)*) => {
        if $crate::util::debug_or_test::DEBUG_OR_TEST {
            assert!($($tt)*);
        }
    };
}

#[allow(unused_imports)]
pub(crate) use test_assert;
