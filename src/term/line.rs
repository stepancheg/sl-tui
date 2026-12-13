use std::fmt::Display;
use std::io::Write;
use std::iter;
use std::vec;

use crate::term::span::Span;
use crate::term::style::Style;
use crate::term::terminal_str::char::TerminalChar;
use crate::term::terminal_str::char_ref::TerminalCharRef;
use crate::term::terminal_str::string::TerminalString;
use crate::term::width::Width;

/// One logical row of styled spans. Not yet wrapped to the terminal width.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Line {
    pub(crate) spans: Vec<Span>,
}

impl Line {
    pub(crate) fn new() -> Line {
        Line { spans: Vec::new() }
    }

    /// One span of `text` in `style`. Controls are replaced with spaces.
    /// An empty `text` is a blank line with no spans.
    pub(crate) fn from_styled(text: &str, style: Style) -> Line {
        let mut line = Line::new();
        line.push_styled(text, style);
        line
    }

    /// One plain span from `s`, replacing control characters with spaces.
    #[cfg_attr(not(test), expect(dead_code))]
    pub(crate) fn sanitize(s: impl Display) -> Line {
        let mut line = Line::new();
        line.push_plain(TerminalString::sanitize(s));
        line
    }

    pub(crate) fn width(&self) -> Width {
        self.spans.iter().map(|span| span.width()).sum()
    }

    pub(crate) fn plain_text(&self) -> String {
        let mut text = String::new();
        for span in &self.spans {
            text.push_str(span.content.as_ref().as_str());
        }
        text
    }

    #[expect(dead_code)]
    pub(crate) fn erase_style(&self) -> TerminalString {
        let mut result = TerminalString::default();
        for span in &self.spans {
            result.push_str(span.content.as_ref());
        }
        result
    }

    #[expect(dead_code)]
    pub(crate) fn chars(&self) -> impl Iterator<Item = &TerminalCharRef> + '_ {
        self.spans.iter().flat_map(|s| s.content.as_ref().chars())
    }

    /// Append a span, ignoring empty spans and coalescing adjacent spans
    /// with equal style and link.
    pub(crate) fn push(&mut self, span: Span) {
        if span.content.is_empty() {
            return;
        }
        if let Some(last) = self.spans.last_mut() {
            if last.style == span.style && last.link == span.link {
                last.content.push_str(span.content.as_ref());
                return;
            }
        }
        self.spans.push(span);
    }

    #[cfg_attr(not(test), expect(dead_code))]
    pub(crate) fn push_plain(&mut self, plain: TerminalString) {
        self.push(Span {
            style: Style::PLAIN,
            content: plain,
            link: None,
        });
    }

    /// Append a span. Empty `text` is ignored.
    pub(crate) fn push_styled(&mut self, text: &str, style: Style) {
        if text.is_empty() {
            return;
        }
        self.push(Span {
            style,
            content: TerminalString::sanitize(text),
            link: None,
        });
    }

    /// Append a span that is an OSC 8 hyperlink to `url`.
    pub(crate) fn push_linked(&mut self, text: &str, style: Style, url: &str) {
        if text.is_empty() {
            return;
        }
        self.push(Span {
            style,
            content: TerminalString::sanitize(text),
            link: Some(String::from(url)),
        });
    }

    #[cfg_attr(not(test), expect(dead_code))]
    pub(crate) fn split_at(&self, at: Width) -> (Line, Line) {
        if at == Width(0) {
            return (Line::default(), self.clone());
        }
        let w = self.width();
        if at >= w {
            return (self.clone(), Line::default());
        }
        let mut cum = Width(0);
        let mut left_spans = Line::default();
        let mut spans = self.spans.iter();
        for span in spans.by_ref() {
            let sw = span.width();
            if cum + sw > at {
                let (left, right) = span.split_at(at - cum);
                left_spans.push(left);
                let right_spans: Line = iter::once(right).chain(spans.cloned()).collect();
                return (left_spans, right_spans);
            }
            cum += sw;
            left_spans.push(span.clone());
        }
        (left_spans, Line::default())
    }

    #[cfg_attr(not(test), expect(dead_code))]
    pub(crate) fn wrap(&self, max_width: Width) -> Vec<Line> {
        if self.width() == Width(0) || max_width == Width(0) {
            let mut result = Vec::new();
            result.push(self.clone());
            return result;
        }
        let mut result = Vec::new();
        let mut remaining = self.clone();
        while remaining.width() > Width(0) {
            let (left, right) = remaining.split_at(max_width);
            result.push(left);
            remaining = right;
        }
        result
    }

    #[expect(dead_code)]
    pub(crate) fn write_to(&self, buffer: &mut dyn Write) {
        for span in &self.spans {
            span.write_to(buffer);
        }
    }

    #[expect(dead_code)]
    pub(crate) fn render(&self) -> String {
        let mut ret = Vec::new();
        self.write_to(&mut ret);
        String::from_utf8(ret).unwrap()
    }

    #[expect(dead_code)]
    fn pop_empty(&mut self) {
        while let Some(span) = self.spans.last() {
            if span.content.is_empty() {
                self.spans.pop();
            } else {
                break;
            }
        }
    }

    #[expect(dead_code)]
    fn pop_char(&mut self) -> Option<TerminalChar> {
        self.pop_empty();
        let last = self.spans.last_mut()?;
        let ret = last.content.pop_char();
        self.pop_empty();
        ret
    }

    #[expect(dead_code)]
    pub(crate) fn truncate(&mut self, len: Width) {
        while self.width() > len {
            self.pop_char();
        }
    }

    #[expect(dead_code)]
    pub(crate) fn rtruncate(&mut self, len: Width) {
        while let Some(need_truncate) = self.width().checked_sub(len) {
            if need_truncate.0 == 0 {
                return;
            }

            let Some(front) = self.spans.first_mut() else {
                return;
            };
            let target_len = front.content.width().saturating_sub(need_truncate);
            front.content.rtruncate(target_len);
            if front.content.is_empty() {
                self.spans.remove(0);
            }
        }
    }
}

impl IntoIterator for Line {
    type Item = Span;
    type IntoIter = vec::IntoIter<Span>;

    fn into_iter(self) -> vec::IntoIter<Span> {
        self.spans.into_iter()
    }
}

impl Extend<Span> for Line {
    fn extend<T: IntoIterator<Item = Span>>(&mut self, iter: T) {
        for span in iter {
            self.push(span);
        }
    }
}

impl FromIterator<Span> for Line {
    fn from_iter<T: IntoIterator<Item = Span>>(iter: T) -> Line {
        let mut line = Line::default();
        line.extend(iter);
        line
    }
}

#[cfg(test)]
mod tests {
    use crate::term::line::Line;
    use crate::term::style::Style;
    use crate::term::width::Width;

    #[test]
    fn test_wrap_empty_line_width_88() {
        let result = Line::default().wrap(Width(88));
        assert_eq!(1, result.len());
    }

    #[test]
    fn test_push_coalesces_equal_style_and_link() {
        let mut line = Line::new();
        line.push_styled("hello", Style::BOLD);
        line.push_styled(" world", Style::BOLD);
        assert_eq!(1, line.spans.len());
        assert_eq!("hello world", line.plain_text());

        line.push_linked("#1", Style::BOLD, "https://example.com/1");
        assert_eq!(2, line.spans.len());
    }
}
