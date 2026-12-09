//! `sps glowroot …`: the GUI's options as flags, running the same code. Status
//! goes to `stderr`, `--json` results to `stdout`, so the commands script well.

use std::io::BufRead;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use reqwest::Url;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use time::macros::format_description;
use time_tz::{Tz, timezones};
use tokio_util::sync::CancellationToken;

use super::client::GlowrootClient;
use super::events::{Event, EventSink, Finished};
use super::glowroot as api;
use super::handlers::validate;
use super::run::{RunContext, fetch_one, now_ms, run};
use super::types::{
    AgentLayout, Attribute, Collector, Comparator, IngestConfig, IngestMode, RunOutcome, TextFilter,
};
use crate::arg::{CollectorArgs, GlowrootCommand, IngestArgs, Match, Mode, SelectArgs, WindowArgs};
use crate::store::{self, Store};
use crate::util::utc_unix_timestamp_millis_optional_offset;

pub const EXIT_OK: i32 = 0;
pub const EXIT_FAILED: i32 = 1;
/// What shells report for a process ended by Ctrl-C.
pub const EXIT_CANCELLED: i32 = 130;

/// The window when neither --last nor --from/--to is given.
const DEFAULT_LAST: Duration = Duration::from_secs(2 * 3600);
/// How often the progress line is printed.
const STATUS_INTERVAL: Duration = Duration::from_secs(1);

/// Run one `sps glowroot` command and return the process exit code.
pub fn main(command: GlowrootCommand) -> i32 {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("error: cannot start the async runtime: {error}");
            return EXIT_FAILED;
        }
    };
    match runtime.block_on(dispatch(command)) {
        Ok(code) => code,
        Err(message) => {
            eprintln!("error: {message}");
            EXIT_FAILED
        }
    }
}

async fn dispatch(command: GlowrootCommand) -> Result<i32, String> {
    match command {
        GlowrootCommand::Ingest(args) => ingest(*args).await,
        GlowrootCommand::Agents {
            collector,
            window,
            parent,
            json,
        } => agents(&collector, &window, parent.as_deref(), json).await,
        GlowrootCommand::Count {
            collector,
            window,
            select,
            json,
        } => count(&collector, &window, &select, json).await,
        GlowrootCommand::Runs { database, json } => runs(&database, json),
        GlowrootCommand::Trace {
            collector,
            trace_id,
            agent,
            database,
            json,
        } => trace(&collector, &trace_id, agent.as_deref(), &database, json).await,
    }
}

// ------------------------------------------------------------------ commands

async fn ingest(args: IngestArgs) -> Result<i32, String> {
    let cancel = CancellationToken::new();
    stop_on_ctrl_c(cancel.clone());

    let (client, collector) = connect(&args.collector, &cancel).await?;
    let (from, to) = window(&args.window, &collector)?;
    let layout = layout(&client, &args.select.agent, &cancel).await?;
    let permissions = layout.permissions;
    if !permissions.traces && !permissions.error_traces {
        return Err("this login cannot read traces on this agent".to_owned());
    }
    let text = |text: &Option<String>, how: Match| {
        text.clone().map(|text| TextFilter {
            text,
            comparator: how.into(),
        })
    };

    let config = IngestConfig {
        agent_rollup_id: args.select.agent.clone(),
        transaction_types: types(&args.select, &layout),
        transaction_name: args.select.name.clone(),
        slow: !args.select.no_slow && permissions.traces,
        error: !args.select.no_error && permissions.error_traces,
        from,
        to,
        duration_millis_low: args.min.map_or(0, millis),
        duration_millis_high: args.max.map(millis),
        max_traces: if args.all { u64::MAX } else { args.max_traces },
        workers: args.workers,
        requests_per_second: (args.rate > 0).then_some(args.rate),
        // a part the login may not read would only produce 403s
        entries: !args.no_entries && permissions.trace,
        queries: !args.no_queries && permissions.queries,
        profiles: !args.no_profiles && permissions.thread_profile,
        skip_existing: !args.replace,
        headline: text(&args.headline, args.headline_match),
        user: text(&args.user_filter, args.user_match),
        error_message: text(&args.error_message, args.error_message_match),
        attribute: args.attribute.clone().map(|(name, value)| Attribute {
            name,
            value: TextFilter {
                text: value,
                comparator: args.attribute_match.into(),
            },
        }),
        mode: args.mode.into(),
    };
    validate(&config)?;

    let store = Store::init(Some(&args.database))
        .map_err(|e| format!("cannot open {}: {e}", args.database.display()))?;
    let run_id = register(&store, &collector, &config)?;
    let limit = if args.all {
        "everything in the window".to_owned()
    } else {
        format!("up to {}", config.max_traces)
    };
    eprintln!(
        "run {run_id}: {} {} on {} from {}, newest first, {limit}",
        config.mode.as_str(),
        config.transaction_types.join(", "),
        if config.agent_rollup_id.is_empty() {
            "the embedded agent"
        } else {
            &config.agent_rollup_id
        },
        collector.url,
    );

    let points = config.mode == IngestMode::Points;
    let ctx = RunContext {
        run_id,
        client,
        store,
        config,
        sink: Arc::new(Terminal {
            points,
            ..Terminal::default()
        }),
        cancel,
    };
    let finished = run(&ctx).await;
    report(&finished, args.json);
    Ok(match finished.outcome {
        RunOutcome::Completed => EXIT_OK,
        RunOutcome::Cancelled => EXIT_CANCELLED,
        RunOutcome::Failed | RunOutcome::Running => EXIT_FAILED,
    })
}

