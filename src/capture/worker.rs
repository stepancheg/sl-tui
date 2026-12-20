use std::cmp;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

use tokio::sync::mpsc::Sender;

use crate::capture::exec::CaptureOutcome;
use crate::capture::exec::capture_command_output_interruptible;
use crate::capture::exec::capture_stdout_interruptible;
use crate::capture::snapshot::CachedDiff;
use crate::capture::snapshot::CachedUntracked;
use crate::capture::snapshot::SnapshotCache;
use crate::capture::snapshot::prepend_rev_prev_header;
use crate::capture::spec::CaptureSpec;
use crate::capture::spec::RefreshMode;
use crate::diff::model::DiffOutput;
use crate::repo::repo::untracked_command_for_tool;
use crate::repo::stamp::RepoMeta;
use crate::repo::stamp::VcsWaitOutcome;
use crate::repo::stamp::wait_for_vcs_change;
use crate::util::notify_pair::NotifyRx;
use crate::util::notify_pair::NotifyTx;

/// Cap for adaptive backoff between background working-copy polls in large repos.
const MAX_POLL_BACKOFF: Duration = Duration::from_secs(30);

/// Delay before the next working-copy poll: at least `interval`, scaling
/// up to `elapsed` (capped at [`MAX_POLL_BACKOFF`]) so slow commands
/// in large repositories keep background CPU usage bounded.
pub(crate) fn adaptive_poll_delay(interval: Duration, elapsed: Duration) -> Duration {
    cmp::max(interval, cmp::min(elapsed, MAX_POLL_BACKOFF))
}

/// Control handle shared between the UI loop and [`capture_command_output_loop`].
pub(crate) struct CaptureControl {
    /// Set when the diff/stat view needs snapshots; cleared while in
    /// smartlog so working-copy diff scans do not run in the background.
    active: Arc<AtomicBool>,
    refresh_tx: NotifyTx,
}

impl CaptureControl {
    pub(crate) fn pair(initially_active: bool) -> (CaptureControl, Arc<AtomicBool>, NotifyRx) {
        let active = Arc::new(AtomicBool::new(initially_active));
        let (refresh_tx, refresh_rx) = NotifyTx::pair();
        let control = CaptureControl {
            active: Arc::clone(&active),
            refresh_tx,
        };
        (control, active, refresh_rx)
    }

    pub(crate) fn enable(&self) {
        let was = self.active.swap(true, Ordering::SeqCst);
        if !was {
            self.refresh_tx.notify_one();
        }
    }

    pub(crate) fn disable(&self) {
        let was = self.active.swap(false, Ordering::SeqCst);
        if was {
            self.refresh_tx.notify_one();
        }
    }

    pub(crate) fn refresh(&self) {
        self.refresh_tx.notify_one();
    }

    #[cfg_attr(not(test), expect(dead_code))]
    pub(crate) fn is_active(&self) -> bool {
        self.active.load(Ordering::SeqCst)
    }
}

