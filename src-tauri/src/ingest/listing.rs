//! Finding the traces to fetch, newest first.
//!
//! Glowroot's points endpoint has no offset, and when more traces match than
//! the page `limit` it keeps the slowest ones and sets `limitExceeded`: the
//! fastest were dropped, not the oldest. So a window that overflows is split
//! in half until every piece fits. Pieces are visited newest first, which
//! makes "stop once enough are found" yield the newest traces, and a huge
//! window never lists more than the cap needs.

use std::future::Future;

use tokio_util::sync::CancellationToken;

use super::cancel::cancellable;
use super::error::Result;
use super::types::{TracePoint, TraceSummary};

/// A window narrower than this cannot be split; if it still overflows its
/// page, the page is kept and the truncation is reported.
pub const MIN_SPLIT_MS: u64 = 1_000;

/// Inclusive bounds in epoch milliseconds, like Glowroot's `from` and `to`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub from: u64,
    pub to: u64,
}

impl Window {
    /// The older and the newer half, disjoint and together the whole window.
    pub fn split(self) -> Option<(Window, Window)> {
        if self.to.saturating_sub(self.from) < MIN_SPLIT_MS {
            return None;
        }
        let middle = self.from + (self.to - self.from) / 2;
        Some((
            Window {
                from: self.from,
                to: middle,
            },
            Window {
                from: middle + 1,
                to: self.to,
            },
        ))
    }
}

#[derive(Debug, Default)]
pub struct Listing {
    /// Complete pages only, newest windows first; within a page by capture time.
    pub points: Vec<TracePoint>,
    /// Windows too narrow to split that still overflowed their page.
    pub truncated: Vec<Window>,
}