async fn agents(
    args: &CollectorArgs,
    window_args: &WindowArgs,
    parent: Option<&str>,
    json: bool,
) -> Result<i32, String> {
    let cancel = CancellationToken::new();
    let (client, collector) = connect(args, &cancel).await?;
    if !collector.central {
        return Err(
            "agents are listed on Central only; an embedded collector has one agent, so omit --agent"
                .to_owned(),
        );
    }
    let (from, to) = window(window_args, &collector)?;
    let agents = api::agents(&client, from, to, parent, &cancel)
        .await
        .map_err(|e| e.to_string())?;
    if json {
        print_json(&agents);
    } else {
        for agent in &agents {
            let rollup = if agent.rollup { "\trollup" } else { "" };
            println!("{}\t{}{rollup}", agent.id, agent.display);
        }
    }
    Ok(EXIT_OK)
}

async fn count(
    args: &CollectorArgs,
    window_args: &WindowArgs,
    select: &SelectArgs,
    json: bool,
) -> Result<i32, String> {
    let cancel = CancellationToken::new();
    let (client, collector) = connect(args, &cancel).await?;
    let (from, to) = window(window_args, &collector)?;
    let layout = layout(&client, &select.agent, &cancel).await?;
    // the count endpoint takes window, agent, type and name only
    let config = IngestConfig {
        agent_rollup_id: select.agent.clone(),
        transaction_types: types(select, &layout),
        transaction_name: select.name.clone(),
        slow: !select.no_slow,
        error: !select.no_error,
        from,
        to,
        duration_millis_low: 0,
        duration_millis_high: None,
        max_traces: 1,
        workers: 1,
        requests_per_second: None,
        entries: false,
        queries: false,
        profiles: false,
        skip_existing: true,
        headline: None,
        user: None,
        error_message: None,
        attribute: None,
        mode: IngestMode::Points,
    };
    let counts = api::count(&client, &config, &cancel)
        .await
        .map_err(|e| e.to_string())?;
    if json {
        print_json(&counts);
    } else {
        println!("type\tslow\terror");
        for count in &counts {
            println!(
                "{}\t{}\t{}",
                count.transaction_type, count.slow, count.error
            );
        }
    }
    Ok(EXIT_OK)
}

