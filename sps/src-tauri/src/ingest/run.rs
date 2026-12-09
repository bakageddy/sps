//! One ingest run, end to end: list the traces newest first, fetch them with
//! at most `workers` requests in flight, and hand them to a single writer.
//!
//! The writer is the only thing that emits progress and problems, so the
//! numbers have one source and arrive in order. Cancelling stops the fetching,
//! lets the writer commit what is already queued, and ends the run as
//! `cancelled`, so the stored count always equals what is in the database.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::stream::{self, StreamExt, TryStreamExt};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::warn;

use super::cancel::{Cancelled, cancellable};
use super::client::GlowrootClient;
use super::error::{Error, Result};
use super::events::{Event, EventSink, Finished, Listed, Listing, Problem, Progress};
use super::fetch::{Fetched, Parts, TextCache, fetch_trace};
use super::glowroot as api;
use super::listing::{self, Window};
use super::pace::Pacer;
use super::trace::FetchedTrace;
use super::types::{
    Family, IngestConfig, IngestMode, ListedPoint, PointQuery, RunOutcome, TracePoint,
};
use crate::store::{self, Store, tables::Tables};

/// Points asked for per listing request; a window with more is split.
pub const PAGE_LIMIT: u64 = 5_000;
/// The most traces one transaction writes.
const WRITE_BATCH: usize = 100;
/// Problems emitted one by one; later ones only count towards `failed`.
const MAX_PROBLEMS: u64 = 200;
/// A run gives up when this many traces in a row fail: the collector is
/// unreachable or broken, and every further trace would wait out its retries.
const GIVE_UP_AFTER: u32 = 25;
/// A run stops when this many traces in a row failed because the collector
/// is overloaded even after backing off: pressing on is how a client gets
/// blocked.
const OVERLOADED_GIVE_UP: u32 = 3;
/// Listing pages are the heaviest requests, so at most this many at once,
/// whatever `workers` says.
const LISTING_IN_FLIGHT: usize = 2;
/// Progress and listing events are coalesced to about five a second.
const EVENT_INTERVAL: Duration = Duration::from_millis(200);

pub struct RunContext {
    pub run_id: u64,
    pub client: GlowrootClient,
    pub store: Store,
    pub config: IngestConfig,
    pub sink: Arc<dyn EventSink>,
    pub cancel: CancellationToken,
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as u64)
}

/// Run to the end and report how it went. Never fails: whatever went wrong is
/// the outcome. The run row is finalised and `finished` emitted exactly once.
pub async fn run(ctx: &RunContext) -> Finished {
    let started = Instant::now();
    let counters = Arc::new(Counters::default());
    let result = execute(ctx, &counters).await;

    let (outcome, message) = match &result {
        Ok(()) => (RunOutcome::Completed, None),
        Err(error) if error.is_cancelled() => (RunOutcome::Cancelled, None),
        Err(error) => (RunOutcome::Failed, Some(error.to_string())),
    };
    let finished = Finished {
        run_id: ctx.run_id,
        outcome,
        total: counters.total.load(Relaxed),
        stored: counters.stored.load(Relaxed),
        failed: counters.failed.load(Relaxed),
        elapsed_ms: started.elapsed().as_millis() as u64,
        message,
    };

    let record = finished.clone();
    let saved = blocking(&ctx.store, move |cnx| {
        store::glowroot::finish_run(
            cnx,
            record.run_id,
            now_ms(),
            record.outcome,
            record.stored,
            record.failed,
            record.message.as_deref(),
        )
    })
    .await;
    if let Err(error) = saved {
        warn!("could not record the end of run {}: {error}", ctx.run_id);
    }
    ctx.sink.emit(Event::Finished(finished.clone()));
    finished
}

/// What a single-trace fetch stored.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SingleTrace {
    pub agent_id: String,
    pub trace_id: String,
    pub entries: usize,
    pub queries: usize,
    pub profiles: usize,
    pub query_texts: usize,
}

