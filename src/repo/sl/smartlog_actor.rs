use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Duration;

use tokio::sync::mpsc;
use tokio::sync::mpsc::Receiver;
use tokio_util::task::AbortOnDropHandle;

use crate::repo::repo::DiffTool;
use crate::repo::sl::smartlog::SmartlogView;
use crate::repo::sl::smartlog::fetch_smartlog;
use crate::util::notify_pair::NotifyRx;
use crate::util::notify_pair::NotifyTx;

/// One smartlog snapshot from the background poll, tagged with the
/// epoch observed when the fetch started.
pub(crate) struct SmartlogPollMsg {
    pub(crate) epoch: u64,
    pub(crate) view: SmartlogView,
}

/// Control handle shared between the UI loop and the smartlog poll task.
pub(crate) struct SmartlogPollControl {
    /// Set while the smartlog (or its help page) is open so the poll
    /// loop re-queries. Cleared when that view is left.
    live: Arc<AtomicBool>,
    /// Bumped on each synchronous smartlog fetch so an in-flight poll
    /// cannot overwrite a newer `r` / open result.
    epoch: Arc<AtomicU64>,
    wake_tx: NotifyTx,
}

impl SmartlogPollControl {
    pub(crate) fn pair() -> (SmartlogPollControl, NotifyRx) {
        let (wake_tx, wake_rx) = NotifyTx::pair();
        let control = SmartlogPollControl {
            live: Arc::new(AtomicBool::new(false)),
            epoch: Arc::new(AtomicU64::new(0)),
            wake_tx,
        };
        (control, wake_rx)
    }

    pub(crate) fn is_live(&self) -> bool {
        self.live.load(Ordering::SeqCst)
    }

    pub(crate) fn enable(&self) {
        let was = self.live.swap(true, Ordering::SeqCst);
        if !was {
            self.wake_tx.notify_one();
        }
    }

    pub(crate) fn disable(&self) {
        let was = self.live.swap(false, Ordering::SeqCst);
        if was {
            self.wake_tx.notify_one();
        }
    }

    pub(crate) fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    pub(crate) fn bump_epoch(&self) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
    }
}

/// Smartlog poll task and the ends the UI loop uses.
///
/// Spawn this before the event loop starts. The task handle must
/// stay alive for the whole run.
pub(crate) struct SmartlogActor {
    pub(crate) poll: SmartlogPollControl,
    pub(crate) views_rx: Option<Receiver<SmartlogPollMsg>>,
    _task: Option<AbortOnDropHandle<()>>,
}

impl SmartlogActor {
    pub(crate) fn spawn(tool: Option<DiffTool>, interval: Duration) -> SmartlogActor {
        let (poll, wake_rx) = SmartlogPollControl::pair();
        let (views_rx, task) = match tool {
            Some(DiffTool::Sl) => {
                let (tx, rx) = mpsc::channel(1);
                let task = AbortOnDropHandle::new(tokio::spawn(smartlog_poll_loop(
                    Arc::clone(&poll.live),
                    Arc::clone(&poll.epoch),
                    wake_rx,
                    interval,
                    tx,
                )));
                (Some(rx), Some(task))
            }
            _ => (None, None),
        };
        SmartlogActor {
            poll,
            views_rx,
            _task: task,
        }
    }
}

/// Re-query `sl smartlog` on `interval` while `live` is set.
async fn smartlog_poll_loop(
    live: Arc<AtomicBool>,
    epoch: Arc<AtomicU64>,
    wake: NotifyRx,
    interval: Duration,
    tx: mpsc::Sender<SmartlogPollMsg>,
) {
    loop {
        if !live.load(Ordering::SeqCst) {
            wake.notified().await;
            continue;
        }
        tokio::select! {
            () = tokio::time::sleep(interval) => {}
            () = wake.notified() => {
                continue;
            }
        }
        if !live.load(Ordering::SeqCst) {
            continue;
        }
        let seen = epoch.load(Ordering::SeqCst);
        let view = match fetch_smartlog().await {
            Ok(view) => view,
            Err(_) => continue,
        };
        if !live.load(Ordering::SeqCst) {
            continue;
        }
        if epoch.load(Ordering::SeqCst) != seen {
            continue;
        }
        let msg = SmartlogPollMsg { epoch: seen, view };
        if tx.send(msg).await.is_err() {
            return;
        }
    }
}
