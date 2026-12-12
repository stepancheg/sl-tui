use std::io;

use crate::terminal::height::Height;
use crate::terminal::width::Width;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Size {
    pub(crate) width: Width,
    pub(crate) height: Height,
}

pub(crate) fn terminal_size() -> io::Result<Size> {
    let (cols, rows) = crossterm::terminal::size()?;
    Ok(Size {
        width: Width(u32::from(cols)),
        height: Height(u32::from(rows)),
    })
}