/// Fetch one trace with everything it has and store it, replacing an earlier
/// copy. Its `run_id` is 0: it belongs to no run. None when the collector no
/// longer has the trace.
pub async fn fetch_one(
    client: &GlowrootClient,
    store: &Store,
    agent_id: &str,
    trace_id: &str,
    check_live_traces: bool,
    cancel: &CancellationToken,
) -> Result<Option<SingleTrace>> {
    let point = TracePoint(
        0,
        0.0,
        agent_id.to_owned(),
        trace_id.to_owned(),
        check_live_traces,
    );
    let texts = TextCache::default();
    let trace = match fetch_trace(client, &point, Parts::ALL, &texts, cancel).await? {
        Fetched::Trace(trace) => *trace,
        Fetched::Expired => return Ok(None),
    };
    let summary = SingleTrace {
        agent_id: agent_id.to_owned(),
        trace_id: trace_id.to_owned(),
        entries: trace.entries.len(),
        queries: trace.queries.len(),
        profiles: usize::from(trace.main_profile.is_some())
            + usize::from(trace.aux_profile.is_some()),
        query_texts: trace.texts.len(),
    };
    blocking(store, move |cnx| {
        let mut known = store::glowroot::known_text_keys(cnx)?;
        let key = store::glowroot::next_trace_key(cnx)?;
        store::glowroot::write_batch(cnx, 0, key, &[trace], true, &mut known)
    })
    .await?;
    Ok(Some(summary))
}

async fn execute(ctx: &RunContext, counters: &Arc<Counters>) -> Result<()> {
    let config = &ctx.config;
    // points are always de-duplicated; traces only when skipping what is stored
    let points_mode = config.mode == IngestMode::Points;
    let existing = if config.skip_existing || points_mode {
        let (from, to) = (config.from, config.to);
        let table = if points_mode {
            Tables::GlowrootPoints
        } else {
            Tables::GlowrootTraces
        };
        blocking(&ctx.store, move |cnx| {
            store::glowroot::existing_ids(cnx, table, from, to)
        })
        .await?
    } else {
        HashSet::new()
    };

    // every request of this run, listing included, shares one pacer
    let pacer = Pacer::new(workers(config), config.requests_per_second);
    let client = ctx.client.clone().with_pacer(Arc::new(pacer));

    let plan = plan(ctx, &client, &existing).await?;
    let total = plan.points.len() as u64;
    counters.total.store(total, Relaxed);
    let run_id = ctx.run_id;
    blocking(&ctx.store, move |cnx| {
        store::glowroot::set_total(cnx, run_id, total)
    })
    .await?;
    ctx.sink.emit(Event::Listed(Listed {
        run_id,
        total,
        skipped_existing: plan.skipped,
        capped: plan.capped,
    }));
    if plan.points.is_empty() {
        return Ok(());
    }
    if points_mode {
        // nothing to fetch: the points are the result
        let stored = plan.points.len() as u64;
        blocking(&ctx.store, move |cnx| {
            store::glowroot::write_points(cnx, run_id, &plan.points)
        })
        .await?;
        counters.fetched.store(stored, Relaxed);
        counters.stored.store(stored, Relaxed);
        ctx.sink.emit(Event::Progress(counters.progress(run_id)));
        return Ok(());
    }

    let (tx, rx) = mpsc::channel::<Msg>(workers(config) * 2);
    let writer = tokio::task::spawn_blocking({
        let store = ctx.store.clone();
        let sink = ctx.sink.clone();
        let counters = counters.clone();
        let replace = !config.skip_existing;
        move || write_loop(&store, run_id, rx, replace, &counters, sink.as_ref())
    });
    let points = plan.points.into_iter().map(|listed| listed.point).collect();
    let fetched = fetch_all(ctx, &client, points, tx, counters).await;
    let written = writer
        .await
        .map_err(|error| Error::Task(error.to_string()))?;

    // a writer that failed is the root cause; the fetch loop only saw its channel close
    match (fetched, written) {
        (_, Err(error)) | (Err(error), Ok(())) => Err(error),
        (Ok(()), Ok(())) => Ok(()),
    }
}

fn workers(config: &IngestConfig) -> usize {
    config.workers.clamp(1, 32) as usize
}

struct Plan {
    /// newest first, one per trace, at most `max_traces`
    points: Vec<ListedPoint>,
    skipped: u64,
    capped: bool,
}

