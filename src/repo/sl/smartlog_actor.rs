use std::cmp;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

use tokio::sync::mpsc;
use tokio::sync::mpsc::Receiver;
use tokio_util::task::AbortOnDropHandle;

use crate::capture::exec::CaptureOutcome;
use crate::capture::exec::capture_stdout_interruptible;
use crate::repo::repo::DiffTool;
use crate::repo::sl::command::WorkingCopyStatus;
use crate::repo::sl::command::parse_sl_working_copy_status;
use crate::repo::sl::command::sl_working_copy_status_command;
use crate::repo::sl::smartlog::SmartlogView;
use crate::repo::sl::smartlog::fetch_smartlog;
use crate::repo::stamp::RepoMeta;
use crate::repo::stamp::RepoStamp;
use crate::repo::stamp::VcsWaitOutcome;
use crate::repo::stamp::wait_for_vcs_change;
use crate::util::notify_pair::NotifyRx;
use crate::util::notify_pair::NotifyTx;

/// Cap for adaptive backoff between background working-copy status scans in large repos.
const MAX_STATUS_BACKOFF: Duration = Duration::from_secs(30);

/// One smartlog snapshot from the background poll, tagged with the
/// epoch observed when the fetch started.
pub(crate) struct SmartlogPollMsg {
    pub(crate) epoch: u64,
    pub(crate) view: SmartlogView,
}

/// Control handle shared between the UI loop and the smartlog poll tasks.
pub(crate) struct SmartlogPollControl {
    /// Set while the smartlog (or its help page) is open so the poll
    /// loops re-query. Cleared when that view is left.
    live: Arc<AtomicBool>,
    /// Bumped on each synchronous smartlog fetch so an in-flight poll
    /// cannot overwrite a newer `r` / open result, and to trigger a
    /// fresh working-copy status scan.
    epoch: Arc<AtomicU64>,
    wake_tx: NotifyTx,
    status_wake_tx: NotifyTx,
}

impl SmartlogPollControl {
    pub(crate) fn pair() -> (SmartlogPollControl, NotifyRx, NotifyRx) {
        let (wake_tx, wake_rx) = NotifyTx::pair();
        let (status_wake_tx, status_wake_rx) = NotifyTx::pair();
        let control = SmartlogPollControl {
            live: Arc::new(AtomicBool::new(false)),
            epoch: Arc::new(AtomicU64::new(0)),
            wake_tx,
            status_wake_tx,
        };
        (control, wake_rx, status_wake_rx)
    }

    pub(crate) fn is_live(&self) -> bool {
        self.live.load(Ordering::SeqCst)
    }

    pub(crate) fn enable(&self) {
        let was = self.live.swap(true, Ordering::SeqCst);
        if !was {
            self.wake_tx.notify_one();
            self.status_wake_tx.notify_one();
        }
    }

    pub(crate) fn disable(&self) {
        let was = self.live.swap(false, Ordering::SeqCst);
        if was {
            self.wake_tx.notify_one();
            self.status_wake_tx.notify_one();
        }
    }

    pub(crate) fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    pub(crate) fn bump_epoch(&self) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
        self.wake_tx.notify_one();
        self.status_wake_tx.notify_one();
    }
}

/// Smartlog poll tasks and the ends the UI loop uses.
///
/// Spawn this before the event loop starts. The task handles must
/// stay alive for the whole run.
pub(crate) struct SmartlogActor {
    pub(crate) poll: SmartlogPollControl,
    pub(crate) views_rx: Option<Receiver<SmartlogPollMsg>>,
    pub(crate) status_rx: Option<Receiver<WorkingCopyStatus>>,
    _task: Option<AbortOnDropHandle<()>>,
    _status_task: Option<AbortOnDropHandle<()>>,
}

