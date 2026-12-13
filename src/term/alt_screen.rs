use std::io;
use std::io::Write;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

use crossterm::cursor::Hide;
use crossterm::cursor::Show;
use crossterm::queue;
use crossterm::terminal::EnterAlternateScreen;
use crossterm::terminal::LeaveAlternateScreen;

/// Process-wide 1049 lease. Panic hook and `Drop` both leave through this.
static ALT_SCREEN_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Owns the alternate-screen lease for one event loop.
pub(crate) struct AltScreenGuard {
    active: bool,
}

impl AltScreenGuard {
    pub(crate) fn new() -> AltScreenGuard {
        AltScreenGuard { active: false }
    }

    /// Enter DEC 1049 and hide the cursor. A second call is a no-op.
    pub(crate) fn enter(&mut self, w: &mut impl Write) -> io::Result<()> {
        if self.active {
            return Ok(());
        }
        enter_with_flag(&ALT_SCREEN_ACTIVE, w)?;
        self.active = true;
        Ok(())
    }

    /// Leave DEC 1049 and show the cursor on `w` if this guard entered.
    ///
    /// The sequence is written to `w` whenever this guard entered, even
    /// if another guard has already cleared the process-wide flag.
    /// e2e tests run in parallel and each has its own screen.
    pub(crate) fn leave(&mut self, w: &mut impl Write) {
        if !self.active {
            return;
        }
        self.active = false;
        let _ = write_leave(w);
        ALT_SCREEN_ACTIVE.store(false, Ordering::SeqCst);
    }
}

impl Drop for AltScreenGuard {
    fn drop(&mut self) {
        // A clean `leave` has already cleared `active`. Drop and the panic
        // hook still restore the process terminal.
        let mut stderr = io::stderr();
        self.leave(&mut stderr);
    }
}

/// Leave if entered. A second call writes nothing.
pub(crate) fn leave_alternate_screen_if_active() {
    leave_with_flag(&ALT_SCREEN_ACTIVE, &mut io::stderr());
}

fn write_enter(w: &mut impl Write) -> io::Result<()> {
    queue!(w, EnterAlternateScreen, Hide)?;
    w.flush()
}

fn write_leave(w: &mut impl Write) -> io::Result<()> {
    queue!(w, LeaveAlternateScreen, Show)?;
    w.flush()
}

/// DECTCEM on. Used when parking the live frame for a shell child.
#[cfg_attr(not(test), expect(dead_code))]
pub(crate) fn show_cursor(w: &mut impl Write) -> io::Result<()> {
    queue!(w, Show)?;
    w.flush()
}

fn enter_with_flag(flag: &AtomicBool, w: &mut impl Write) -> io::Result<()> {
    write_enter(w)?;
    flag.store(true, Ordering::SeqCst);
    Ok(())
}

fn leave_with_flag(flag: &AtomicBool, w: &mut impl Write) {
    if !flag.swap(false, Ordering::SeqCst) {
        return;
    }
    let _ = write_leave(w);
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;
    use std::sync::atomic::Ordering;

    use crate::term::alt_screen::enter_with_flag;
    use crate::term::alt_screen::leave_with_flag;
    use crate::term::alt_screen::show_cursor;
    use crate::term::alt_screen::write_enter;
    use crate::term::alt_screen::write_leave;

    #[test]
    fn test_enter_writes_alternate_screen_then_hide() {
        let mut buf = Vec::new();
        write_enter(&mut buf).unwrap();
        assert_eq!(b"\x1b[?1049h\x1b[?25l".as_slice(), buf.as_slice());
    }

    #[test]
    fn test_leave_writes_main_screen_then_show() {
        let mut buf = Vec::new();
        write_leave(&mut buf).unwrap();
        assert_eq!(b"\x1b[?1049l\x1b[?25h".as_slice(), buf.as_slice());
    }

    #[test]
    fn test_enter_sets_flag_and_leave_clears_it() {
        let flag = AtomicBool::new(false);
        let mut entered = Vec::new();
        enter_with_flag(&flag, &mut entered).unwrap();
        assert!(flag.load(Ordering::SeqCst));
        assert_eq!(b"\x1b[?1049h\x1b[?25l".as_slice(), entered.as_slice());

        let mut left = Vec::new();
        leave_with_flag(&flag, &mut left);
        assert!(!flag.load(Ordering::SeqCst));
        assert_eq!(b"\x1b[?1049l\x1b[?25h".as_slice(), left.as_slice());
    }

    #[test]
    fn test_second_leave_writes_nothing() {
        let flag = AtomicBool::new(true);
        let mut first = Vec::new();
        leave_with_flag(&flag, &mut first);
        assert_eq!(b"\x1b[?1049l\x1b[?25h".as_slice(), first.as_slice());

        let mut second = Vec::new();
        leave_with_flag(&flag, &mut second);
        assert_eq!(b"".as_slice(), second.as_slice());
    }

    #[test]
    fn test_show_cursor_writes_dectcem_on() {
        let mut buf = Vec::new();
        show_cursor(&mut buf).unwrap();
        assert_eq!(b"\x1b[?25h".as_slice(), buf.as_slice());
    }

    #[test]
    fn test_leave_with_flag_clear_writes_nothing() {
        let flag = AtomicBool::new(false);
        let mut buf = Vec::new();
        leave_with_flag(&flag, &mut buf);
        assert_eq!(b"".as_slice(), buf.as_slice());
    }
}
