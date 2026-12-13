use std::future;
use std::io;
use std::pin::Pin;

use crossterm::event::Event;
use crossterm::event::EventStream;
use futures_core::Stream;

/// Async terminal event reader backed by [`EventStream`] that can be
/// suspended while a child process owns the terminal, then resumed.
pub(crate) struct KeyReader {
    stream: Option<EventStream>,
}

impl KeyReader {
    pub(crate) fn spawn() -> KeyReader {
        KeyReader {
            stream: Some(EventStream::new()),
        }
    }

    /// Wait for the next terminal event.
    ///
    /// Cancel-safe for `tokio::select!`. Must be polled from a single task.
    pub(crate) async fn recv(&mut self) -> Option<io::Result<Event>> {
        let stream = self.stream.as_mut()?;
        // Dropping this future leaves `EventStream` intact. `crossterm`'s
        // `EventStream::poll_next` deduplicates pending waits so re-polling
        // does not lose events or enqueue duplicate waits, and retains the
        // first pending waker until an event arrives (hence single-task).
        future::poll_fn(|cx| Pin::new(&mut *stream).poll_next(cx)).await
    }

    /// Drop the event stream so no background thread polls stdin while a
    /// child process owns the terminal.
    pub(crate) fn suspend(&mut self) {
        self.stream = None;
    }

    /// Start a fresh event stream after [`KeyReader::suspend`].
    pub(crate) fn resume(&mut self) {
        if self.stream.is_none() {
            self.stream = Some(EventStream::new());
        }
    }
}
