//! Cooperative cancellation shared by every layer of the Glowroot ingest.
//!
//! A [`CancellationToken`] is the signal and [`cancellable`] is the one place a
//! future is raced against it. Dropping the losing future is what actually
//! stops the work (an HTTP request aborts, a sleep ends), so everything run
//! under `cancellable` must be safe to drop at any `.await`.

use std::future::Future;

use tokio_util::sync::CancellationToken;

/// The caller asked us to stop. Not a failure of the work itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("cancelled")]
pub struct Cancelled;

/// Run `work` unless `token` fires first, in which case `work` is dropped.
///
/// `biased` makes cancellation win when both are ready, so a cancelled run
/// never starts one more request just because it happened to be polled first.
pub async fn cancellable<F: Future>(
    token: &CancellationToken,
    work: F,
) -> Result<F::Output, Cancelled> {
    tokio::select! {
        biased;
        _ = token.cancelled() => Err(Cancelled),
        output = work => Ok(output),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::pending;

    #[tokio::test]
    async fn finished_work_is_returned() {
        let token = CancellationToken::new();
        assert_eq!(cancellable(&token, async { 7 }).await, Ok(7));
    }

    #[tokio::test]
    async fn an_already_cancelled_token_wins_over_ready_work() {
        let token = CancellationToken::new();
        token.cancel();
        assert_eq!(cancellable(&token, async { 7 }).await, Err(Cancelled));
    }

    #[tokio::test]
    async fn cancelling_a_pending_future_ends_it() {
        let token = CancellationToken::new();
        let trigger = token.clone();
        tokio::spawn(async move { trigger.cancel() });
        assert_eq!(cancellable(&token, pending::<()>()).await, Err(Cancelled));
    }
}