/// Find the traces to fetch: list every type and family, newest windows first,
/// until each has enough; then merge, de-duplicate and cut to the cap.
async fn plan(
    ctx: &RunContext,
    client: &GlowrootClient,
    existing: &HashSet<(String, String)>,
) -> Result<Plan> {
    let config = &ctx.config;
    let window = Window {
        from: config.from,
        to: config.to,
    };
    let want = usize::try_from(config.max_traces).unwrap_or(usize::MAX);

    let families: Vec<Family> = [(config.slow, Family::Slow), (config.error, Family::Error)]
        .into_iter()
        .filter_map(|(enabled, family)| enabled.then_some(family))
        .collect();
    // owned items: a stream closure taking a reference makes the run's future
    // unprovably `Send` in a spawned task (a known rustc limitation)
    let jobs: Vec<(Family, String)> = config
        .transaction_types
        .iter()
        .flat_map(|ty| families.iter().map(move |family| (*family, ty.clone())))
        .collect();

    // a set, not a count: a trace that is slow and errored is listed by both
    // families, and must be counted as skipped once
    let skipped: Mutex<HashSet<(String, String)>> = Mutex::default();
    let found = AtomicU64::new(0);
    let throttle = Throttle::new(EVENT_INTERVAL);
    let (skipped, found, throttle) = (&skipped, &found, &throttle);

    let listings: Vec<(Family, String, listing::Listing)> = stream::iter(jobs)
        .map(|(family, ty): (Family, String)| async move {
            let transaction_type = ty.as_str();
            let mut reported = 0;
            let listing = listing::list(
                window,
                want,
                |page: Window| async move {
                    let query = PointQuery::new(
                        config,
                        family,
                        transaction_type,
                        page.from,
                        page.to,
                        PAGE_LIMIT,
                    );
                    api::points(client, family, &query, &ctx.cancel).await
                },
                |point| {
                    let key = (
                        point.get_agent_id().to_owned(),
                        point.get_trace_id().to_owned(),
                    );
                    let known = existing.contains(&key);
                    if known {
                        skipped
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .insert(key);
                    }
                    !known
                },
                |count| {
                    let added = (count - reported) as u64;
                    reported = count;
                    let total = found.fetch_add(added, Relaxed) + added;
                    if throttle.ready() {
                        ctx.sink.emit(Event::Listing(Listing {
                            run_id: ctx.run_id,
                            found: total,
                        }));
                    }
                },
                &ctx.cancel,
            )
            .await?;
            Ok::<_, Error>((family, ty, listing))
        })
        .buffer_unordered(workers(config).min(LISTING_IN_FLIGHT))
        .try_collect()
        .await?;

    for hole in listings
        .iter()
        .flat_map(|(_, _, listing)| &listing.truncated)
    {
        ctx.sink.emit(Event::Problem(Problem {
            run_id: ctx.run_id,
            agent_id: config.agent_rollup_id.clone(),
            trace_id: None,
            message: format!(
                "Traces captured between {} and {} (ms since the epoch) are listed incompletely: \
                 more than a page of them fall into one second, so the fastest are missing",
                hole.from, hole.to
            ),
        }));
    }

    // one per trace; a trace listed in both families keeps both flags
    let mut merged: HashMap<(String, String), ListedPoint> = HashMap::new();
    for (family, transaction_type, listing) in listings {
        for point in listing.points {
            let key = (
                point.get_agent_id().to_owned(),
                point.get_trace_id().to_owned(),
            );
            let listed = merged.entry(key).or_insert_with(|| ListedPoint {
                point,
                transaction_type: transaction_type.clone(),
                slow: false,
                error: false,
            });
            match family {
                Family::Slow => listed.slow = true,
                Family::Error => listed.error = true,
            }
        }
    }
    let mut points: Vec<ListedPoint> = merged.into_values().collect();
    points.sort_by_key(|listed| std::cmp::Reverse(listed.point.get_capture_time()));
    let capped = points.len() > want;
    points.truncate(want);

    Ok(Plan {
        points,
        skipped: skipped.lock().unwrap_or_else(PoisonError::into_inner).len() as u64,
        capped,
    })
}

/// What fetching hands to the writer.
enum Msg {
    Trace(Box<FetchedTrace>),
    Problem {
        agent_id: String,
        trace_id: String,
        message: String,
    },
}

