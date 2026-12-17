use std::future;

use crossterm::event::Event;
use crossterm::event::KeyEvent;
use crossterm::event::KeyEventKind;
use tokio::sync::mpsc::Receiver;
use tokio::sync::mpsc::error::TryRecvError;
use tokio::time::Instant;
use tokio::time::Interval;
use tokio::time::MissedTickBehavior;

use crate::arc_error;
use crate::arc_error::ArcResult;
use crate::diff::model::DiffOutput;
use crate::repo::pr_status::actor::PR_STATUS_REFRESH;
use crate::repo::pr_status::actor::PrStatusBatch;
use crate::repo::sl::command::WorkingCopyStatus;
use crate::repo::sl::smartlog_actor::SmartlogPollMsg;
use crate::term::key_reader::KeyReader;

/// Unified event stream for the pager event loop.
pub(crate) enum AppEvent {
    Output(DiffOutput),
    CaptureClosed,
    SmartlogPoll(SmartlogPollMsg),
    SmartlogStatus(WorkingCopyStatus),
    PrStatuses(PrStatusBatch),
    PrStatusTick,
    Key(KeyEvent),
    Resize(u16, u16),
    Paste(String),
}

/// Multiplexes background channels, timers, and terminal input into
/// [`AppEvent`], supporting both blocking waits and non-blocking drains.
pub(crate) struct EventSource {
    output_rx: Receiver<DiffOutput>,
    smartlog_rx: Option<Receiver<SmartlogPollMsg>>,
    smartlog_status_rx: Option<Receiver<WorkingCopyStatus>>,
    pr_result_rx: Option<Receiver<PrStatusBatch>>,
    pr_status_tick: Interval,
    keys: KeyReader,
}

impl EventSource {
    pub(crate) fn new(
        output_rx: Receiver<DiffOutput>,
        smartlog_rx: Option<Receiver<SmartlogPollMsg>>,
        smartlog_status_rx: Option<Receiver<WorkingCopyStatus>>,
        pr_result_rx: Receiver<PrStatusBatch>,
        keys: KeyReader,
    ) -> EventSource {
        // Delay the first tick by one interval; `open_smartlog` requests
        // the initial PR status fetch itself.
        let mut pr_status_tick =
            tokio::time::interval_at(Instant::now() + PR_STATUS_REFRESH, PR_STATUS_REFRESH);
        pr_status_tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        EventSource {
            output_rx,
            smartlog_rx,
            smartlog_status_rx,
            pr_result_rx: Some(pr_result_rx),
            pr_status_tick,
            keys,
        }
    }

    pub(crate) fn suspend_keys(&mut self) {
        self.keys.suspend();
    }

    pub(crate) fn resume_keys(&mut self) {
        self.keys.resume();
    }

    /// Wait for the next event from any source.
    pub(crate) async fn next(&mut self) -> ArcResult<AppEvent> {
        loop {
            tokio::select! {
                msg = self.output_rx.recv() => {
                    return Ok(match msg {
                        Some(output) => AppEvent::Output(output),
                        None => AppEvent::CaptureClosed,
                    });
                }
                poll = recv_optional(&mut self.smartlog_rx) => {
                    match poll {
                        Some(msg) => return Ok(AppEvent::SmartlogPoll(msg)),
                        None => {
                            self.smartlog_rx = None;
                        }
                    }
                }
                status = recv_optional(&mut self.smartlog_status_rx) => {
                    match status {
                        Some(status) => return Ok(AppEvent::SmartlogStatus(status)),
                        None => {
                            self.smartlog_status_rx = None;
                        }
                    }
                }
                result = recv_optional(&mut self.pr_result_rx) => {
                    match result {
                        Some(batch) => return Ok(AppEvent::PrStatuses(batch)),
                        None => {
                            self.pr_result_rx = None;
                        }
                    }
                }
                _ = self.pr_status_tick.tick() => {
                    return Ok(AppEvent::PrStatusTick);
                }
                event = self.keys.recv() => {
                    let Some(event) = event else {
                        return Err(arc_error!("key reader stopped"));
                    };
                    if let Some(app_event) = from_terminal_event(event?) {
                        return Ok(app_event);
                    }
                }
            }
        }
    }

