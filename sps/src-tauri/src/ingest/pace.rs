//! How hard one run leans on the collector.
//!
//! Every request of a run passes through the same [`Pacer`]: at most `limit`
//! in flight, no faster than the requests-per-second cap, and nobody at all
//! while the collector has asked us to back off. An overload answer (HTTP 503
//! or 429, or Central's Cassandra throttling) pauses every worker and halves
//! `limit`; it then grows back by one after every `limit` successes, up to the
//! run's `workers`.

use std::pin::pin;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::Notify;
use tokio::time::{Instant, sleep_until};

/// How long everyone waits after an overload when the collector does not say.
pub const DEFAULT_PAUSE: Duration = Duration::from_secs(2);
/// The longest pause a `Retry-After` can impose.
pub const MAX_PAUSE: Duration = Duration::from_secs(60);

#[derive(Debug)]
pub struct Pacer {
    max: usize,
    /// time between two request starts; None = no rate cap
    interval: Option<Duration>,
    state: Mutex<State>,
    changed: Notify,
}

#[derive(Debug)]
struct State {
    limit: usize,
    in_flight: usize,
    successes: usize,
    paused_until: Option<Instant>,
    next_slot: Instant,
}

/// Leave to send one request. Dropping it, done or cancelled, frees the slot.
pub struct Pass<'a> {
    pacer: &'a Pacer,
}

impl Drop for Pass<'_> {
    fn drop(&mut self) {
        self.pacer.state().in_flight -= 1;
        self.pacer.changed.notify_waiters();
    }
}

impl Pacer {
    pub fn new(max_in_flight: usize, requests_per_second: Option<u32>) -> Self {
        let max = max_in_flight.max(1);
        Self {
            max,
            interval: requests_per_second
                .filter(|rate| *rate > 0)
                .map(|rate| Duration::from_secs(1) / rate),
            state: Mutex::new(State {
                limit: max,
                in_flight: 0,
                successes: 0,
                paused_until: None,
                next_slot: Instant::now(),
            }),
            changed: Notify::new(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The current cap on requests in flight.
    pub fn limit(&self) -> usize {
        self.state().limit
    }

    /// Wait for leave to send. Cancel-safe: dropping the future while it waits
    /// takes nothing, and a pass dropped while it waits for its rate slot
    /// frees its place.
    pub async fn acquire(&self) -> Pass<'_> {
        loop {
            // registered before looking, so a release in between is not missed
            let mut released = pin!(self.changed.notified());
            released.as_mut().enable();

            let now = Instant::now();
            let (pass, slot, paused) = {
                let mut state = self.state();
                match state.paused_until {
                    Some(until) if until > now => (None, None, Some(until)),
                    _ if state.in_flight >= state.limit => (None, None, None),
                    _ => {
                        let slot = state.next_slot.max(now);
                        if let Some(interval) = self.interval {
                            state.next_slot = slot + interval;
                        }
                        state.in_flight += 1;
                        (Some(Pass { pacer: self }), Some(slot), None)
                    }
                }
            };

            if let Some(pass) = pass {
                if let Some(slot) = slot.filter(|slot| *slot > now) {
                    sleep_until(slot).await;
                }
                return pass;
            }
            match paused {
                Some(until) => sleep_until(until).await,
                None => released.await,
            }
        }
    }

    /// A request went through: after `limit` of them in a row, allow one more
    /// in flight.
    pub fn succeeded(&self) {
        let mut state = self.state();
        state.successes += 1;
        if state.successes >= state.limit && state.limit < self.max {
            state.limit += 1;
            state.successes = 0;
            drop(state);
            self.changed.notify_waiters();
        }
    }

    /// The collector is overloaded: everyone pauses, and the first overload of
    /// a pause halves the requests in flight (later ones in the same pause are
    /// the same congestion, not a new one).
    pub fn overloaded(&self, retry_after: Option<Duration>) {
        let pause = retry_after.unwrap_or(DEFAULT_PAUSE).min(MAX_PAUSE);
        let now = Instant::now();
        let mut state = self.state();
        if state.paused_until.is_none_or(|until| until <= now) {
            state.limit = (state.limit / 2).max(1);
        }
        state.successes = 0;
        let until = now + pause;
        state.paused_until = Some(state.paused_until.map_or(until, |old| old.max(until)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn never_more_in_flight_than_the_limit() {
        let pacer = Arc::new(Pacer::new(3, None));
        let (now, peak) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let tasks: Vec<_> = (0..20)
            .map(|_| {
                let (pacer, now, peak) = (pacer.clone(), now.clone(), peak.clone());
                tokio::spawn(async move {
                    let _pass = pacer.acquire().await;
                    let inside = now.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(inside, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    now.fetch_sub(1, Ordering::SeqCst);
                })
            })
            .collect();
        for task in tasks {
            task.await.unwrap();
        }
        assert_eq!(peak.load(Ordering::SeqCst), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn the_rate_cap_spaces_requests_out() {
        let pacer = Pacer::new(10, Some(10));
        let start = Instant::now();
        for _ in 0..5 {
            drop(pacer.acquire().await);
        }
        // the first goes at once, the next four 100 ms apart
        assert!(start.elapsed() >= Duration::from_millis(400));
        assert!(start.elapsed() < Duration::from_millis(500));
    }

    #[tokio::test(start_paused = true)]
    async fn an_overload_pauses_everyone_and_halves_the_limit_once() {
        let pacer = Pacer::new(8, None);
        pacer.overloaded(None);
        pacer.overloaded(None);
        assert_eq!(pacer.limit(), 4, "two overloads in one pause halve once");

        let start = Instant::now();
        drop(pacer.acquire().await);
        assert!(start.elapsed() >= DEFAULT_PAUSE);
    }

    #[tokio::test(start_paused = true)]
    async fn retry_after_sets_the_pause_but_never_beyond_a_minute() {
        let pacer = Pacer::new(4, None);
        pacer.overloaded(Some(Duration::from_secs(5)));
        let start = Instant::now();
        drop(pacer.acquire().await);
        assert!(start.elapsed() >= Duration::from_secs(5));

        pacer.overloaded(Some(Duration::from_secs(3600)));
        let start = Instant::now();
        drop(pacer.acquire().await);
        assert!(start.elapsed() <= MAX_PAUSE + Duration::from_millis(1));
    }

    #[test]
    fn successes_grow_the_limit_back_one_at_a_time_up_to_the_workers() {
        let pacer = Pacer::new(4, None);
        pacer.overloaded(None);
        assert_eq!(pacer.limit(), 2);
        pacer.succeeded();
        pacer.succeeded();
        assert_eq!(pacer.limit(), 3);
        for _ in 0..20 {
            pacer.succeeded();
        }
        assert_eq!(pacer.limit(), 4);
    }
}
