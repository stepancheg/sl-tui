use std::future;
use std::sync::Arc;

use tokio::sync::Notify;

/// Sending half of a one-shot-coalescing wake signal.
pub(crate) struct NotifyTx {
    notify: Arc<Notify>,
}

/// Receiving half of a one-shot-coalescing wake signal.
pub(crate) struct NotifyRx {
    notify: Arc<Notify>,
}

impl NotifyTx {
    /// A notify with no waiter is stored, so the next `notified` returns at once.
    /// Further notifies while one is already stored are coalesced.
    pub(crate) fn pair() -> (NotifyTx, NotifyRx) {
        let notify = Arc::new(Notify::new());
        (
            NotifyTx {
                notify: Arc::clone(&notify),
            },
            NotifyRx { notify },
        )
    }

    pub(crate) fn notify_one(&self) {
        self.notify.notify_one();
    }
}

impl NotifyRx {
    pub(crate) async fn notified(&self) {
        self.notify.notified().await;
    }

    /// Consume a stored wake permit if one is already pending, without
    /// waiting when none is stored.
    pub(crate) async fn clear(&self) {
        tokio::select! {
            biased;
            () = self.notify.notified() => {}
            () = future::ready(()) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use crate::util::notify_pair::NotifyTx;

    #[tokio::test(flavor = "current_thread")]
    async fn test_clear_consumes_stored_permit_only() {
        let (tx, rx) = NotifyTx::pair();
        // Clearing with no permit returns immediately.
        rx.clear().await;

        // A stored permit is consumed by `clear`.
        tx.notify_one();
        rx.clear().await;
        let timed_out = tokio::time::timeout(Duration::from_millis(20), rx.notified()).await;
        assert_eq!(true, timed_out.is_err());

        // A notify sent after `clear` still wakes `notified`.
        tx.notify_one();
        let woke = tokio::time::timeout(Duration::from_millis(100), rx.notified()).await;
        assert_eq!(true, woke.is_ok());
    }
}