/// The agent comes from --agent, else from the points table, else the trace is
/// taken to be the embedded agent's. The points table also says whether the
/// detail calls need `check-live-traces`.
async fn trace(
    args: &CollectorArgs,
    trace_id: &str,
    agent: Option<&str>,
    database: &Path,
    json: bool,
) -> Result<i32, String> {
    let cancel = CancellationToken::new();
    stop_on_ctrl_c(cancel.clone());
    let store = Store::init(Some(database))
        .map_err(|e| format!("cannot open {}: {e}", database.display()))?;
    let listed = {
        let cnx = store.get().map_err(|e| e.to_string())?;
        store::glowroot::find_point(&cnx, trace_id, agent).map_err(|e| e.to_string())?
    };
    let (agent_id, check_live) = match (agent, listed) {
        (_, Some((agent_id, check_live))) => (agent_id, check_live),
        (Some(agent_id), None) => (agent_id.to_owned(), false),
        (None, None) => (String::new(), false),
    };

    let (client, _) = connect(args, &cancel).await?;
    let stored = fetch_one(&client, &store, &agent_id, trace_id, check_live, &cancel)
        .await
        .map_err(|e| e.to_string())?;
    let Some(stored) = stored else {
        eprintln!("the collector no longer has trace {trace_id}");
        return Ok(EXIT_FAILED);
    };
    if json {
        print_json(&stored);
    }
    eprintln!(
        "stored trace {}: {} entries, {} queries, {} profiles, {} query texts",
        stored.trace_id, stored.entries, stored.queries, stored.profiles, stored.query_texts
    );
    Ok(EXIT_OK)
}

/// Read-only: a run another process left "running" is not marked failed here,
/// because the GUI may still be running it.
fn runs(database: &Path, json: bool) -> Result<i32, String> {
    let store = Store::init(Some(database))
        .map_err(|e| format!("cannot open {}: {e}", database.display()))?;
    let cnx = store.get().map_err(|e| e.to_string())?;
    let runs = store::glowroot::runs(&cnx).map_err(|e| e.to_string())?;
    if json {
        print_json(&runs);
    } else {
        for run in &runs {
            println!(
                "{}\t{}\t{}\t{}/{} stored\t{} failed{}",
                run.id,
                timestamp(run.started_at),
                run.outcome.as_str(),
                run.stored,
                run.total,
                run.failed,
                run.message
                    .as_deref()
                    .map(|m| format!("\t{m}"))
                    .unwrap_or_default()
            );
        }
    }
    Ok(EXIT_OK)
}

// ------------------------------------------------------------------ helpers

/// Connect, and log in when --user is given or the collector demands it.
async fn connect(
    args: &CollectorArgs,
    cancel: &CancellationToken,
) -> Result<(GlowrootClient, Collector), String> {
    let url = Url::parse(args.url.trim()).map_err(|e| format!("invalid collector URL: {e}"))?;
    let client = GlowrootClient::new(url).map_err(|e| e.to_string())?;
    let collector = api::connect(&client, cancel)
        .await
        .map_err(|e| format!("cannot reach the collector: {e}"))?;
    let collector = match &args.user {
        Some(user) => {
            let password = password(args.password_stdin)?;
            api::login(&client, user, &password, cancel)
                .await
                .map_err(|e| e.to_string())?
        }
        None if collector.needs_login => {
            return Err("this collector needs a login: pass --user".to_owned());
        }
        None => collector,
    };
    Ok((client, collector))
}

/// Never from a flag: flags end up in shell history and in `ps`.
fn password(from_stdin: bool) -> Result<String, String> {
    if from_stdin {
        let mut line = String::new();
        std::io::stdin()
            .lock()
            .read_line(&mut line)
            .map_err(|e| format!("cannot read the password from stdin: {e}"))?;
        return Ok(line.trim_end_matches(['\r', '\n']).to_owned());
    }
    std::env::var("SPS_GLOWROOT_PASSWORD")
        .map_err(|_| "set SPS_GLOWROOT_PASSWORD or pass --password-stdin".to_owned())
}

async fn layout(
    client: &GlowrootClient,
    agent: &str,
    cancel: &CancellationToken,
) -> Result<AgentLayout, String> {
    api::agent_layout(client, agent, cancel)
        .await
        .map_err(|e| format!("cannot read the agent's layout: {e}"))
}

/// The types asked for, or as the GUI defaults: Web and Schedule when the
/// agent has them, otherwise all of its types.
fn types(select: &SelectArgs, layout: &AgentLayout) -> Vec<String> {
    if !select.types.is_empty() {
        return select.types.clone();
    }
    let preferred: Vec<String> = layout
        .transaction_types
        .iter()
        .filter(|ty| *ty == "Web" || *ty == "Schedule")
        .cloned()
        .collect();
    if preferred.is_empty() {
        layout.transaction_types.clone()
    } else {
        preferred
    }
}