/// Fetch every point with at most `workers` requests in flight. Dropping the
/// stream, on cancellation or on a fatal error, drops the requests in flight.
async fn fetch_all(
    ctx: &RunContext,
    client: &GlowrootClient,
    points: Vec<TracePoint>,
    tx: mpsc::Sender<Msg>,
    counters: &Counters,
) -> Result<()> {
    let parts = Parts::from(&ctx.config);
    let texts = TextCache::default();
    let texts = &texts;

    let mut fetching = stream::iter(points)
        .map(|point: TracePoint| async move {
            counters.in_flight.fetch_add(1, Relaxed);
            let fetched = fetch_trace(client, &point, parts, texts, &ctx.cancel).await;
            counters.in_flight.fetch_sub(1, Relaxed);
            (point, fetched)
        })
        .buffer_unordered(workers(&ctx.config));

    let mut in_a_row = 0;
    let mut overloaded_in_a_row = 0;
    loop {
        let next = tokio::select! {
            biased;
            _ = ctx.cancel.cancelled() => return Err(Cancelled.into()),
            next = fetching.next() => next,
        };
        let Some((point, fetched)) = next else {
            return Ok(());
        };
        counters.fetched.fetch_add(1, Relaxed);

        let message = match fetched {
            Ok(Fetched::Trace(trace)) => {
                in_a_row = 0;
                overloaded_in_a_row = 0;
                send(&tx, Msg::Trace(trace), &ctx.cancel).await?;
                continue;
            }
            Ok(Fetched::Expired) => "The trace expired before it could be fetched".to_owned(),
            // the session is gone: every further request would fail the same way
            Err(error) if error.is_cancelled() || error.is_unauthorized() => return Err(error),
            Err(error) if error.is_overload() => {
                overloaded_in_a_row += 1;
                if overloaded_in_a_row >= OVERLOADED_GIVE_UP {
                    return Err(Error::Task(format!(
                        "Stopped: the collector kept refusing requests after backing off \
                         ({error}). Try again later, with fewer workers or a lower rate"
                    )));
                }
                error.to_string()
            }
            Err(error) => {
                overloaded_in_a_row = 0;
                in_a_row += 1;
                if in_a_row >= GIVE_UP_AFTER {
                    return Err(Error::Task(format!(
                        "Gave up after {in_a_row} traces in a row failed, the last: {error}"
                    )));
                }
                error.to_string()
            }
        };
        counters.failed.fetch_add(1, Relaxed);
        let problem = Msg::Problem {
            agent_id: point.get_agent_id().to_owned(),
            trace_id: point.get_trace_id().to_owned(),
            message,
        };
        send(&tx, problem, &ctx.cancel).await?;
    }
}

async fn send(tx: &mpsc::Sender<Msg>, msg: Msg, cancel: &CancellationToken) -> Result<()> {
    cancellable(cancel, tx.send(msg))
        .await?
        .map_err(|_| Error::Task("the writer stopped".to_owned()))
}

/// The single writer, on a blocking thread: batches whatever is queued into
/// one transaction, counts a trace as stored only once committed, and emits
/// the problems and the throttled progress. Ends when every sender is gone,
/// after committing what was queued.
fn write_loop(
    store: &Store,
    run_id: u64,
    mut rx: mpsc::Receiver<Msg>,
    replace: bool,
    counters: &Counters,
    sink: &dyn EventSink,
) -> Result<()> {
    let cnx = store.get()?;
    let mut known_texts = store::glowroot::known_text_keys(&cnx)?;
    let mut next_key = store::glowroot::next_trace_key(&cnx)?;
    let throttle = Throttle::new(EVENT_INTERVAL);
    let mut problems = 0;
    let mut batch: Vec<FetchedTrace> = Vec::with_capacity(WRITE_BATCH);

    while let Some(first) = rx.blocking_recv() {
        let mut next = Some(first);
        while let Some(msg) = next.take() {
            match msg {
                Msg::Trace(trace) => batch.push(*trace),
                Msg::Problem {
                    agent_id,
                    trace_id,
                    message,
                } => {
                    problems += 1;
                    if problems <= MAX_PROBLEMS {
                        sink.emit(Event::Problem(Problem {
                            run_id,
                            agent_id,
                            trace_id: Some(trace_id),
                            message,
                        }));
                    }
                }
            }
            if batch.len() < WRITE_BATCH {
                next = rx.try_recv().ok();
            }
        }

        if !batch.is_empty() {
            store::glowroot::write_batch(
                &cnx,
                run_id,
                next_key,
                &batch,
                replace,
                &mut known_texts,
            )?;
            next_key += batch.len() as u64;
            counters.stored.fetch_add(batch.len() as u64, Relaxed);
            batch.clear();
        }
        if throttle.ready() {
            sink.emit(Event::Progress(counters.progress(run_id)));
        }
    }
    sink.emit(Event::Progress(counters.progress(run_id)));
    Ok(())
}

