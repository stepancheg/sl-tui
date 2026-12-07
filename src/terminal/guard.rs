use std::io;
use std::io::Write;
use std::process::Command;

use crossterm::cursor::Hide;
use crossterm::cursor::Show;
use crossterm::event::DisableBracketedPaste;
use crossterm::event::EnableBracketedPaste;
use crossterm::event::Event;
use crossterm::event::KeyEventKind;
use crossterm::queue;
use crossterm::terminal::EnterAlternateScreen;
use crossterm::terminal::LeaveAlternateScreen;
use crossterm::terminal::disable_raw_mode;
use crossterm::terminal::enable_raw_mode;

/// Enters raw mode and the alternate screen; restores both on drop.
pub(crate) struct TerminalGuard {
    active: bool,
}

impl TerminalGuard {
    pub(crate) fn enter_alt_mode() -> io::Result<TerminalGuard> {
        enter_alt_screen()?;
        Ok(TerminalGuard { active: true })
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        restore_terminal();
    }
}

fn enter_alt_screen() -> io::Result<()> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    queue!(stdout, EnterAlternateScreen, Hide, EnableBracketedPaste)?;
    stdout.flush()
}

fn leave_alt_screen() -> io::Result<()> {
    let mut stdout = io::stdout();
    queue!(stdout, DisableBracketedPaste, LeaveAlternateScreen, Show)?;
    stdout.flush()?;
    disable_raw_mode()
}

/// Leave the alternate screen and disable raw mode.
///
/// Used by `Drop` and by the panic hook (`panic = "abort"` skips `Drop`).
pub(crate) fn restore_terminal() {
    let _ = leave_alt_screen();
}

/// Run an external command on the main terminal screen (leaving the alternate
/// screen and raw mode). When the command fails, stay on the main screen until
/// the user presses Enter or another key, then return to the alternate screen.
///
/// Returns `Ok(true)` when the command exited with status 0, `Ok(false)` when
/// it failed or could not be spawned.
pub(crate) fn run_in_main_screen(program: &str, args: &[String]) -> io::Result<bool> {
    leave_alt_screen()?;
    let run_result = run_command_and_wait_on_failure(program, args);
    let reenter_result = enter_alt_screen();
    reenter_result?;
    run_result
}

fn run_command_and_wait_on_failure(program: &str, args: &[String]) -> io::Result<bool> {
    let mut cmd_display = String::from(program);
    for arg in args {
        cmd_display.push(' ');
        cmd_display.push_str(arg);
    }
    {
        let mut stderr = io::stderr();
        let _ = writeln!(stderr, "$ {cmd_display}");
        let _ = stderr.flush();
    }
    let succeeded = match Command::new(program).args(args).status() {
        Ok(status) => status.success(),
        Err(err) => {
            let mut stderr = io::stderr();
            let _ = writeln!(stderr, "{cmd_display}: {err}");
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
    enable_raw_mode()?;
    let result = loop {
        match crossterm::event::read() {
            Ok(Event::Key(key)) if key.kind == KeyEventKind::Press => break Ok(()),
            Ok(_) => {}
            Err(err) => break Err(err),
        }
    };
    let _ = disable_raw_mode();
    result
}