/// `[from, to]` in epoch ms. Local times are read in --zone, or in the
/// collector's own zone.
fn window(args: &WindowArgs, collector: &Collector) -> Result<(u64, u64), String> {
    if let (Some(from), Some(to)) = (&args.from, &args.to) {
        let zone = match args.zone {
            Some(zone) => zone,
            None => timezones::get_by_name(&collector.default_time_zone_id).ok_or_else(|| {
                format!(
                    "unknown collector zone {}, pass --zone",
                    collector.default_time_zone_id
                )
            })?,
        };
        let (from, to) = (instant(from, zone)?, instant(to, zone)?);
        if from >= to {
            return Err("--from must be before --to".to_owned());
        }
        return Ok((from, to));
    }
    let last = millis(args.last.unwrap_or(DEFAULT_LAST));
    let now = now_ms();
    Ok((now.saturating_sub(last), now))
}

/// Epoch ms, RFC 3339, or a local "YYYY-MM-DD HH:MM[:SS]" in `zone`.
fn instant(text: &str, zone: &'static Tz) -> Result<u64, String> {
    let text = text.trim();
    if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) {
        return text.parse().map_err(|e| format!("`{text}`: {e}"));
    }
    if let Ok(at) = OffsetDateTime::parse(text, &Rfc3339) {
        return u64::try_from(at.unix_timestamp_nanos() / 1_000_000)
            .map_err(|_| format!("`{text}` is before 1970"));
    }
    let formats = [
        format_description!("[year]-[month]-[day] [hour]:[minute]:[second]"),
        format_description!("[year]-[month]-[day] [hour]:[minute]"),
    ];
    formats
        .into_iter()
        .find_map(|format| utc_unix_timestamp_millis_optional_offset(text, format, Some(zone)).ok())
        .ok_or_else(|| {
            format!("`{text}` is not a time: use epoch ms, RFC 3339, or YYYY-MM-DD HH:MM[:SS]")
        })
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// Insert the run row, as the GUI does. A run marked running by an earlier
/// process that died is marked failed first.
fn register(store: &Store, collector: &Collector, config: &IngestConfig) -> Result<u64, String> {
    let options = serde_json::to_string(config).map_err(|e| e.to_string())?;
    let cnx = store.get().map_err(|e| e.to_string())?;
    store::glowroot::fail_interrupted(&cnx).map_err(|e| e.to_string())?;
    store::glowroot::begin_run(
        &cnx,
        &collector.url,
        &config.agent_rollup_id,
        now_ms(),
        &options,
    )
    .map_err(|e| format!("cannot register the run: {e}"))
}

/// The first Ctrl-C cancels cleanly: what was fetched is stored and the run is
/// recorded as cancelled. A second one quits at once.
fn stop_on_ctrl_c(cancel: CancellationToken) {
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_err() {
            return;
        }
        eprintln!("\ncancelling: storing what was already fetched (Ctrl-C again to quit now)");
        cancel.cancel();
        if tokio::signal::ctrl_c().await.is_ok() {
            std::process::exit(EXIT_CANCELLED);
        }
    });
}

fn report(finished: &Finished, json: bool) {
    if json {
        print_json(finished);
    }
    let seconds = finished.elapsed_ms as f64 / 1000.0;
    let message = finished
        .message
        .as_deref()
        .map(|m| format!(": {m}"))
        .unwrap_or_default();
    eprintln!(
        "{}: stored {} of {}, {} failed, in {seconds:.1}s{message}",
        finished.outcome.as_str(),
        finished.stored,
        finished.total,
        finished.failed
    );
}

fn print_json<T: serde::Serialize + ?Sized>(value: &T) {
    match serde_json::to_string_pretty(value) {
        Ok(text) => println!("{text}"),
        Err(error) => eprintln!("error: cannot write json: {error}"),
    }
}

fn timestamp(ms: u64) -> String {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)
        .ok()
        .and_then(|at| at.format(&Rfc3339).ok())
        .unwrap_or_else(|| ms.to_string())
}

impl From<Mode> for IngestMode {
    fn from(mode: Mode) -> Self {
        match mode {
            Mode::Points => Self::Points,
            Mode::Headers => Self::Headers,
            Mode::Full => Self::Full,
        }
    }
}

impl From<Match> for Comparator {
    fn from(how: Match) -> Self {
        match how {
            Match::Begins => Self::Begins,
            Match::Equals => Self::Equals,
            Match::Ends => Self::Ends,
            Match::Contains => Self::Contains,
            Match::NotContains => Self::NotContains,
        }
    }
}

