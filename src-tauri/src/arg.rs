use std::num::NonZeroUsize;
use std::path::PathBuf;
use time_tz::{Tz, timezones};

use crate::types::LogKind;

#[derive(clap::Parser)]
pub struct AppArgs {
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(clap::Subcommand)]
pub enum Command {
    /// Parses the performance logs in `path` and persists it to --database
    Parse {
        /// Path to the logs
        #[arg(default_value = ".")]
        path: PathBuf,

        /// Path to persist logs as a Database, Empty to persist it in memory
        #[arg(long, short)]
        database: Option<PathBuf>,

        /// Overrides the Timezone region of the log bundle
        #[arg(long, short, value_parser = tz)]
        zone: Option<&'static Tz>,

        /// Only these kinds of logs, comma-separated or repeated
        /// (e.g. --only connectiondump,threaddump)
        #[arg(long, value_delimiter = ',', conflicts_with = "all")]
        only: Vec<LogKind>,

        /// Every kind of log; the default when --only is not given
        #[arg(long)]
        all: bool,

        /// Skip HealthMeter.html: no healthmeter rows, and the zone comes from
        /// --zone (or is UTC)
        #[arg(long)]
        no_healthmeter: bool,

        /// Worker threads for parsing and persisting; defaults to the number
        /// of cores
        #[arg(long, short = 'j')]
        threads: Option<NonZeroUsize>,
    },

    /// Serves the browser build of sps (embedded in this binary) over HTTP,
    /// or HTTPS with --cert and --key. Logs are analyzed in the visitor's
    /// browser and never reach this server.
    #[cfg(feature = "server")]
    Serve {
        /// Address to listen on; 0.0.0.0 for every interface
        #[arg(long, default_value = "127.0.0.1")]
        host: String,

        /// Port to listen on
        #[arg(long, short, default_value_t = 8080)]
        port: u16,

        /// PEM certificate (chain) for HTTPS; needs --key
        #[arg(long, requires = "key")]
        cert: Option<PathBuf>,

        /// PEM private key for HTTPS; needs --cert
        #[arg(long, requires = "cert")]
        key: Option<PathBuf>,
    },

    /// Launches the GUI with the --database
    Launch {
        /// Lauches the application with the given database path
        #[arg(long, short)]
        database: Option<PathBuf>,
    },

    /// Executes a `query` against --database and serializes result to `stdout` as json
    Query {
        /// SQL Query string to run against database
        #[arg(default_value = "")]
        sql: String,

        /// Path to the database after parsing logs
        #[arg(long, short)]
        database: PathBuf,

        /// Path to export the result as an csv file
        #[arg(long, short)]
        export: Option<PathBuf>,

        /// Limit the number of rows
        #[arg(long, short)]
        limit: Option<u64>,

        /// Skip --offset number of rows
        #[arg(long, short)]
        offset: Option<u64>,
    },

    /// Prints the schema of the `database` to `stdout` in json
    Schema {
        /// Path to the database after parsing logs
        database: PathBuf,
    },

    /// Prints the folder sps writes its logs to
    Logs,

    /// Prints a guide for AI agents: which bundle file fills which table, and how they relate
    Agents {
        #[command(subcommand)]
        topic: Option<AgentsTopic>,
    },

    /// Pulls traces from a Glowroot collector (embedded or Central)
    Glowroot {
        #[command(subcommand)]
        command: GlowrootCommand,
    },
}

#[derive(clap::Subcommand)]
pub enum AgentsTopic {
    /// The guide for traces pulled from Glowroot and their tables
    Glowroot,
}

#[derive(clap::Subcommand)]
pub enum GlowrootCommand {
    /// Lists traces into --database: points by default, headers or full traces with --mode
    Ingest(Box<IngestArgs>),

    /// Fetches one trace with everything it has into --database, replacing an earlier copy
    Trace {
        #[command(flatten)]
        collector: CollectorArgs,
        /// The trace id, e.g. from the glowroot_points table
        trace_id: String,
        /// Agent id on Central; looked up in glowroot_points when omitted
        #[arg(long)]
        agent: Option<String>,
        /// Path to the database the trace is stored in
        #[arg(long, short)]
        database: PathBuf,
        /// Print what was stored as json to `stdout`
        #[arg(long)]
        json: bool,
    },

    /// Lists the agents and rollups active in the window (Central only)
    Agents {
        #[command(flatten)]
        collector: CollectorArgs,
        #[command(flatten)]
        window: WindowArgs,
        /// Children of this top-level rollup instead of the top level
        #[arg(long)]
        parent: Option<String>,
        /// Print json to `stdout`
        #[arg(long)]
        json: bool,
    },

    /// Counts the traces in the window per type, before duration and filters
    Count {
        #[command(flatten)]
        collector: CollectorArgs,
        #[command(flatten)]
        window: WindowArgs,
        #[command(flatten)]
        select: SelectArgs,
        /// Print json to `stdout`
        #[arg(long)]
        json: bool,
    },

    /// Prints the ingest runs recorded in --database, newest first
    Runs {
        /// Path to the database
        #[arg(long, short)]
        database: PathBuf,
        /// Print json to `stdout`
        #[arg(long)]
        json: bool,
    },
}

/// Where the collector is and how to log in.
#[derive(clap::Args)]
pub struct CollectorArgs {
    /// Collector address, e.g. http://host:4000
    pub url: String,

    /// Log in as this user; the password comes from SPS_GLOWROOT_PASSWORD or --password-stdin
    #[arg(long)]
    pub user: Option<String>,

    /// Read the password from the first line of `stdin`
    #[arg(long, requires = "user")]
    pub password_stdin: bool,
}

