use crate::arc_error::error::ArcError;

pub(crate) type ArcResult<T> = Result<T, ArcError>;