impl SmartlogActor {
    pub(crate) fn spawn(tool: Option<DiffTool>, interval: Duration) -> SmartlogActor {
        let (poll, wake_rx, status_wake_rx) = SmartlogPollControl::pair();
        let (views_rx, status_rx, task, status_task) = match tool {
            Some(DiffTool::Sl) => {
                let (tx, rx) = mpsc::channel(1);
                let task = AbortOnDropHandle::new(tokio::spawn(smartlog_poll_loop(
                    Arc::clone(&poll.live),
                    Arc::clone(&poll.epoch),
                    wake_rx,
                    interval,
                    tx,
                )));
                let (status_tx, status_rx) = mpsc::channel(1);
                let status_task =
                    AbortOnDropHandle::new(tokio::spawn(working_copy_status_poll_loop(
                        Arc::clone(&poll.live),
                        Arc::clone(&poll.epoch),
                        status_wake_rx,
                        interval,
                        status_tx,
                    )));
                (Some(rx), Some(status_rx), Some(task), Some(status_task))
            }
            _ => (None, None, None, None),
        };
        SmartlogActor {
            poll,
            views_rx,
            status_rx,
            _task: task,
            _status_task: status_task,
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

/// Delay before the next working-copy status scan: at least `interval`, scaling
/// up to `2 * elapsed` (capped at [`MAX_STATUS_BACKOFF`]) so slow working-copy
/// scans in large repositories stay lightweight.
fn working_copy_status_poll_delay(interval: Duration, elapsed: Duration) -> Duration {
    cmp::max(
        interval,
        cmp::min(elapsed.saturating_mul(2), MAX_STATUS_BACKOFF),
    )
}

/// Poll pending working-copy changes (`?`/`M`/`?M`) asynchronously while `live` is set.
async fn working_copy_status_poll_loop(
    live: Arc<AtomicBool>,
    epoch: Arc<AtomicU64>,
    wake: NotifyRx,
    interval: Duration,
    tx: mpsc::Sender<WorkingCopyStatus>,
) {
    let command = sl_working_copy_status_command();
    let mut last_sent: Option<WorkingCopyStatus> = None;
    let mut last_epoch: Option<u64> = None;

    loop {
        if !live.load(Ordering::SeqCst) {
            last_sent = None;
            last_epoch = None;
            wake.notified().await;
            continue;
        }
        // Drain any wake stored before we sample `live`/`epoch` so
        // `capture_stdout_interruptible` only cancels on a later signal.
        wake.clear().await;
        if !live.load(Ordering::SeqCst) {
            last_sent = None;
            last_epoch = None;
            continue;
        }
        let seen_epoch = epoch.load(Ordering::SeqCst);
        let started = Instant::now();
        let outcome = capture_stdout_interruptible(&command, Some(&wake)).await;
        if !live.load(Ordering::SeqCst) {
            last_sent = None;
            last_epoch = None;
            continue;
        }
        match outcome {
            Ok(CaptureOutcome::Interrupted) => continue,
            Ok(CaptureOutcome::Done {
                bytes,
                success: true,
            }) => {
                let status = parse_sl_working_copy_status(&bytes);
                let epoch_changed = last_epoch != Some(seen_epoch);
                if epoch_changed || last_sent != Some(status) {
                    if tx.send(status).await.is_err() {
                        return;
                    }
                    last_sent = Some(status);
                    last_epoch = Some(seen_epoch);
                }
            }
            Ok(CaptureOutcome::Done { success: false, .. }) | Err(_) => {}
        }
        if epoch.load(Ordering::SeqCst) != seen_epoch {
            continue;
        }
        let delay = working_copy_status_poll_delay(interval, started.elapsed());
        tokio::select! {
            () = tokio::time::sleep(delay) => {}
            () = wake.notified() => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use crate::repo::sl::smartlog_actor::MAX_STATUS_BACKOFF;
    use crate::repo::sl::smartlog_actor::working_copy_status_poll_delay;

    #[test]
    fn test_working_copy_status_poll_delay_scales_and_caps() {
        let interval = Duration::from_millis(500);
        // Fast repos use the configured polling interval.
        assert_eq!(
            interval,
            working_copy_status_poll_delay(interval, Duration::from_millis(20))
        );
        // Slow scans back off to 2x elapsed.
        assert_eq!(
            Duration::from_secs(10),
            working_copy_status_poll_delay(interval, Duration::from_secs(5))
        );
        // Very slow scans cap at MAX_STATUS_BACKOFF.
        assert_eq!(
            MAX_STATUS_BACKOFF,
            working_copy_status_poll_delay(interval, Duration::from_secs(60))
        );
        // An explicit interval larger than the cap is still honored.
        assert_eq!(
            Duration::from_secs(45),
            working_copy_status_poll_delay(Duration::from_secs(45), Duration::from_secs(60))
        );
    }
}