/// The time window: --last, or --from and --to.
#[derive(clap::Args)]
pub struct WindowArgs {
    /// Window ending now, e.g. 30m, 2h, 7d
    #[arg(long, value_parser = duration, conflicts_with_all = ["from", "to"])]
    pub last: Option<std::time::Duration>,

    /// Start: RFC 3339, epoch ms, or "YYYY-MM-DD HH:MM[:SS]" in --zone
    #[arg(long, requires = "to")]
    pub from: Option<String>,

    /// End, in the same forms as --from
    #[arg(long, requires = "from")]
    pub to: Option<String>,

    /// Zone of local --from/--to times; defaults to the collector's zone
    #[arg(long, short, value_parser = tz)]
    pub zone: Option<&'static Tz>,
}

/// Which traces: agent, types, name and families.
#[derive(clap::Args)]
pub struct SelectArgs {
    /// Agent or rollup id on Central; omit on an embedded collector
    #[arg(long, default_value = "")]
    pub agent: String,

    /// Transaction type, repeatable; defaults to Web and Schedule when present, else all
    #[arg(long = "type")]
    pub types: Vec<String>,

    /// Exact transaction name
    #[arg(long)]
    pub name: Option<String>,

    /// Leave out slow traces
    #[arg(long)]
    pub no_slow: bool,

    /// Leave out error traces
    #[arg(long)]
    pub no_error: bool,
}

/// How much of each listed trace to fetch.
#[derive(clap::ValueEnum, Clone, Copy)]
pub enum Mode {
    /// Only the points: id, time, duration, type, family. Fetch traces later with `glowroot trace`
    Points,
    /// One request per trace: headline, name, user, error, thread statistics
    Headers,
    /// Headers plus entries, queries, query texts and profiles (slow: many requests per trace)
    Full,
}

/// How a text filter compares.
#[derive(clap::ValueEnum, Clone, Copy)]
pub enum Match {
    Begins,
    Equals,
    Ends,
    Contains,
    NotContains,
}

#[derive(clap::Args)]
pub struct IngestArgs {
    #[command(flatten)]
    pub collector: CollectorArgs,
    #[command(flatten)]
    pub window: WindowArgs,
    #[command(flatten)]
    pub select: SelectArgs,

    /// Path to the database the traces are stored in
    #[arg(long, short)]
    pub database: PathBuf,

    /// How much of each trace to fetch
    #[arg(long, value_enum, default_value = "points")]
    pub mode: Mode,

    /// List everything in the window, ignoring --max-traces
    #[arg(long)]
    pub all: bool,

    /// Shortest duration to fetch, e.g. 500ms, 10s
    #[arg(long, value_parser = duration)]
    pub min: Option<std::time::Duration>,

    /// Longest duration to fetch
    #[arg(long, value_parser = duration)]
    pub max: Option<std::time::Duration>,

    /// Headline filter text
    #[arg(long)]
    pub headline: Option<String>,
    #[arg(long, value_enum, default_value = "contains")]
    pub headline_match: Match,

    /// User filter text
    #[arg(long)]
    pub user_filter: Option<String>,
    #[arg(long, value_enum, default_value = "equals")]
    pub user_match: Match,

    /// Error message filter text (error traces only)
    #[arg(long)]
    pub error_message: Option<String>,
    #[arg(long, value_enum, default_value = "contains")]
    pub error_message_match: Match,

    /// Trace attribute filter, NAME=VALUE
    #[arg(long, value_parser = attribute)]
    pub attribute: Option<(String, String)>,
    #[arg(long, value_enum, default_value = "equals")]
    pub attribute_match: Match,

    /// Most traces to fetch; the newest win
    #[arg(long, default_value_t = 10_000)]
    pub max_traces: u64,

    /// Requests in flight, 1 to 32
    #[arg(long, default_value_t = 8, value_parser = clap::value_parser!(u64).range(1..=32))]
    pub workers: u64,

    /// Requests started per second at most; 0 for no cap
    #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u32).range(0..=1000))]
    pub rate: u32,

    /// Do not fetch trace entries
    #[arg(long)]
    pub no_entries: bool,

    /// Do not fetch per-trace queries
    #[arg(long)]
    pub no_queries: bool,

    /// Do not fetch thread profiles
    #[arg(long)]
    pub no_profiles: bool,

    /// Fetch traces already stored again, replacing them
    #[arg(long)]
    pub replace: bool,

    /// Print the run's summary as json to `stdout`
    #[arg(long)]
    pub json: bool,
}

/// A duration like 500ms, 10s, 1.5m, 2h or 7d.
pub fn duration(text: &str) -> Result<std::time::Duration, String> {
    let text = text.trim();
    let split = text
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .ok_or("add a unit: ms, s, m, h or d")?;
    let (number, unit) = text.split_at(split);
    let number: f64 = number
        .parse()
        .map_err(|_| format!("`{number}` is not a number"))?;
    let seconds = match unit {
        "ms" => number / 1000.0,
        "s" => number,
        "m" => number * 60.0,
        "h" => number * 3600.0,
        "d" => number * 86_400.0,
        other => return Err(format!("unknown unit `{other}`, use ms, s, m, h or d")),
    };
    std::time::Duration::try_from_secs_f64(seconds).map_err(|e| e.to_string())
}

fn attribute(text: &str) -> Result<(String, String), String> {
    match text.split_once('=') {
        Some((name, value)) if !name.trim().is_empty() && !value.is_empty() => {
            Ok((name.trim().to_owned(), value.to_owned()))
        }
        _ => Err("expected NAME=VALUE".to_owned()),
    }
}

pub fn tz(zone: &str) -> Result<&'static Tz, &'static str> {
    timezones::get_by_name(zone).ok_or("Failed to resolve IANA Zone (Eg: Asia/Kolkata)")
}
