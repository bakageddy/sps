//! Runs the ingest against a real Glowroot collector. Ignored by default, so CI
//! never needs a network:
//!
//! ```text
//! SPS_GLOWROOT_URL=http://host:4000 SPS_GLOWROOT_AGENT=agent-id \
//!     cargo test --test glowroot_live -- --ignored --nocapture
//! ```
//!
//! `SPS_GLOWROOT_RUNS=2` repeats the run into the same database and
//! `SPS_GLOWROOT_SKIP_EXISTING=false` makes the repeat replace what is stored.
//! `SPS_GLOWROOT_HOURS` (default 2) is the window back from now,
//! `SPS_GLOWROOT_MAX` (default 20) the trace cap and `SPS_GLOWROOT_WORKERS`
//! (default 4) the requests in flight.
//!
//! Read-only on the collector: a handful of GET requests.

use std::path::Path;
use std::sync::{Arc, Mutex};

use sps_core::ingest::client::GlowrootClient;
use sps_core::ingest::events::{Event, EventSink};
use sps_core::ingest::glowroot;
use sps_core::ingest::run::{RunContext, now_ms, run};
use sps_core::ingest::types::{IngestConfig, RunOutcome};
use sps_core::store::{Store, glowroot as storage};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct Events(Mutex<Vec<Event>>);

impl EventSink for Events {
    fn emit(&self, event: Event) {
        self.0.lock().unwrap().push(event);
    }
}

#[tokio::test]
#[ignore = "needs a live Glowroot: set SPS_GLOWROOT_URL and SPS_GLOWROOT_AGENT"]
async fn a_small_run_against_a_live_collector() {
    let url = std::env::var("SPS_GLOWROOT_URL").expect("SPS_GLOWROOT_URL");
    let agent = std::env::var("SPS_GLOWROOT_AGENT").unwrap_or_default();
    let client = GlowrootClient::new(url.parse().unwrap()).unwrap();
    let cancel = CancellationToken::new();

    let collector = glowroot::connect(&client, &cancel).await.unwrap();
    println!("collector: {collector:?}");

    let setting = |name: &str, default: u64| -> u64 {
        std::env::var(name).map_or(default, |v| v.parse().unwrap())
    };
    let now = now_ms();
    let (from, to) = (now - setting("SPS_GLOWROOT_HOURS", 2) * 3_600_000, now);
    if collector.central {
        let agents = glowroot::agents(&client, from, to, None, &cancel)
            .await
            .unwrap();
        println!("agents: {agents:?}");
    }
    let layout = glowroot::agent_layout(&client, &agent, &cancel)
        .await
        .unwrap();
    println!("layout: {layout:?}");

    let config: IngestConfig = serde_json::from_value(serde_json::json!({
        "agentRollupId": agent, "transactionTypes": ["Web"], "transactionName": null,
        "slow": true, "error": true, "from": from, "to": to,
        "durationMillisLow": 5_000, "durationMillisHigh": null,
        "maxTraces": setting("SPS_GLOWROOT_MAX", 20),
        "workers": setting("SPS_GLOWROOT_WORKERS", 4),
        "entries": true, "queries": true, "profiles": true,
        "skipExisting": std::env::var("SPS_GLOWROOT_SKIP_EXISTING").map_or(true, |v| v != "false"),
        "headline": null, "user": null,
        "errorMessage": null, "attribute": null
    }))
    .unwrap();

    let counts = glowroot::count(&client, &config, &cancel).await.unwrap();
    println!("counts: {counts:?}");

    let store = Store::init(None::<&Path>).unwrap();
    let repeats: usize = std::env::var("SPS_GLOWROOT_RUNS").map_or(1, |v| v.parse().unwrap());
    let mut finished = None;
    for _ in 0..repeats {
        let run_id =
            storage::begin_run(&store.get().unwrap(), &url, &agent, now_ms(), "{}").unwrap();
        let events = Arc::new(Events::default());
        let ctx = RunContext {
            run_id,
            client: client.clone(),
            store: store.clone(),
            config: config.clone(),
            sink: events.clone(),
            cancel: cancel.clone(),
        };
        let done = run(&ctx).await;
        println!("finished: {done:?}");
        for event in events.0.lock().unwrap().iter() {
            if let Event::Problem(problem) = event {
                println!("problem: {problem:?}");
            }
        }
        // what the history panel does after every run
        println!(
            "history: {} runs",
            storage::runs(&store.get().unwrap()).unwrap().len()
        );
        finished = Some(done);
    }
    let finished = finished.unwrap();

    let cnx = store.get().unwrap();
    let rows = |table: &str| -> u64 {
        cnx.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    };
    for table in [
        "glowroot_traces",
        "glowroot_trace_entries",
        "glowroot_trace_queries",
        "glowroot_query_texts",
        "glowroot_trace_timers",
        "glowroot_trace_profiles",
        "glowroot_trace_attributes",
    ] {
        println!("{table}: {}", rows(table));
    }

    assert_eq!(
        finished.outcome,
        RunOutcome::Completed,
        "{:?}",
        finished.message
    );
    assert!(finished.stored > 0, "nothing was stored");
    if repeats == 1 {
        assert_eq!(rows("glowroot_traces"), finished.stored);
    }
}
