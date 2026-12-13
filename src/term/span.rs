use std::io::Write;

use crate::term::style::Style;
use crate::term::terminal_str::string::TerminalString;
use crate::term::width::Width;

pub(crate) const OSC8_OPEN_PREFIX: &[u8] = b"\x1b]8;;";
pub(crate) const OSC8_ST: &[u8] = b"\x1b\\";
pub(crate) const OSC8_CLOSE: &[u8] = b"\x1b]8;;\x1b\\";

/// One run of terminal chars that share a style and hyperlink target.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Span {
    pub(crate) style: Style,
    pub(crate) content: TerminalString,
    /// OSC 8 hyperlink target. `None` means the text is not a link.
    pub(crate) link: Option<String>,
}

impl Span {
    pub(crate) fn width(&self) -> Width {
        self.content.width()
    }

    #[cfg_attr(not(test), expect(dead_code))]
    pub(crate) fn split_at(&self, at: Width) -> (Span, Span) {
        let s = self.content.as_ref();
        let (left, right) = s.split_at(at);
        (
            Span {
                style: self.style,
                content: left.to_owned(),
                link: self.link.clone(),
            },
            Span {
                style: self.style,
                content: right.to_owned(),
                link: self.link.clone(),
            },
        )
    }

    #[expect(dead_code)]
    pub(crate) fn write_to(&self, buffer: &mut (dyn Write + '_)) {
        if let Some(url) = &self.link {
            buffer.write_all(OSC8_OPEN_PREFIX).unwrap();
            buffer.write_all(url.as_bytes()).unwrap();
            buffer.write_all(OSC8_ST).unwrap();
        }
        if self.style != Style::PLAIN {
            buffer
                .write_all(self.style.sgr_sequence().as_bytes())
                .unwrap();
        }
        buffer
            .write_all(self.content.as_ref().as_str().as_bytes())
            .unwrap();
        if self.style != Style::PLAIN {
            buffer.write_all(b"\x1b[0m").unwrap();
        }
        if self.link.is_some() {
            buffer.write_all(OSC8_CLOSE).unwrap();
        }
    }
}
