use std::future;
use std::io;
use std::io::ErrorKind;
use std::io::Read;
use std::os::fd::OwnedFd;
use std::process;
use std::process::Stdio;

use tokio::net::unix::pipe;
use tokio::process::Child;

use crate::arc_error;
use crate::arc_error::ArcResult;
use crate::util::notify_pair::NotifyRx;

/// Result of a capture that may be cut short by `interrupt`.
pub(crate) enum CaptureOutcome {
    /// Child exited (or the pipe hit EOF) and output was collected.
    /// `bytes` includes an `exit status: N` line when `success` is false.
    Done { bytes: Vec<u8>, success: bool },
    /// `interrupt` fired. The child and its process group were killed.
    Interrupted,
}

/// Run `command` and return its combined stdout and stderr bytes.
/// A notification on `interrupt` kills the child and returns
/// [`CaptureOutcome::Interrupted`].
pub(crate) async fn capture_command_output_interruptible(
    command: &[String],
    interrupt: Option<&NotifyRx>,
) -> ArcResult<CaptureOutcome> {
    capture_interruptible(command, interrupt, true).await
}

/// Like [`capture_command_output_interruptible`], but stderr is discarded
/// so a NUL-separated stdout listing is not corrupted by diagnostics.
pub(crate) async fn capture_stdout_interruptible(
    command: &[String],
    interrupt: Option<&NotifyRx>,
) -> ArcResult<CaptureOutcome> {
    capture_interruptible(command, interrupt, false).await
}

async fn capture_interruptible(
    command: &[String],
    interrupt: Option<&NotifyRx>,
    combine_stderr: bool,
) -> ArcResult<CaptureOutcome> {
    let Some((program, args)) = command.split_first() else {
        return Err(arc_error!("empty command"));
    };
    // One pipe for stdout (and stderr when combined): the kernel keeps
    // write order.
    let (reader, writer) = io::pipe()?;
    // Own process group so an interrupt can kill grandchildren too.
    let mut child_cmd = tokio::process::Command::new(program);
    child_cmd
        .args(args)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .process_group(0)
        // `origin` warns and `gh` colorizes when FORCE_COLOR is set,
        // even though stdout is a pipe. Drop it so the captured diff
        // is plain text.
        .env_remove("FORCE_COLOR");
    if combine_stderr {
        let stderr_writer = writer.try_clone()?;
        child_cmd.stdout(writer).stderr(stderr_writer);
    } else {
        child_cmd.stdout(writer).stderr(Stdio::null());
    }
    let mut child = child_cmd.spawn()?;
    // Tokio drives the read end. The child keeps a blocking write end.
    let reader = pipe::Receiver::from_owned_fd(OwnedFd::from(reader))?;
    let mut out = Vec::new();
    let mut buf = [0_u8; 8192];
    loop {
        tokio::select! {
            biased;
            () = wait_interrupt(interrupt) => {
                kill_process_group(&mut child).await;
                return Ok(CaptureOutcome::Interrupted);
            }
            ready = reader.readable() => {
                ready?;
                match read_ready(&reader, &mut buf, &mut out)? {
                    ReadReady::Eof => {
                        let status = child.wait().await?;
                        let success = status.success();
                        append_nonzero_status(&status, &mut out);
                        return Ok(CaptureOutcome::Done {
                            bytes: out,
                            success,
                        });
                    }
                    ReadReady::Pending => {}
                }
            }
            status = child.wait() => {
                let status = status?;
                // Do not wait for EOF: a grandchild may still hold the write end.
                // Drop the tokio registration and read whatever is already buffered.
                drain_nonblocking(reader, &mut out)?;
                let success = status.success();
                append_nonzero_status(&status, &mut out);
                return Ok(CaptureOutcome::Done {
                    bytes: out,
                    success,
                });
            }
        }
    }
}

async fn wait_interrupt(interrupt: Option<&NotifyRx>) {
    match interrupt {
        Some(rx) => rx.notified().await,
        None => future::pending().await,
    }
}

/// SIGKILL the child's process group, then reap the child.
async fn kill_process_group(child: &mut Child) {
    if let Some(id) = child.id() {
        // SAFETY: `id` is the pid of a child we spawned with `process_group(0)`,
        // so it is the process-group id. Negative pid targets that group.
        unsafe {
            libc::kill(-(id as i32), libc::SIGKILL);
        }
    }
    let _ = child.start_kill();
    let _ = child.wait().await;
}

enum ReadReady {
    Eof,
    Pending,
}

/// Read while tokio still considers the pipe readable.
fn read_ready(reader: &pipe::Receiver, buf: &mut [u8], out: &mut Vec<u8>) -> ArcResult<ReadReady> {
    loop {
        match reader.try_read(buf) {
            Ok(0) => return Ok(ReadReady::Eof),
            Ok(n) => out.extend_from_slice(&buf[..n]),
            Err(err) if err.kind() == ErrorKind::WouldBlock => return Ok(ReadReady::Pending),
            Err(err) => return Err(err.into()),
        }
    }
}

/// Append bytes already buffered on `reader`. Stop at EOF or when a read would block.
fn drain_nonblocking(reader: pipe::Receiver, out: &mut Vec<u8>) -> ArcResult<()> {
    // Deregister the tokio pipe and read the underlying fd. A grandchild
    // may still hold the write end, so this must not block for EOF.
    // into_nonblocking_fd deregisters the pipe and returns the fd still
    // in nonblocking mode (from_owned_fd set O_NONBLOCK; only
    // into_blocking_fd clears it).
    let fd = reader.into_nonblocking_fd()?;
    let mut reader = io::PipeReader::from(fd);
    let mut buf = [0_u8; 8192];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => out.extend_from_slice(&buf[..n]),
            Err(err) if err.kind() == ErrorKind::Interrupted => {}
            Err(err) if err.kind() == ErrorKind::WouldBlock => return Ok(()),
            Err(err) => return Err(err.into()),
        }
    }
}

