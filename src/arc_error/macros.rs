use std::fmt::Arguments;
use std::panic::Location;

use crate::arc_error::ArcError;

#[doc(hidden)]
#[cold]
pub(crate) fn arc_error_impl(message: Arguments<'_>) -> ArcError {
    ArcError::msg(message.to_string())
}

#[doc(hidden)]
#[cold]
#[track_caller]
#[expect(dead_code)]
pub(crate) fn assert_failed_with_message(cond: &'static str, message: Arguments<'_>) -> ArcError {
    let file = Location::caller().file();
    let line = Location::caller().line();
    ArcError::msg(format!(
        "assertion failed at {file}:{line}: {cond}: {message}"
    ))
}

#[doc(hidden)]
#[cold]
#[track_caller]
#[expect(dead_code)]
pub(crate) fn assert_failed_no_message(cond: &'static str) -> ArcError {
    let file = Location::caller().file();
    let line = Location::caller().line();
    ArcError::msg(format!("assertion failed at {file}:{line}: {cond}"))
}

#[doc(hidden)]
#[cold]
#[track_caller]
#[cfg_attr(not(test), expect(dead_code))]
pub(crate) fn assert_eq_failed_no_message(
    left: &dyn std::fmt::Debug,
    right: &dyn std::fmt::Debug,
) -> ArcError {
    let file = Location::caller().file();
    let line = Location::caller().line();
    ArcError::msg(format!(
        "assertion eq failed at {file}:{line}:\n  left: `{left:?}`,\n right: `{right:?}`"
    ))
}

#[doc(hidden)]
#[cold]
#[track_caller]
#[cfg_attr(not(test), expect(dead_code))]
pub(crate) fn assert_eq_failed_with_message(
    left: &dyn std::fmt::Debug,
    right: &dyn std::fmt::Debug,
    message: Arguments<'_>,
) -> ArcError {
    let file = Location::caller().file();
    let line = Location::caller().line();
    ArcError::msg(format!(
        "assertion failed at {file}:{line}: {message}\n  left: `{left:?}`,\n right: `{right:?}`"
    ))
}

#[macro_export]
macro_rules! arc_error {
    ($message:literal $($args:tt)*) => {
        $crate::arc_error::macros::arc_error_impl(format_args!($message $($args)*))
    };
}

#[macro_export]
macro_rules! arc_error_assert {
    ($cond:expr $(,)?) => {
        if !$cond {
            return std::result::Result::Err($crate::arc_error::macros::assert_failed_no_message(
                stringify!($cond),
            ));
        }
    };
    ($cond:expr, $message:literal $($args:tt)*) => {
        if !$cond {
            return std::result::Result::Err($crate::arc_error::macros::assert_failed_with_message(
                stringify!($cond),
                format_args!($message $($args)*),
            ));
        }
    };
}

#[macro_export]
macro_rules! arc_error_assert_eq {
    ($left:expr, $right:expr $(,)?) => {{
        let (left, right) = (&$left, &$right);
        if left != right {
            return std::result::Result::Err($crate::arc_error::macros::assert_eq_failed_no_message(&left, &right));
        }
    }};
    ($left:expr, $right:expr, $message:literal $($args:tt)*) => {{
        let (left, right) = (&$left, &$right);
        if left != right {
            return std::result::Result::Err($crate::arc_error::macros::assert_eq_failed_with_message(
                left,
                right,
                format_args!($message $($args)*),
            ));
        }
    }};
}

#[cfg(test)]
mod tests {
    use crate::arc_error::ArcResult;

    #[test]
    fn test_assert_eq() -> ArcResult<()> {
        let s = String::new();
        arc_error_assert_eq!(s, s);
        arc_error_assert_eq!(s, s,);
        arc_error_assert_eq!(s, s, "hello");
        Ok(())
    }
}
