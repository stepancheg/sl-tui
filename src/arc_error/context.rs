use std::convert::Infallible;
use std::fmt::Display;

use crate::arc_error::ArcError;
use crate::arc_error::ArcResult;

#[expect(dead_code)]
pub(crate) trait ArcErrorContext<T, E>: Sized {
    fn context<C>(self, context: C) -> ArcResult<T>
    where
        C: Display + Send + Sync + 'static,
    {
        self.with_context(|| context)
    }

    fn with_context<C, F>(self, f: F) -> ArcResult<T>
    where
        C: Display + Send + Sync + 'static,
        F: FnOnce() -> C;
}

impl<T, E: Into<ArcError>> ArcErrorContext<T, E> for Result<T, E> {
    fn with_context<C, F>(self, context: F) -> ArcResult<T>
    where
        C: Display + Send + Sync + 'static,
        F: FnOnce() -> C,
    {
        match self {
            Ok(r) => Ok(r),
            Err(e) => Err(e.into().context(context())),
        }
    }
}

impl<T> ArcErrorContext<T, Infallible> for Option<T> {
    fn with_context<C, F>(self, context: F) -> ArcResult<T>
    where
        C: Display + Send + Sync + 'static,
        F: FnOnce() -> C,
    {
        match self {
            None => Err(crate::arc_error!("{context}", context = context())),
            Some(r) => Ok(r),
        }
    }
}
