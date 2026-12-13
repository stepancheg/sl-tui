use std::panic;

use crossterm::terminal::disable_raw_mode;

use crate::term::alt_screen::leave_alternate_screen_if_active;
use crate::term::bracketed_paste::disable_bracketed_paste;

/// Install a panic hook that leaves the alternate screen, runs
/// `extra_cleanup`, disables bracketed paste, and disables raw mode
/// before invoking the previous panic hook.
pub(crate) fn set_crossterm_panic_handler_with(extra_cleanup: impl Fn() + Send + Sync + 'static) {
    let original = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        // `panic = "abort"` skips Drop, so the guard cannot leave 1049.
        leave_alternate_screen_if_active();
        extra_cleanup();
        disable_bracketed_paste();
        let _ = disable_raw_mode();
        original(info);
    }));
}

pub(crate) fn set_crossterm_panic_handler() {
    set_crossterm_panic_handler_with(|| {});
}
