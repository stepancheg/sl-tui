use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicU32;
use std::sync::atomic::Ordering;
use std::time::Duration;

use tokio::sync::mpsc::Sender;

use crate::capture::exec::CaptureOutcome;
use crate::capture::exec::capture_command_output_interruptible;
use crate::capture::exec::capture_stdout_interruptible;
use crate::capture::snapshot::CachedDiff;
use crate::capture::snapshot::CachedUntracked;
use crate::capture::snapshot::SnapshotCache;
use crate::capture::snapshot::prepend_rev_prev_header;
use crate::capture::spec::CaptureSpec;
use crate::diff::model::DiffOutput;
use crate::repo::repo::untracked_command_for_tool;
use crate::util::notify_pair::NotifyRx;

/// Capture in a loop, sending each snapshot on `tx`.
/// `refresh` kills the current command and starts the next run at once.
pub(crate) async fn capture_command_output_loop(
    shared_spec: Arc<Mutex<CaptureSpec>>,
    context: Arc<AtomicU32>,
    interval: Duration,
    tx: Sender<DiffOutput>,
    refresh: NotifyRx,
) {
    // A fixed commit or PR diff is not polled, and untracked files
    // are not listed for those. `u`/`U` and `r` still re-run via
    // `refresh`. Non-fixed commit views (`.` / `HEAD` / `top` / etc.)
    // are live. The spec can change under `d`; re-read it each run.
    let mut cache = SnapshotCache::new();
    // An explicit refresh (mode switch, `r`, context change) may have
    // replaced the on-screen diff with a loading line. The next
    // completed snapshot must be sent even when the bytes match the
    // cache; otherwise that loading line never clears.
    let mut force_send = false;
    loop {
        let spec = shared_spec.lock().unwrap().clone();
        let live = spec.is_live();
        let command = spec.command(context.load(Ordering::SeqCst));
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
        // Working-copy views (including `show .` / `diff -c .`) list
        // untracked paths. A fixed commit or PR does not.
        let untracked_tool = match &spec {
            CaptureSpec::Live { tool, .. } => Some(*tool),
            CaptureSpec::Commit { tool, .. } if spec.is_live() => Some(*tool),
            CaptureSpec::Commit { .. } => None,
            CaptureSpec::Fixed { .. } => None,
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
        if let Some(output) = cache.resolve(diff, untracked, force_send) {
            if tx.send(output).await.is_err() {
                return;
            }
            force_send = false;
        }
        if live {
            tokio::select! {
                () = tokio::time::sleep(interval) => {}
                () = refresh.notified() => {
                    force_send = true;
                }
            }
        } else {
            // Commit mode: wait for an explicit refresh only.
            refresh.notified().await;
            force_send = true;
        }
    }
}
