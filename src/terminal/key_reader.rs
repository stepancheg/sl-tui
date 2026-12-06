use std::io;
use std::mem;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;

use crossterm::event::Event;
use tokio::sync::mpsc;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::task::JoinHandle;

struct RunningReader {
    stop: Arc<AtomicBool>,
    handle: JoinHandle<()>,
    rx: UnboundedReceiver<io::Result<Event>>,
}

/// Blocking stdin event reader that can be suspended while a child process
/// owns the terminal, then resumed.
pub(crate) struct KeyReader {
    running: Option<RunningReader>,
}

impl KeyReader {
    pub(crate) fn spawn() -> KeyReader {
        KeyReader {
            running: Some(spawn_reader()),
        }
    }

    pub(crate) async fn recv(&mut self) -> Option<io::Result<Event>> {
        match &mut self.running {
            Some(running) => running.rx.recv().await,
            None => None,
        }
    }

    /// Stop the reader thread and wait for it to exit so no thread polls stdin.
    pub(crate) async fn suspend(&mut self) {
        if let Some(running) = mem::take(&mut self.running) {
            running.stop.store(true, Ordering::SeqCst);
            let _ = running.handle.await;
        }
    }

    /// Start a fresh reader thread after [`KeyReader::suspend`].
    pub(crate) fn resume(&mut self) {
        if self.running.is_none() {
            self.running = Some(spawn_reader());
        }
    }
}

impl Drop for KeyReader {
    fn drop(&mut self) {
        if let Some(running) = &self.running {
            running.stop.store(true, Ordering::SeqCst);
        }
    }
}

fn spawn_reader() -> RunningReader {
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = Arc::clone(&stop);
    let (tx, rx) = mpsc::unbounded_channel();
    let handle = tokio::task::spawn_blocking(move || {
        while !thread_stop.load(Ordering::SeqCst) {
            match crossterm::event::poll(Duration::from_millis(50)) {
                Ok(false) => {}
                Ok(true) => match crossterm::event::read() {
                    Ok(event) => {
                        if tx.send(Ok(event)).is_err() {
                            break;
                        }
                    }
                    Err(err) => {
                        let _ = tx.send(Err(err));
                        break;
                    }
                },
                Err(err) => {
                    let _ = tx.send(Err(err));
                    break;
                }
            }
        }
    });
    RunningReader { stop, handle, rx }
}