    /// Take the next already-queued event without blocking, or `None` if
    /// all sources are idle.
    pub(crate) async fn try_next(&mut self) -> ArcResult<Option<AppEvent>> {
        match self.output_rx.try_recv() {
            Ok(output) => return Ok(Some(AppEvent::Output(output))),
            Err(TryRecvError::Disconnected) => return Ok(Some(AppEvent::CaptureClosed)),
            Err(TryRecvError::Empty) => {}
        }
        if let Some(msg) = try_recv_optional(&mut self.smartlog_rx) {
            return Ok(Some(AppEvent::SmartlogPoll(msg)));
        }
        if let Some(status) = try_recv_optional(&mut self.smartlog_status_rx) {
            return Ok(Some(AppEvent::SmartlogStatus(status)));
        }
        if let Some(batch) = try_recv_optional(&mut self.pr_result_rx) {
            return Ok(Some(AppEvent::PrStatuses(batch)));
        }
        loop {
            // Poll `keys.recv()` with this task's waker so `EventStream`
            // does not miss wakeups; fall through immediately if pending.
            tokio::select! {
                biased;
                event = self.keys.recv() => {
                    let Some(event) = event else {
                        return Err(arc_error!("key reader stopped"));
                    };
                    if let Some(app_event) = from_terminal_event(event?) {
                        return Ok(Some(app_event));
                    }
                }
                () = future::ready(()) => return Ok(None),
            }
        }
    }
}

fn from_terminal_event(event: Event) -> Option<AppEvent> {
    match event {
        Event::Key(key) if key.kind == KeyEventKind::Press => Some(AppEvent::Key(key)),
        Event::Resize(cols, rows) => Some(AppEvent::Resize(cols, rows)),
        Event::Paste(text) => Some(AppEvent::Paste(text)),
        _ => None,
    }
}

async fn recv_optional<T>(rx: &mut Option<Receiver<T>>) -> Option<T> {
    match rx.as_mut() {
        Some(rx) => rx.recv().await,
        None => future::pending().await,
    }
}

fn try_recv_optional<T>(rx: &mut Option<Receiver<T>>) -> Option<T> {
    let channel = rx.as_mut()?;
    match channel.try_recv() {
        Ok(msg) => Some(msg),
        Err(TryRecvError::Empty) => None,
        Err(TryRecvError::Disconnected) => {
            *rx = None;
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::Event;
    use crossterm::event::KeyCode;
    use crossterm::event::KeyEvent;
    use crossterm::event::KeyEventKind;
    use crossterm::event::KeyEventState;
    use crossterm::event::KeyModifiers;
    use tokio::sync::mpsc;

    use crate::event_loop::event::AppEvent;
    use crate::event_loop::event::from_terminal_event;
    use crate::event_loop::event::try_recv_optional;

    #[test]
    fn test_from_terminal_event_filters_non_press_keys() {
        let press = KeyEvent {
            code: KeyCode::Char('j'),
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        };
        assert_eq!(
            true,
            matches!(
                from_terminal_event(Event::Key(press)),
                Some(AppEvent::Key(k)) if k.code == KeyCode::Char('j')
            )
        );
        let release = KeyEvent {
            kind: KeyEventKind::Release,
            ..press
        };
        assert_eq!(true, from_terminal_event(Event::Key(release)).is_none());
        assert_eq!(true, from_terminal_event(Event::FocusGained).is_none());
        assert_eq!(
            true,
            matches!(
                from_terminal_event(Event::Resize(100, 40)),
                Some(AppEvent::Resize(100, 40))
            )
        );
        assert_eq!(
            true,
            matches!(
                from_terminal_event(Event::Paste(String::from("abc"))),
                Some(AppEvent::Paste(s)) if s == "abc"
            )
        );
    }

    #[test]
    fn test_try_recv_optional_clears_disconnected_channel() {
        let (tx, rx) = mpsc::channel::<u32>(2);
        let mut slot = Some(rx);
        assert_eq!(None, try_recv_optional(&mut slot));
        assert_eq!(true, slot.is_some());

        tx.try_send(7).unwrap();
        assert_eq!(Some(7), try_recv_optional(&mut slot));
        assert_eq!(None, try_recv_optional(&mut slot));

        drop(tx);
        assert_eq!(None, try_recv_optional(&mut slot));
        assert_eq!(true, slot.is_none());
    }
}
