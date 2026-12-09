//! Where sps logs go: one file per hour in the OS's place for application
//! state, and warnings on `stderr`. Never `stdout`, which carries command
//! output such as `--json`.

use std::path::PathBuf;

use directories::ProjectDirs;
use tracing::level_filters::LevelFilter;
use tracing::{Subscriber, warn};
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::filter::Targets;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{Layer, fmt};

/// The same identifier as `tauri.conf.json`, so GUI and CLI agree.
const QUALIFIER: &str = "com";
const ORGANIZATION: &str = "github.bakageddy";
const APPLICATION: &str = "sps";
/// Hourly files kept: half a day of history.
const KEEP_FILES: usize = 12;

/// Linux: `$XDG_STATE_HOME/sps` (`~/.local/state/sps`), where the XDG spec
/// puts logs. macOS and Windows have no state directory, so a `logs` folder
/// in the local data directory.
pub fn log_dir() -> Option<PathBuf> {
    let dirs = ProjectDirs::from(QUALIFIER, ORGANIZATION, APPLICATION)?;
    Some(match dirs.state_dir() {
        Some(state) => state.to_path_buf(),
        None => dirs.data_local_dir().join("logs"),
    })
}

/// Install the global subscriber. Never fails: without a usable folder, sps
/// logs to `stderr` only and says so once.
pub fn init() {
    let console = fmt::layer()
        .with_writer(std::io::stderr)
        .with_filter(LevelFilter::WARN);
    let (file, problem) = match file_layer() {
        Ok(layer) => (Some(layer), None),
        Err(problem) => (None, Some(problem)),
    };
    tracing_subscriber::registry()
        .with(console)
        .with(file)
        .init();
    if let Some(problem) = problem {
        warn!("logging to stderr only: {problem}");
    }
}

/// Writes are blocking on purpose: the release profile aborts on panic, and a
/// background writer would lose the last lines, the ones that explain a crash.
fn file_layer<S>() -> Result<impl Layer<S>, String>
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    let dir = log_dir().ok_or("no home directory to keep logs in")?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let appender = RollingFileAppender::builder()
        .rotation(Rotation::HOURLY)
        .filename_prefix("sps")
        .filename_suffix("log")
        .max_log_files(KEEP_FILES)
        .build(&dir)
        .map_err(|e| format!("cannot log to {}: {e}", dir.display()))?;
    // sps in detail; dependencies only from INFO, or hyper logs every request
    let levels = Targets::new()
        .with_default(LevelFilter::INFO)
        .with_target("sps_core", LevelFilter::DEBUG)
        .with_target("sps", LevelFilter::DEBUG);
    Ok(fmt::layer()
        .with_writer(appender)
        .with_ansi(false)
        .with_file(true)
        .with_filter(levels))
}
