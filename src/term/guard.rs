use std::io;
use std::io::Write;
use std::process::Command;

use crossterm::event::Event;
use crossterm::event::KeyEventKind;

use crate::term::alt_screen::AltScreenGuard;
use crate::term::bracketed_paste::enable_bracketed_paste_to;
use crate::term::suspend::resume_terminal;
use crate::term::suspend::suspend_terminal;
use crate::term::suspend::write_sane_terminal;

/// Enters raw mode, bracketed paste, and the alternate screen; restores
/// all of them on drop.
pub(crate) struct TerminalGuard {
    alt_screen: AltScreenGuard,
    active: bool,
}

impl TerminalGuard {
    pub(crate) fn enter_alt_mode() -> io::Result<TerminalGuard> {
        let mut guard = TerminalGuard {
            alt_screen: AltScreenGuard::new(),
            active: false,
        };
        guard.enter()?;
        Ok(guard)
    }

    fn enter(&mut self) -> io::Result<()> {
        if self.active {
            return Ok(());
        }
        resume_terminal()?;
        let mut stdout = io::stdout();
        if let Err(err) = self.alt_screen.enter(&mut stdout) {
            suspend_terminal();
            return Err(err);
        }
        if let Err(err) = enable_bracketed_paste_to(&mut stdout) {
            self.alt_screen.leave(&mut stdout);
            suspend_terminal();
            return Err(err);
        }
        self.active = true;
        Ok(())
    }

    fn leave(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        let mut stdout = io::stdout();
        self.alt_screen.leave(&mut stdout);
        let _ = write_sane_terminal(&mut stdout);
        suspend_terminal();
    }

    /// Run an external command on the main terminal screen (leaving the
    /// alternate screen and raw mode). When the command fails, stay on the
    /// main screen until the user presses Enter or another key, then return
    /// to the alternate screen.
    ///
    /// Returns `Ok(true)` when the command exited with status 0, `Ok(false)`
    /// when it failed or could not be spawned.
    pub(crate) fn run_in_main_screen(
        &mut self,
        program: &str,
        args: &[String],
        display: &str,
    ) -> io::Result<bool> {
        self.leave();
        let run_result = run_command_and_wait_on_failure(program, args, display);
        let reenter_result = self.enter();
        reenter_result?;
        run_result
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        self.leave();
    }
}

fn run_command_and_wait_on_failure(
    program: &str,
    args: &[String],
    display: &str,
) -> io::Result<bool> {
    {
        let mut stderr = io::stderr();
        let _ = writeln!(stderr, "$ {display}");
        let _ = stderr.flush();
    }
    let succeeded = match Command::new(program).args(args).status() {
        Ok(status) => status.success(),
        Err(err) => {
            let mut stderr = io::stderr();
            let _ = writeln!(stderr, "{display}: {err}");
            let _ = stderr.flush();
            false
        }
    };
    if !succeeded {
        let mut stderr = io::stderr();
        let _ = write!(stderr, "\nPress Enter or any key to continue...");
        let _ = stderr.flush();
        wait_for_keypress()?;
        let _ = writeln!(stderr);
        let _ = stderr.flush();
    }
    Ok(succeeded)
}

fn wait_for_keypress() -> io::Result<()> {
    resume_terminal()?;
    let result = loop {
        match crossterm::event::read() {
            Ok(Event::Key(key)) if key.kind == KeyEventKind::Press => break Ok(()),
            Ok(_) => {}
            Err(err) => break Err(err),
        }
    };
    suspend_terminal();
    result
}
