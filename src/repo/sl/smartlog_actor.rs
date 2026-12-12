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
use crate::repo::stamp::RepoMeta;
use crate::repo::stamp::RepoStamp;
use crate::repo::stamp::VcsWaitOutcome;
use crate::repo::stamp::wait_for_vcs_change;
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
        self.wake_tx.notify_one();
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

/// Re-query `sl smartlog` when VCS metadata changes while `live` is set.
async fn smartlog_poll_loop(
    live: Arc<AtomicBool>,
    epoch: Arc<AtomicU64>,
    wake: NotifyRx,
    interval: Duration,
    tx: mpsc::Sender<SmartlogPollMsg>,
) {
    let repo_meta = RepoMeta::discover();
    let mut was_live = false;
    let mut last_epoch = epoch.load(Ordering::SeqCst);
    let mut last_stamp: Option<RepoStamp> = None;

    loop {
        if !live.load(Ordering::SeqCst) {
            was_live = false;
            wake.notified().await;
            continue;
        }
        let current_epoch = epoch.load(Ordering::SeqCst);
        if !was_live || current_epoch != last_epoch {
            // Re-baseline after entering smartlog mode or after a manual fetch
            // so we do not immediately spawn a redundant `sl smartlog`.
            was_live = true;
            last_epoch = current_epoch;
            last_stamp = repo_meta.as_ref().and_then(RepoMeta::read_stamp);
        }
        match wait_for_vcs_change(repo_meta.as_ref(), last_stamp, interval, &wake).await {
            VcsWaitOutcome::Woken => continue,
            VcsWaitOutcome::Changed => {}
        }
        if !live.load(Ordering::SeqCst) {
            was_live = false;
            continue;
        }
        let seen = epoch.load(Ordering::SeqCst);
        if seen != last_epoch {
            continue;
        }
        // Record the stamp before spawning `sl smartlog` so any mutation
        // arriving mid-fetch triggers a follow-up refresh.
        let stamp_before = repo_meta.as_ref().and_then(RepoMeta::read_stamp);
        let view = match fetch_smartlog().await {
            Ok(view) => view,
            Err(_) => {
                // Retry after `interval` rather than tight-looping on a failed fetch.
                last_stamp = None;
                continue;
            }
        };
        if !live.load(Ordering::SeqCst) {
            was_live = false;
            continue;
        }
        if epoch.load(Ordering::SeqCst) != seen {
            continue;
        }
        last_stamp = stamp_before;
        let msg = SmartlogPollMsg { epoch: seen, view };
        if tx.send(msg).await.is_err() {
            return;
        }
    }
}