/// Prints the run's events to `stderr`: the plan, problems, and a progress
/// line about once a second.
#[derive(Default)]
struct Terminal {
    /// a points-mode run stores what it lists and fetches nothing
    points: bool,
    state: Mutex<TerminalState>,
}

#[derive(Default)]
struct TerminalState {
    total: u64,
    listed_at: Option<Instant>,
    printed_at: Option<Instant>,
}

impl Terminal {
    fn state(&self) -> std::sync::MutexGuard<'_, TerminalState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// At most once per interval, so a fast run does not flood the terminal.
    fn status(&self, line: impl FnOnce(&TerminalState) -> String) {
        let mut state = self.state();
        let now = Instant::now();
        if state
            .printed_at
            .is_none_or(|at| now.duration_since(at) >= STATUS_INTERVAL)
        {
            state.printed_at = Some(now);
            eprintln!("{}", line(&state));
        }
    }
}

impl EventSink for Terminal {
    fn emit(&self, event: Event) {
        match event {
            Event::Listing(listing) => {
                self.status(|_| format!("listing: {} found", listing.found));
            }
            Event::Listed(listed) => {
                {
                    let mut state = self.state();
                    state.total = listed.total;
                    state.listed_at = Some(Instant::now());
                }
                let skipped = if listed.skipped_existing > 0 {
                    format!(", {} already stored", listed.skipped_existing)
                } else {
                    String::new()
                };
                let capped = if listed.capped {
                    ", cut to the cap"
                } else {
                    ""
                };
                let what = if self.points {
                    "new points"
                } else {
                    "traces to fetch"
                };
                eprintln!("listed {} {what}{skipped}{capped}", listed.total);
            }
            Event::Progress(progress) => self.status(|state| {
                let elapsed = state
                    .listed_at
                    .map_or(0.0, |at| at.elapsed().as_secs_f64())
                    .max(0.001);
                format!(
                    "stored {}/{} · failed {} · in flight {} · {:.1}/s",
                    progress.stored,
                    state.total,
                    progress.failed,
                    progress.in_flight,
                    progress.stored as f64 / elapsed
                )
            }),
            Event::Problem(problem) => {
                let trace = problem
                    .trace_id
                    .map(|id| format!("trace {id}: "))
                    .unwrap_or_default();
                eprintln!("problem: {trace}{}", problem.message);
            }
            Event::Started(_) | Event::Finished(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc() -> &'static Tz {
        timezones::get_by_name("Etc/UTC").unwrap()
    }

    #[test]
    fn times_are_read_in_every_accepted_form() {
        assert_eq!(instant("1796637781767", utc()), Ok(1_796_637_781_767));
        assert_eq!(instant("1970-01-01T00:00:01Z", utc()), Ok(1_000));
        assert_eq!(instant("1970-01-01 00:01", utc()), Ok(60_000));
        assert_eq!(instant("1970-01-01 00:00:05", utc()), Ok(5_000));
        let kolkata = timezones::get_by_name("Asia/Kolkata").unwrap();
        assert_eq!(instant("1970-01-01 05:30", kolkata), Ok(0));
        assert!(instant("yesterday", utc()).is_err());
    }

    #[test]
    fn types_default_like_the_gui() {
        let select = |types: &[&str]| SelectArgs {
            agent: String::new(),
            types: types.iter().map(|t| t.to_string()).collect(),
            name: None,
            no_slow: false,
            no_error: false,
        };
        let layout = |types: &[&str]| -> AgentLayout {
            serde_json::from_value::<super::super::types::Layout>(serde_json::json!({
                "transactionTypes": types,
                "permissions": {
                    "transaction": {"overview": true, "traces": true, "queries": true,
                                    "threadProfile": true, "serviceCalls": true},
                    "error": {"overview": true, "traces": true}
                }
            }))
            .unwrap()
            .into()
        };
        assert_eq!(
            types(&select(&[]), &layout(&["Background", "Schedule", "Web"])),
            ["Schedule", "Web"]
        );
        assert_eq!(
            types(&select(&[]), &layout(&["Executor", "Startup"])),
            ["Executor", "Startup"]
        );
        assert_eq!(
            types(&select(&["Executor"]), &layout(&["Web"])),
            ["Executor"]
        );
    }
}