/// Run `work` against the database on a blocking thread.
async fn blocking<T, F>(store: &Store, work: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce(&duckdb::Connection) -> std::result::Result<T, store::error::Error> + Send + 'static,
{
    let store = store.clone();
    tokio::task::spawn_blocking(move || {
        let cnx = store.get()?;
        work(&cnx)
    })
    .await
    .map_err(|error| Error::Task(error.to_string()))?
    .map_err(Error::from)
}

#[derive(Default)]
struct Counters {
    total: AtomicU64,
    fetched: AtomicU64,
    stored: AtomicU64,
    failed: AtomicU64,
    in_flight: AtomicU64,
}

impl Counters {
    fn progress(&self, run_id: u64) -> Progress {
        Progress {
            run_id,
            fetched: self.fetched.load(Relaxed),
            stored: self.stored.load(Relaxed),
            failed: self.failed.load(Relaxed),
            in_flight: self.in_flight.load(Relaxed),
        }
    }
}

/// Lets something through at most once per interval.
struct Throttle {
    every: Duration,
    last: Mutex<Option<Instant>>,
}

impl Throttle {
    fn new(every: Duration) -> Self {
        Self {
            every,
            last: Mutex::new(None),
        }
    }

    fn ready(&self) -> bool {
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        if last.is_none_or(|at| now.duration_since(at) >= self.every) {
            *last = Some(now);
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ingest::client::RetryPolicy;
    use crate::ingest::events::EventSink;
    use crate::store::tables::Tables;
    use reqwest::Url;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::path::Path;
    use std::sync::atomic::AtomicUsize;

    const TRACES: u64 = 12;
    const ENTRIES: &str = r#"{"entries":[{"startOffsetNanos":0,"durationNanos":9,"queryMessage":{"sharedQueryTextIndex":0,"prefix":"q: ","suffix":""}}],"sharedQueryTexts":[{"fullText":"select 1"}]}"#;
    const QUERIES: &str = r#"{"queries":[{"type":"SQL","sharedQueryTextIndex":0,"totalDurationNanos":5.0,"executionCount":1}],"sharedQueryTexts":[{"truncatedText":"select ","truncatedEndText":" 2","fullTextSha1":"abc123"}]}"#;
    /// As deep as a real stack: far past the 128 levels `serde_json` will parse.
    const PROFILE_DEPTH: usize = 300;

    fn deep_profile() -> String {
        let open = r#"{"stackTraceElement":"frame()","sampleCount":5,"childNodes":["#;
        format!(
            r#"{{"unfilteredSampleCount":5,"rootNodes":[{}{}]}}"#,
            open.repeat(PROFILE_DEPTH),
            "]}".repeat(PROFILE_DEPTH)
        )
    }
    const NPE: &str = r#"{"message":"java.lang.NullPointerException: boom","stackTrace":""}"#;

    // ---- a stand-in Glowroot: one thread per connection, every answer closes it

    type Answer = (u16, String);

    /// Keeps each connection open for further requests, as Glowroot does, and
    /// counts the connections it accepted.
    fn serve(handler: impl Fn(&str) -> Answer + Send + Sync + 'static) -> (Url, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let handler = Arc::new(handler);
        let accepted = Arc::new(AtomicUsize::new(0));
        let seen = accepted.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                seen.fetch_add(1, Relaxed);
                let handler = handler.clone();
                std::thread::spawn(move || {
                    let mut stream = stream;
                    while answer(&mut stream, &*handler) {}
                });
            }
        });
        (url, accepted)
    }

    /// One request; false once the client has closed the connection.
    fn answer(stream: &mut TcpStream, handler: &dyn Fn(&str) -> Answer) -> bool {
        let mut buffer = [0u8; 8192];
        let read = match stream.read(&mut buffer) {
            Ok(read) if read > 0 => read,
            _ => return false,
        };
        let head = String::from_utf8_lossy(&buffer[..read]);
        let target = head
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .unwrap_or("");
        let (status, body) = handler(target);
        let reply = format!(
            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(reply.as_bytes()).is_ok()
    }

    fn param<'a>(target: &'a str, key: &str) -> Option<&'a str> {
        let query = target.split_once('?')?.1;
        query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find_map(|(k, v)| (k == key).then_some(v))
    }

    fn capture_time(index: u64) -> u64 {
        10_000 + index * 1_000
    }

    fn points(target: &str) -> String {
        let from: u64 = param(target, "from").unwrap().parse().unwrap();
        let to: u64 = param(target, "to").unwrap().parse().unwrap();
        let rows: Vec<String> = (0..TRACES)
            .filter(|i| (from..=to).contains(&capture_time(*i)))
            .map(|i| format!(r#"[{},{}.5,"a","t{i}"]"#, capture_time(i), i + 1))
            .collect();
        format!(
            r#"{{"normalPoints":[{}],"errorPoints":[],"partialPoints":[]}}"#,
            rows.join(",")
        )
    }

    fn header(trace_id: &str) -> String {
        let index: u64 = trace_id.trim_start_matches('t').parse().unwrap();
        format!(
            r#"{{"agent":"a","startTime":1,"captureTime":{},"durationNanos":5000000000,"transactionType":"Web","transactionName":"/x","headline":"/x","entryCount":1,"queryCount":1,"mainThreadProfileSampleCount":5,"entriesExistence":"yes","queriesExistence":"yes","profileExistence":"yes"}}"#,
            capture_time(index)
        )
    }

    struct Collector {
        /// pause before answering a header, to make a run slow
        delay: Duration,
        /// an answer to give instead, by trace id
        fail: fn(&str) -> Option<Answer>,
        text_requests: Arc<AtomicUsize>,
        /// every request about one trace: header, parts and texts
        trace_requests: Arc<AtomicUsize>,
    }

    fn collector(behaviour: Collector) -> Url {
        collector_counting(behaviour).0
    }

    fn collector_counting(behaviour: Collector) -> (Url, Arc<AtomicUsize>) {
        serve(move |target| {
            let path = target.split('?').next().unwrap_or("");
            if path.starts_with("/backend/trace/") || path.ends_with("full-query-text") {
                behaviour.trace_requests.fetch_add(1, Relaxed);
            }
            match path {
                "/backend/transaction/points" => (200, points(target)),
                "/backend/error/points" => (
                    200,
                    r#"{"normalPoints":[],"errorPoints":[],"partialPoints":[]}"#.to_owned(),
                ),
                "/backend/trace/header" => {
                    std::thread::sleep(behaviour.delay);
                    let id = param(target, "trace-id").unwrap();
                    (behaviour.fail)(id).unwrap_or_else(|| (200, header(id)))
                }
                "/backend/trace/entries" => (200, ENTRIES.to_owned()),
                "/backend/trace/queries" => (200, QUERIES.to_owned()),
                "/backend/trace/main-thread-profile" => (200, deep_profile()),
                "/backend/transaction/full-query-text" => {
                    behaviour.text_requests.fetch_add(1, Relaxed);
                    (200, r#"{"fullText":"select 2"}"#.to_owned())
                }
                _ => (404, "nope".to_owned()),
            }
        })
    }

    fn healthy() -> Collector {
        Collector {
            delay: Duration::ZERO,
            fail: |_| None,
            text_requests: Arc::default(),
            trace_requests: Arc::default(),
        }
    }

    fn with_mode(mut config: IngestConfig, mode: IngestMode) -> IngestConfig {
        config.mode = mode;
        config
    }

    // ---- harness

    #[derive(Default)]
    struct Events(Mutex<Vec<Event>>);

    impl EventSink for Events {
        fn emit(&self, event: Event) {
            self.0.lock().unwrap().push(event);
        }
    }

    fn config(workers: u64, skip_existing: bool) -> IngestConfig {
        serde_json::from_value(serde_json::json!({
            "agentRollupId": "a", "transactionTypes": ["Web"], "transactionName": null,
            "slow": true, "error": false, "from": 0, "to": 100_000,
            "durationMillisLow": 0, "durationMillisHigh": null, "maxTraces": 100,
            "workers": workers, "entries": true, "queries": true, "profiles": true,
            "skipExisting": skip_existing, "headline": null, "user": null,
            "errorMessage": null, "attribute": null
        }))
        .unwrap()
    }

    fn store() -> Store {
        Store::init(None::<&Path>).unwrap()
    }

    async fn run_with(
        url: Url,
        store: &Store,
        config: IngestConfig,
        cancel: CancellationToken,
    ) -> (Finished, Vec<Event>) {
        let run_id = {
            let cnx = store.get().unwrap();
            store::glowroot::begin_run(&cnx, "http://test", "a", 1, "{}").unwrap()
        };
        let quick = RetryPolicy {
            max_attempts: 2,
            base_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(2),
        };
        let events = Arc::new(Events::default());
        let ctx = RunContext {
            run_id,
            client: GlowrootClient::new(url).unwrap().with_retry(quick),
            store: store.clone(),
            config,
            sink: events.clone(),
            cancel,
        };
        let finished = run(&ctx).await;
        let events = events.0.lock().unwrap().clone();
        (finished, events)
    }

    fn count(store: &Store, table: Tables) -> u64 {
        let cnx = store.get().unwrap();
        cnx.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }

    fn finished_events(events: &[Event]) -> usize {
        events
            .iter()
            .filter(|event| matches!(event, Event::Finished(_)))
            .count()
    }

    // ---- tests

    #[tokio::test]
    async fn a_run_stores_every_trace_and_reports_in_order() {
        let store = store();
        let url = collector(healthy());
        let (finished, events) =
            run_with(url, &store, config(3, true), CancellationToken::new()).await;

        assert_eq!(finished.outcome, RunOutcome::Completed);
        assert_eq!(
            (finished.total, finished.stored, finished.failed),
            (12, 12, 0)
        );
        assert_eq!(count(&store, Tables::GlowrootTraces), 12);
        assert_eq!(count(&store, Tables::GlowrootTraceEntries), 12);
        assert_eq!(count(&store, Tables::GlowrootTraceProfiles), 12);
        let kept: String = store
            .get()
            .unwrap()
            .query_row(
                "SELECT tree FROM glowroot_trace_profiles LIMIT 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            kept,
            deep_profile(),
            "a profile deeper than serde_json parses is kept whole"
        );

        assert_eq!(finished_events(&events), 1);
        assert!(matches!(events.last(), Some(Event::Finished(_))));
        let listed = events
            .iter()
            .position(|e| matches!(e, Event::Listed(l) if l.total == 12))
            .expect("a listed event");
        let first_progress = events
            .iter()
            .position(|e| matches!(e, Event::Progress(_)))
            .expect("a progress event");
        assert!(listed < first_progress);
        let last_progress = events
            .iter()
            .rev()
            .find_map(|e| match e {
                Event::Progress(p) => Some(p.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!((last_progress.stored, last_progress.failed), (12, 0));

        let recorded = store::glowroot::runs(&store.get().unwrap()).unwrap();
        assert_eq!(recorded[0].outcome, RunOutcome::Completed);
        assert_eq!((recorded[0].total, recorded[0].stored), (12, 12));
    }

    #[tokio::test]
    async fn a_run_reuses_its_connections() {
        let store = store();
        let (url, accepted) = collector_counting(healthy());
        let (finished, _) = run_with(url, &store, config(3, true), CancellationToken::new()).await;
        assert_eq!(finished.stored, 12);
        let opened = accepted.load(Relaxed);
        assert!(
            opened <= 4,
            "a run with 3 workers opened {opened} connections"
        );
    }

    #[tokio::test]
    async fn points_mode_lists_without_a_single_request_per_trace() {
        let store = store();
        let behaviour = healthy();
        let per_trace = behaviour.trace_requests.clone();
        let url = collector(behaviour);
        let points = with_mode(config(3, true), IngestMode::Points);
        let (finished, _) = run_with(url.clone(), &store, points, CancellationToken::new()).await;

        assert_eq!(finished.outcome, RunOutcome::Completed);
        assert_eq!((finished.total, finished.stored), (12, 12));
        assert_eq!(per_trace.load(Relaxed), 0);
        assert_eq!(count(&store, Tables::GlowrootPoints), 12);
        assert_eq!(count(&store, Tables::GlowrootTraces), 0);
        let (duration, slow): (u64, bool) = store
            .get()
            .unwrap()
            .query_row(
                "SELECT duration_nanos, slow FROM glowroot_points WHERE trace_id = 't0'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            (duration, slow),
            (1_500_000, true),
            "1.5 ms, from the slow family"
        );

        // listing again adds nothing, even when replacing is asked for
        let mut again = with_mode(config(3, false), IngestMode::Points);
        again.skip_existing = false;
        let (finished, _) = run_with(url, &store, again, CancellationToken::new()).await;
        assert_eq!(finished.stored, 0);
        assert_eq!(count(&store, Tables::GlowrootPoints), 12);
    }

    #[tokio::test]
    async fn headers_mode_stores_headers_and_nothing_else() {
        let store = store();
        let behaviour = healthy();
        let per_trace = behaviour.trace_requests.clone();
        let url = collector(behaviour);
        let headers = with_mode(config(3, true), IngestMode::Headers);
        let (finished, _) = run_with(url, &store, headers, CancellationToken::new()).await;

        assert_eq!(finished.stored, 12);
        assert_eq!(per_trace.load(Relaxed), 12, "one header request per trace");
        assert_eq!(count(&store, Tables::GlowrootTraces), 12);
        assert_eq!(count(&store, Tables::GlowrootTraceEntries), 0);
        assert_eq!(count(&store, Tables::GlowrootQueryTexts), 0);
        let fetched: bool = store
            .get()
            .unwrap()
            .query_row(
                "SELECT bool_or(details_fetched) FROM glowroot_traces",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!fetched);
    }

    #[tokio::test]
    async fn one_trace_is_fetched_whole_and_replaces_its_header() {
        let store = store();
        let url = collector(healthy());
        let headers = with_mode(config(3, true), IngestMode::Headers);
        run_with(url.clone(), &store, headers, CancellationToken::new()).await;

        let client = GlowrootClient::new(url).unwrap();
        let stored = fetch_one(&client, &store, "a", "t5", false, &CancellationToken::new())
            .await
            .unwrap()
            .expect("the trace exists");
        assert_eq!((stored.entries, stored.queries, stored.profiles), (1, 1, 1));

        assert_eq!(
            count(&store, Tables::GlowrootTraces),
            12,
            "replaced, not added"
        );
        assert_eq!(count(&store, Tables::GlowrootTraceEntries), 1);
        let (run, details): (u64, bool) = store
            .get()
            .unwrap()
            .query_row(
                "SELECT run_id, details_fetched FROM glowroot_traces WHERE trace_id = 't5'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((run, details), (0, true));
    }

    #[tokio::test]
    async fn the_newest_traces_are_fetched_first() {
        let store = store();
        let url = collector(healthy());
        run_with(url, &store, config(1, true), CancellationToken::new()).await;
        let cnx = store.get().unwrap();
        let first: String = cnx
            .query_row(
                "SELECT trace_id FROM glowroot_traces ORDER BY trace_key LIMIT 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(first, "t11");
    }

    #[tokio::test]
    async fn a_hashed_query_text_is_fetched_once_and_stored_with_the_inline_one() {
        let store = store();
        let behaviour = healthy();
        let requests = behaviour.text_requests.clone();
        run_with(
            collector(behaviour),
            &store,
            config(1, true),
            CancellationToken::new(),
        )
        .await;
        assert_eq!(requests.load(Relaxed), 1);
        assert_eq!(count(&store, Tables::GlowrootQueryTexts), 2);
        let full: String = store
            .get()
            .unwrap()
            .query_row(
                "SELECT full_text FROM glowroot_query_texts WHERE text_key = 'abc123'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(full, "select 2");
    }

    #[tokio::test]
    async fn skipping_existing_leaves_nothing_to_fetch_the_second_time() {
        let store = store();
        let url = collector(healthy());
        run_with(
            url.clone(),
            &store,
            config(3, true),
            CancellationToken::new(),
        )
        .await;
        let (finished, events) =
            run_with(url, &store, config(3, true), CancellationToken::new()).await;

        assert_eq!((finished.total, finished.stored), (0, 0));
        assert_eq!(finished.outcome, RunOutcome::Completed);
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::Listed(l) if l.total == 0 && l.skipped_existing == 12))
        );
        assert_eq!(count(&store, Tables::GlowrootTraces), 12);
    }

    #[tokio::test]
    async fn one_failing_trace_is_a_problem_and_the_run_goes_on() {
        let store = store();
        let url = collector(Collector {
            fail: |id| (id == "t3").then(|| (500, NPE.to_owned())),
            ..healthy()
        });
        let (finished, events) =
            run_with(url, &store, config(3, true), CancellationToken::new()).await;

        assert_eq!(finished.outcome, RunOutcome::Completed);
        assert_eq!((finished.stored, finished.failed), (11, 1));
        assert_eq!(count(&store, Tables::GlowrootTraces), 11);
        assert!(events.iter().any(|e| matches!(e,
            Event::Problem(p) if p.trace_id.as_deref() == Some("t3") && p.message.contains("boom"))));
    }

    #[tokio::test]
    async fn a_collector_that_keeps_refusing_stops_the_run_early() {
        let store = store();
        let url = collector(Collector {
            fail: |_| Some((503, String::new())),
            ..healthy()
        });
        let (finished, events) =
            run_with(url, &store, config(3, true), CancellationToken::new()).await;

        assert_eq!(finished.outcome, RunOutcome::Failed);
        assert!(
            finished
                .message
                .as_deref()
                .unwrap_or("")
                .contains("kept refusing"),
            "{:?}",
            finished.message
        );
        assert!(
            finished.failed < 12,
            "gave up after {} traces",
            finished.failed
        );
        assert_eq!(finished_events(&events), 1);
    }

    #[tokio::test]
    async fn an_expired_session_fails_the_run_with_its_status() {
        let store = store();
        let url = collector(Collector {
            fail: |_| Some((403, "forbidden".to_owned())),
            ..healthy()
        });
        let (finished, events) =
            run_with(url, &store, config(3, true), CancellationToken::new()).await;

        assert_eq!(finished.outcome, RunOutcome::Failed);
        assert!(finished.message.as_deref().unwrap_or("").contains("403"));
        assert_eq!(finished_events(&events), 1);
    }

    #[tokio::test]
    async fn cancelling_stops_the_run_and_keeps_exactly_what_was_stored() {
        let store = store();
        let url = collector(Collector {
            delay: Duration::from_millis(150),
            ..healthy()
        });
        let cancel = CancellationToken::new();
        let trigger = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(400)).await;
            trigger.cancel();
        });
        let (finished, events) = run_with(url, &store, config(2, true), cancel).await;

        assert_eq!(finished.outcome, RunOutcome::Cancelled);
        assert!(
            finished.stored < 12,
            "stopped early, stored {}",
            finished.stored
        );
        assert_eq!(count(&store, Tables::GlowrootTraces), finished.stored);
        assert_eq!(finished_events(&events), 1);
        let recorded = store::glowroot::runs(&store.get().unwrap()).unwrap();
        assert_eq!(recorded[0].outcome, RunOutcome::Cancelled);
    }
}
