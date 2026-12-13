// Adapt from from https://github.com/google/crubit/blob/main/common/arc_anyhow.rs.

use std::error::Error;
use std::fmt;
use std::fmt::Debug;
use std::fmt::Display;
use std::fmt::Formatter;
use std::iter::ExactSizeIterator;
use std::ops::Deref;
use std::sync::Arc;

use crate::arc_error::format_stack::format_error_like_anyhow;

#[derive(Clone)]
pub(crate) struct ArcError(Arc<anyhow::Error>);

const _: () = assert!(size_of::<usize>() == size_of::<ArcError>());

/// Iterator of a chain of source errors contained by an [`ArcError`].
///
/// This type is the iterator returned by [`ArcError::chain`].
#[derive(Clone)]
pub(crate) struct Chain<'a>(anyhow::Chain<'a>);

impl<'a> Iterator for Chain<'a> {
    type Item = &'a (dyn Error + 'static);

    fn next(&mut self) -> Option<Self::Item> {
        let x = self.0.next()?;
        if let Some(x) = x.downcast_ref::<StdError>() {
            Some(x.0.0.deref().deref())
        } else {
            Some(x)
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl<'a> ExactSizeIterator for Chain<'a> {
    fn len(&self) -> usize {
        self.0.len()
    }
}

impl ArcError {
    #[cold]
    pub(crate) fn msg<M>(message: M) -> Self
    where
        M: Display + Debug + Send + Sync + 'static,
    {
        Self::from(anyhow::Error::msg(message))
    }

    #[cold]
    #[cfg_attr(not(test), expect(dead_code))]
    pub(crate) fn to_anyhow(&self) -> anyhow::Error {
        self.clone().into_anyhow()
    }

    #[cold]
    pub(crate) fn into_anyhow(self) -> anyhow::Error {
        anyhow::Error::from(StdError(self))
    }

    pub(crate) fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.0.source()
    }

    #[cold]
    #[cfg_attr(not(test), expect(dead_code))]
    pub(crate) fn context(&self, message: impl Display + Send + Sync + 'static) -> Self {
        ArcError::from(self.to_anyhow().context(message))
    }

    /// An iterator of the chain of source errors contained by this error.
    #[cold]
    pub(crate) fn chain(&self) -> Chain<'_> {
        Chain(self.0.chain())
    }

    fn into_boxed_dyn_error(self) -> Box<dyn Error + Send + Sync + 'static> {
        self.into_anyhow().into_boxed_dyn_error()
    }

    #[cold]
    #[expect(dead_code)]
    pub(crate) fn from_anyhow(e: anyhow::Error) -> Self {
        ArcError::from(e)
    }

    #[cfg_attr(not(test), expect(dead_code))]
    pub(crate) fn downcast_ref<E>(&self) -> Option<&E>
    where
        E: Display + Debug + Send + Sync + 'static,
    {
        self.0.downcast_ref::<E>()
    }
}

impl<T> From<T> for ArcError
where
    T: Into<anyhow::Error>,
{
    #[cold]
    fn from(value: T) -> Self {
        ArcError(Arc::new(value.into()))
    }
}

impl Debug for ArcError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        if f.alternate() {
            fmt::Debug::fmt(&self.0, f)
        } else {
            f.write_str(&format_error_like_anyhow(self.chain()))
        }
    }
}

impl Display for ArcError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl From<ArcError> for Box<dyn Error + Send + Sync + 'static> {
    #[cold]
    fn from(error: ArcError) -> Self {
        error.into_boxed_dyn_error()
    }
}

impl From<ArcError> for Box<dyn Error + Send + 'static> {
    #[cold]
    fn from(error: ArcError) -> Self {
        error.into_boxed_dyn_error()
    }
}

#[derive(Clone)]
struct StdError(ArcError);

impl Error for StdError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.0.source()
    }
}

impl Display for StdError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl Debug for StdError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, f)
    }
}

impl Deref for ArcError {
    type Target = dyn Error + Sync + Send + 'static;

    fn deref(&self) -> &Self::Target {
        self.0.deref().deref()
    }
}

impl AsRef<dyn Error> for ArcError {
    fn as_ref(&self) -> &(dyn Error + 'static) {
        self.deref()
    }
}

impl AsRef<dyn Error + Sync + Send> for ArcError {
    fn as_ref(&self) -> &(dyn Error + Sync + Send + 'static) {
        self.deref()
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::io;

    use anyhow::anyhow;

    use crate::arc_error;
    use crate::arc_error::ArcError;
    use crate::arc_error::anyhow_util::anyhow_trim_stack_backtrace;

    #[test]
    fn test_eyeball() {
        let e = arc_error!("my error");
        let e = e.context("my context");
        let e: anyhow::Error = e.to_anyhow();
        let e = e.context("more context");
        println!("{e:?}");
    }

    #[test]
    fn test_display() {
        let e = anyhow!("aaa");
        let e = e.context("bbb");
        assert_eq!("bbb", format!("{e}"));

        let e = arc_error!("aaa");
        let e = e.context("bbb");
        assert_eq!("bbb", format!("{e}"));
    }

    #[test]
    fn test_like_anyhow() {
        let anyhow = anyhow!("AaA").context("BbB").context("CcC");
        let arc_error = arc_error!("AaA").context("BbB").context("CcC");

        assert_eq!(
            anyhow_trim_stack_backtrace(&format!("{anyhow:?}")),
            format!("{arc_error:?}"),
        );
    }

    #[test]
    fn test_as_ref() {
        let e = ArcError::from(io::Error::other("test"));
        let e: &dyn Error = e.as_ref();
        assert_eq!("test", e.to_string());
    }

    #[test]
    fn test_downcast_ref() {
        let e = io::Error::other("test");
        let e = ArcError::from(e);

        let e = e.downcast_ref::<io::Error>().unwrap();
        assert_eq!("test", e.to_string());
    }

    #[test]
    fn test_chain_returns_underlying_errors() {
        let ioe = io::Error::other("pppp");
        let e = ArcError::from(ioe);
        let e = e.context("aaa");
        let mut chain = e.chain();
        assert_eq!("aaa", chain.next().unwrap().to_string());
        let ioe = chain.next().unwrap();
        assert!(chain.next().is_none());

        assert_eq!("pppp", ioe.to_string());
        assert!(ioe.is::<io::Error>());
    }
}
