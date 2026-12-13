use core::fmt;
use std::error::Error;
use std::fmt::Write;

pub(crate) fn format_error_like_anyhow<'a>(
    chain: impl IntoIterator<Item = &'a (dyn Error + 'static)>,
) -> String {
    let mut chain = chain.into_iter();

    let Some(first) = chain.next() else {
        return "<empty-error-stack>".to_owned();
    };

    let mut s = String::new();
    if let Err(_) = write!(s, "{first}") {
        s.push_str("<error-writing-error>");
    }
    s.truncate(s.trim_ascii_end().len());

    for (i, cause) in chain.enumerate() {
        if i == 0 {
            s.push_str("\n\nCaused by:\n");
        } else {
            s.push('\n');
        }
        let mut f = Indented {
            inner: &mut s,
            number: if i > 0 || cause.source().is_some() {
                Some(i)
            } else {
                None
            },
            started: false,
        };
        if let Err(_) = write!(f, "{cause}") {
            s.push_str("<error-writing-cause>");
            break;
        }
        s.truncate(s.trim_ascii_end().len());
    }

    s
}

// Copy-paste from anyhow.
struct Indented<'a, D> {
    inner: &'a mut D,
    number: Option<usize>,
    started: bool,
}

impl<T> Write for Indented<'_, T>
where
    T: Write,
{
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for (i, line) in s.split('\n').enumerate() {
            if !self.started {
                self.started = true;
                match self.number {
                    Some(number) => write!(self.inner, "{number: >5}: ")?,
                    None => self.inner.write_str("    ")?,
                }
            } else if i > 0 {
                self.inner.write_char('\n')?;
                if self.number.is_some() {
                    self.inner.write_str("       ")?;
                } else {
                    self.inner.write_str("    ")?;
                }
            }

            self.inner.write_str(line)?;
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use anyhow::anyhow;

    use crate::arc_error::anyhow_util::anyhow_trim_stack_backtrace;
    use crate::arc_error::format_stack::format_error_like_anyhow;

    #[test]
    fn test_no_cause() {
        let e = anyhow!("EeE");
        assert_eq!(
            anyhow_trim_stack_backtrace(&format!("{e:?}")),
            format_error_like_anyhow(e.chain())
        );
    }

    #[test]
    fn test_two_causes() {
        let e = anyhow!("EeE").context("CcC");
        assert_eq!(
            anyhow_trim_stack_backtrace(&format!("{e:?}")),
            format_error_like_anyhow(e.chain())
        );
    }

    #[test]
    fn test_three_causes() {
        let e = anyhow!("EeE").context("CcC").context("AaA");
        assert_eq!(
            anyhow_trim_stack_backtrace(&format!("{e:?}")),
            format_error_like_anyhow(e.chain())
        )
    }
}