/// List the points in `window` until `want` of them pass `keep`.
///
/// `fetch` asks for one page; it is dropped if `cancel` fires first, so this
/// is cancel-safe whatever it does. `on_found` gets the running count after
/// each page that added points. Partial points are ignored: those traces are
/// still changing.
pub async fn list<Page>(
    window: Window,
    want: usize,
    fetch: impl Fn(Window) -> Page,
    keep: impl Fn(&TracePoint) -> bool,
    mut on_found: impl FnMut(usize),
    cancel: &CancellationToken,
) -> Result<Listing>
where
    Page: Future<Output = Result<TraceSummary>>,
{
    let mut listing = Listing::default();
    // the newer half is pushed last, so it is popped, and listed, first
    let mut pending = vec![window];

    while let Some(next) = pending.pop() {
        if listing.points.len() >= want {
            break;
        }
        let page = cancellable(cancel, fetch(next)).await??;

        if page.limit_exceeded {
            if let Some((older, newer)) = next.split() {
                pending.push(older);
                pending.push(newer);
                continue;
            }
            listing.truncated.push(next);
        }

        let before = listing.points.len();
        listing.points.extend(
            page.normal_points
                .into_iter()
                .chain(page.error_points)
                .filter(|point| keep(point)),
        );
        if listing.points.len() != before {
            on_found(listing.points.len());
        }
    }
    Ok(listing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::collections::HashSet;

    /// A collector holding `(capture time, duration, trace id)` triples that
    /// answers like the real one: the slowest `limit` points of the window,
    /// listed by capture time, with `limitExceeded` when it had to drop some.
    struct Fake(Vec<(u64, f64, String)>);

    impl Fake {
        /// One point per second, with durations that do not follow the time.
        fn spread(count: u64) -> Self {
            Self(
                (0..count)
                    .map(|i| (i * 1_000, ((i * 37) % 100) as f64 + 1.0, format!("t{i}")))
                    .collect(),
            )
        }

        fn page(&self, window: Window, limit: usize) -> TraceSummary {
            let mut inside: Vec<_> = self
                .0
                .iter()
                .filter(|p| p.0 >= window.from && p.0 <= window.to)
                .collect();
            let limit_exceeded = inside.len() > limit;
            inside.sort_by(|a, b| b.1.total_cmp(&a.1));
            inside.truncate(limit);
            inside.sort_by_key(|p| p.0);
            TraceSummary {
                normal_points: inside
                    .iter()
                    .map(|p| TracePoint(p.0, p.1, "agent".into(), p.2.clone(), false))
                    .collect(),
                error_points: vec![],
                partial_points: vec![],
                limit_exceeded,
                expired: false,
            }
        }
    }

    fn ids(listing: &Listing) -> HashSet<&str> {
        listing.points.iter().map(|p| p.get_trace_id()).collect()
    }

    #[tokio::test]
    async fn finds_every_point_even_though_each_page_drops_the_fastest() {
        let fake = &Fake::spread(400);
        let listing = list(
            Window {
                from: 0,
                to: 400_000,
            },
            usize::MAX,
            |w| async move { Ok(fake.page(w, 50)) },
            |_| true,
            |_| {},
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(listing.points.len(), 400);
        assert_eq!(ids(&listing).len(), 400);
        assert!(listing.truncated.is_empty());
    }

    #[tokio::test]
    async fn stops_after_the_newest_windows_once_enough_are_found() {
        let fake = &Fake::spread(400);
        let calls = &Cell::new(0);
        let listing = list(
            Window {
                from: 0,
                to: 400_000,
            },
            60,
            |w| async move {
                calls.set(calls.get() + 1);
                Ok(fake.page(w, 50))
            },
            |_| true,
            |_| {},
            &CancellationToken::new(),
        )
        .await
        .unwrap();

        assert!(listing.points.len() >= 60);
        assert!(
            ids(&listing).contains("t399"),
            "the newest trace must be listed"
        );
        assert!(!ids(&listing).contains("t0"), "the oldest must be left out");

        let all_calls = &Cell::new(0);
        list(
            Window {
                from: 0,
                to: 400_000,
            },
            usize::MAX,
            |w| async move {
                all_calls.set(all_calls.get() + 1);
                Ok(fake.page(w, 50))
            },
            |_| true,
            |_| {},
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert!(
            calls.get() < all_calls.get(),
            "{} vs {}",
            calls.get(),
            all_calls.get()
        );
    }

    #[tokio::test]
    async fn reports_a_window_it_cannot_split_and_keeps_its_page() {
        let fake = &Fake(
            (0..100)
                .map(|i| (5_000, i as f64, format!("t{i}")))
                .collect(),
        );
        let listing = list(
            Window {
                from: 0,
                to: 10_000,
            },
            usize::MAX,
            |w| async move { Ok(fake.page(w, 10)) },
            |_| true,
            |_| {},
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(listing.points.len(), 10);
        assert_eq!(listing.truncated.len(), 1);
        let hole = listing.truncated[0];
        assert!(hole.from <= 5_000 && 5_000 <= hole.to && hole.to - hole.from < MIN_SPLIT_MS);
    }

    #[tokio::test]
    async fn only_points_that_pass_the_filter_count_towards_the_cap() {
        let fake = &Fake::spread(100);
        let listing = list(
            Window {
                from: 0,
                to: 100_000,
            },
            10,
            |w| async move { Ok(fake.page(w, 20)) },
            |p| p.get_capture_time() / 1_000 % 2 == 0,
            |_| {},
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert!(listing.points.len() >= 10);
        assert!(
            listing
                .points
                .iter()
                .all(|p| p.get_capture_time() / 1_000 % 2 == 0)
        );
    }

    #[tokio::test]
    async fn a_cancelled_listing_stops_without_asking() {
        let fake = &Fake::spread(10);
        let token = CancellationToken::new();
        token.cancel();
        let outcome = list(
            Window {
                from: 0,
                to: 10_000,
            },
            usize::MAX,
            |w| async move { Ok(fake.page(w, 50)) },
            |_| true,
            |_| {},
            &token,
        )
        .await;
        assert!(outcome.unwrap_err().is_cancelled());
    }

    #[test]
    fn a_window_splits_into_disjoint_halves_until_it_is_narrow() {
        let (older, newer) = Window { from: 0, to: 4_000 }.split().unwrap();
        assert_eq!(
            (older.from, older.to, newer.from, newer.to),
            (0, 2_000, 2_001, 4_000)
        );
        assert!(Window { from: 0, to: 999 }.split().is_none());
    }
}