fn append_nonzero_status(status: &process::ExitStatus, out: &mut Vec<u8>) {
    if status.success() {
        return;
    }
    if !out.is_empty() && !out.ends_with(b"\n") {
        out.push(b'\n');
    }
    let line = match status.code() {
        Some(code) => format!("exit status: {code}\n"),
        None => format!("{status}\n"),
    };
    out.extend_from_slice(line.as_bytes());
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io;
    use std::io::Write;
    use std::os::fd::OwnedFd;
    use std::path::PathBuf;
    use std::process;
    use std::time::Duration;

    use tokio::net::unix::pipe;

    use crate::arc_error;
    use crate::arc_error::ArcResult;
    use crate::capture::exec::CaptureOutcome;
    use crate::capture::exec::capture_command_output_interruptible;
    use crate::capture::exec::drain_nonblocking;
    use crate::util::notify_pair::NotifyTx;

    async fn capture_command_output(command: &[String]) -> ArcResult<Vec<u8>> {
        match capture_command_output_interruptible(command, None).await? {
            CaptureOutcome::Done { bytes, .. } => Ok(bytes),
            CaptureOutcome::Interrupted => Err(arc_error!("capture interrupted")),
        }
    }

    fn receiver_from_pipe(reader: io::PipeReader) -> pipe::Receiver {
        pipe::Receiver::from_owned_fd(OwnedFd::from(reader)).unwrap()
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_drain_nonblocking_reads_buffer_and_stops_with_writer_open() {
        let (reader, mut writer) = io::pipe().unwrap();
        writer.write_all(b"hello").unwrap();
        let mut out = Vec::new();
        out.extend_from_slice(b"pre");
        // Writer stays open, so a blocking read would wait for EOF.
        drain_nonblocking(receiver_from_pipe(reader), &mut out).unwrap();
        assert_eq!(b"prehello".as_slice(), out.as_slice());
        drop(writer);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_drain_nonblocking_empty_pipe_with_writer_open() {
        let (reader, writer) = io::pipe().unwrap();
        let mut out = Vec::new();
        drain_nonblocking(receiver_from_pipe(reader), &mut out).unwrap();
        assert_eq!(Vec::<u8>::new(), out);
        drop(writer);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_drain_nonblocking_reads_to_eof() {
        let (reader, mut writer) = io::pipe().unwrap();
        writer.write_all(b"abc").unwrap();
        drop(writer);
        let mut out = Vec::new();
        drain_nonblocking(receiver_from_pipe(reader), &mut out).unwrap();
        assert_eq!(b"abc".as_slice(), out.as_slice());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_capture_stdout_and_stderr() {
        let command = [
            String::from("sh"),
            String::from("-c"),
            String::from("printf 'a\\n'; printf 'b\\n' >&2"),
        ];
        let bytes = capture_command_output(&command).await.unwrap();
        assert_eq!(b"a\nb\n".as_slice(), bytes.as_slice());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_capture_appends_nonzero_exit_status() {
        let command = [
            String::from("sh"),
            String::from("-c"),
            String::from("printf 'no\\n'; exit 3"),
        ];
        let bytes = capture_command_output(&command).await.unwrap();
        assert_eq!(b"no\nexit status: 3\n".as_slice(), bytes.as_slice());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_interrupt_kills_hung_command() {
        let (tx, rx) = NotifyTx::pair();
        let command = [String::from("sleep"), String::from("30")];
        let capture = capture_command_output_interruptible(&command, Some(&rx));
        let interrupter = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            tx.notify_one();
        };
        let joined = tokio::time::timeout(Duration::from_secs(2), async {
            tokio::join!(capture, interrupter)
        });
        let (outcome, ()) = joined.await.expect("interrupt did not kill the child");
        assert_eq!(
            true,
            matches!(outcome.unwrap(), CaptureOutcome::Interrupted)
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_capture_returns_when_child_exits_despite_open_pipe() {
        let pid_path = PathBuf::from(format!("/tmp/sl-tui-capture-test-{}.pid", process::id()));
        let _cleanup = KillPidFile {
            path: pid_path.clone(),
        };
        let script = format!(
            "printf 'hi\\n'; sleep 30 & echo $! > '{}'",
            pid_path.display()
        );
        let command = [String::from("sh"), String::from("-c"), script];
        let bytes = tokio::time::timeout(Duration::from_secs(2), capture_command_output(&command))
            .await
            .expect("capture waited for the grandchild")
            .unwrap();
        assert_eq!(b"hi\n".as_slice(), bytes.as_slice());
    }

    struct KillPidFile {
        path: PathBuf,
    }

    impl Drop for KillPidFile {
        fn drop(&mut self) {
            if let Ok(text) = fs::read_to_string(&self.path) {
                if let Ok(pid) = text.trim().parse::<i32>() {
                    // SAFETY: pid came from a child we started; SIGKILL is fine in tests.
                    unsafe {
                        libc::kill(pid, libc::SIGKILL);
                    }
                }
            }
            let _ = fs::remove_file(&self.path);
        }
    }
}