/// Capture in a loop, sending each snapshot on `tx`.
/// `refresh` kills the current command and starts the next run at once.
/// When `active` is false the worker pauses without running commands.
pub(crate) async fn capture_command_output_loop(
    shared_spec: Arc<Mutex<CaptureSpec>>,
    interval: Duration,
    tx: Sender<DiffOutput>,
    active: Arc<AtomicBool>,
    refresh: NotifyRx,
) {
    // Working-copy diffs poll on `interval` and list untracked files.
    // Non-fixed commit views (`.` / `HEAD` / `top` / etc.) watch VCS
    // metadata instead of spawning subprocesses on an interval. Fixed
    // commits and PR diffs run once until an explicit `refresh`.
    // The spec can change under `d`; re-read it each run.
    let repo_meta = RepoMeta::discover();
    let mut cache = SnapshotCache::new();
    // An explicit refresh (mode switch, `r`) may have replaced the
    // on-screen diff with a loading line. The next completed snapshot
    // must be sent even when the bytes match the cache; otherwise that
    // loading line never clears.
    let mut force_send = false;
    loop {
        if !active.load(Ordering::SeqCst) {
            refresh.notified().await;
            force_send = true;
            continue;
        }
        // Drain any wake permit stored before we sample `active` and `spec`,
        // so `capture_*_interruptible` only cancels on a *later* signal.
        refresh.clear().await;
        if !active.load(Ordering::SeqCst) {
            force_send = true;
            continue;
        }
        let spec = shared_spec.lock().unwrap().clone();
        let refresh_mode = spec.refresh_mode();
        // Record the VCS stamp *before* running the diff command so a commit
        // or amend that lands mid-command triggers an immediate follow-up run.
        let stamp_before = match refresh_mode {
            RefreshMode::WatchVcs => repo_meta.as_ref().and_then(RepoMeta::read_stamp),
            RefreshMode::PollWorkingCopy | RefreshMode::Once => None,
        };
        let command = spec.command();
        let started = Instant::now();
        let outcome = capture_command_output_interruptible(&command, Some(&refresh)).await;
        let (diff, diff_ok) = match outcome {
            Ok(CaptureOutcome::Interrupted) => {
                force_send = true;
                continue;
            }
            Ok(CaptureOutcome::Done { bytes, success }) => (CachedDiff::Bytes(bytes), success),
            Err(err) => {
                let text = format!("error: {err:?}");
                (CachedDiff::Error(text), false)
            }
        };
        if !active.load(Ordering::SeqCst) {
            force_send = true;
            continue;
        }
        let diff = match (diff, diff_ok, spec.preamble_command()) {
            (CachedDiff::Bytes(diff_bytes), true, Some(header_cmd)) => {
                match capture_stdout_interruptible(&header_cmd, Some(&refresh)).await {
                    Ok(CaptureOutcome::Interrupted) => {
                        force_send = true;
                        continue;
                    }
                    Ok(CaptureOutcome::Done {
                        bytes: header_bytes,
                        success: true,
                    }) if !header_bytes.is_empty() => {
                        CachedDiff::Bytes(prepend_rev_prev_header(header_bytes, diff_bytes))
                    }
                    _ => CachedDiff::Bytes(diff_bytes),
                }
            }
            (diff, _, _) => diff,
        };
        // A failed listing leaves the diff without untracked paths.
        // An interrupt restarts the whole snapshot so the count matches it.
        // Only working-copy diffs list untracked paths; commit and PR views do not.
        let untracked_tool = match &spec {
            CaptureSpec::Live { tool, .. } => Some(*tool),
            CaptureSpec::Commit { .. } | CaptureSpec::Fixed { .. } => None,
        };
        let untracked = match untracked_tool {
            Some(tool) => {
                let untracked_cmd = untracked_command_for_tool(tool);
                match capture_stdout_interruptible(&untracked_cmd, Some(&refresh)).await {
                    Ok(CaptureOutcome::Interrupted) => {
                        force_send = true;
                        continue;
                    }
                    Ok(CaptureOutcome::Done { bytes, success }) => {
                        if success {
                            CachedUntracked::Ok(bytes)
                        } else {
                            CachedUntracked::Failed
                        }
                    }
                    Err(_) => CachedUntracked::Failed,
                }
            }
            None => CachedUntracked::Ok(Vec::new()),
        };
        let elapsed = started.elapsed();
        if !active.load(Ordering::SeqCst) {
            force_send = true;
            continue;
        }
        if let Some(output) = cache.resolve(diff, untracked, force_send) {
            if tx.send(output).await.is_err() {
                return;
            }
            force_send = false;
        }
        match refresh_mode {
            RefreshMode::PollWorkingCopy => {
                let delay = adaptive_poll_delay(interval, elapsed);
                tokio::select! {
                    () = tokio::time::sleep(delay) => {}
                    () = refresh.notified() => {
                        force_send = true;
                    }
                }
            }
            RefreshMode::WatchVcs => {
                match wait_for_vcs_change(repo_meta.as_ref(), stamp_before, interval, &refresh)
                    .await
                {
                    VcsWaitOutcome::Changed => {}
                    VcsWaitOutcome::Woken => {
                        force_send = true;
                    }
                }
            }
            RefreshMode::Once => {
                // Fixed commit or PR diff: wait for an explicit refresh only.
                refresh.notified().await;
                force_send = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::time::Duration;

    use tokio::sync::mpsc;
    use tokio_util::task::AbortOnDropHandle;

    use crate::capture::spec::CaptureSpec;
    use crate::capture::worker::CaptureControl;
    use crate::capture::worker::MAX_POLL_BACKOFF;
    use crate::capture::worker::adaptive_poll_delay;
    use crate::capture::worker::capture_command_output_loop;

    #[test]
    fn test_adaptive_poll_delay_scales_and_caps() {
        let interval = Duration::from_millis(500);
        // Fast repos use the configured polling interval.
        assert_eq!(
            interval,
            adaptive_poll_delay(interval, Duration::from_millis(20))
        );
        // Slow commands back off to elapsed.
        assert_eq!(
            Duration::from_secs(5),
            adaptive_poll_delay(interval, Duration::from_secs(5))
        );
        // Very slow commands cap at MAX_POLL_BACKOFF.
        assert_eq!(
            MAX_POLL_BACKOFF,
            adaptive_poll_delay(interval, Duration::from_secs(60))
        );
        // An explicit interval larger than the cap is still honored.
        assert_eq!(
            Duration::from_secs(45),
            adaptive_poll_delay(Duration::from_secs(45), Duration::from_secs(60))
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_capture_loop_pauses_until_enabled() {
        let spec = Arc::new(Mutex::new(CaptureSpec::Fixed {
            command: vec![
                String::from("sh"),
                String::from("-c"),
                String::from("printf 'hello\\n'"),
            ],
        }));
        let (tx, mut rx) = mpsc::channel(1);
        let (control, active, refresh_rx) = CaptureControl::pair(false);
        let _task = AbortOnDropHandle::new(tokio::spawn(capture_command_output_loop(
            spec,
            Duration::from_millis(50),
            tx,
            active,
            refresh_rx,
        )));

        // While paused, no snapshot is captured.
        let paused = tokio::time::timeout(Duration::from_millis(80), rx.recv()).await;
        assert_eq!(true, paused.is_err());

        // Enabling capture wakes the worker and delivers the snapshot.
        control.enable();
        let output = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("capture did not run after enable")
            .expect("capture channel closed");
        assert_eq!(false, output.preamble_lines().is_empty());
    }
}
