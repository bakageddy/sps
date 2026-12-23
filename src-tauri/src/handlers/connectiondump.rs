use crate::{
    handlers::types::{ConnectionDumpHolder, ConnectionDumpSnapshot},
    parser::connectiondump::{Signal, Stats, Trace},
    store,
};
use duckdb::Connection;
#[cfg(not(target_os = "emscripten"))]
use {
    super::blocking, crate::types::AppState, std::sync::Mutex, tauri::State, tracing::instrument,
};

// The incident page fires most of these at once.

pub fn serve_connectiondump_signals(
    cnx: &Connection,
    include_suppressed: bool,
    from: Option<u64>,
    to: Option<u64>,
) -> Result<Vec<Signal>, String> {
    store::connectiondump::get_connectiondump_signals(cnx, include_suppressed, from, to)
        .map_err(|e| format!("Error during fetching ConnectionDump signals: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn connectiondump_signals(
    include_suppressed: bool,
    from: Option<u64>,
    to: Option<u64>,
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<Signal>, String> {
    blocking(state, move |cnx| {
        serve_connectiondump_signals(cnx, include_suppressed, from, to)
    })
    .await
}

pub fn serve_connectiondump_pool_stats(
    cnx: &Connection,
    from: Option<u64>,
    to: Option<u64>,
) -> Result<Vec<Stats>, String> {
    store::connectiondump::get_connectiondump_stats(cnx, from, to)
        .map_err(|e| format!("Error during fetching ConnectionDump stats: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn connectiondump_pool_stats(
    from: Option<u64>,
    to: Option<u64>,
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<Stats>, String> {
    blocking(state, move |cnx| {
        serve_connectiondump_pool_stats(cnx, from, to)
    })
    .await
}

pub fn serve_connectiondump_snapshots(
    cnx: &Connection,
) -> Result<Vec<ConnectionDumpSnapshot>, String> {
    store::connectiondump::get_connectiondump_snapshots(cnx)
        .map_err(|e| format!("Error during fetching connection dump snapshots {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn connectiondump_snapshots(
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<ConnectionDumpSnapshot>, String> {
    blocking(state, serve_connectiondump_snapshots).await
}

pub fn serve_connectiondump_traces(
    cnx: &Connection,
    timestamp: u64,
) -> Result<Vec<Trace<'static>>, String> {
    store::connectiondump::get_connectiondump_traces(cnx, timestamp)
        .map_err(|e| format!("Error during fetching connection dump traces: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn connectiondump_traces(
    timestamp: u64,
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<Trace<'static>>, String> {
    blocking(state, move |cnx| {
        serve_connectiondump_traces(cnx, timestamp)
    })
    .await
}

pub fn serve_connectiondump_holders(
    cnx: &Connection,
    from: Option<u64>,
    to: Option<u64>,
) -> Result<Vec<ConnectionDumpHolder>, String> {
    store::connectiondump::get_connectiondump_holders(cnx, from, to)
        .map_err(|e| format!("Error during fetching connection dump holders: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn connectiondump_holders(
    from: Option<u64>,
    to: Option<u64>,
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<ConnectionDumpHolder>, String> {
    blocking(state, move |cnx| {
        serve_connectiondump_holders(cnx, from, to)
    })
    .await
}

pub fn serve_connectiondump_threaddump(
    cnx: &Connection,
    timestamp: u64,
    tolerance: u64,
) -> Result<Option<u64>, String> {
    store::connectiondump::get_connectiondump_threaddump(cnx, timestamp, tolerance)
        .map_err(|e| format!("Error during resolving the incident's thread dump: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn connectiondump_threaddump(
    timestamp: u64,
    tolerance: u64,
    state: State<'_, Mutex<AppState>>,
) -> Result<Option<u64>, String> {
    blocking(state, move |cnx| {
        serve_connectiondump_threaddump(cnx, timestamp, tolerance)
    })
    .await
}

pub fn serve_connectiondump_cpumonitoring(
    cnx: &Connection,
    timestamp: u64,
    tolerance: u64,
) -> Result<Option<u64>, String> {
    store::connectiondump::get_connectiondump_cpumonitoring(cnx, timestamp, tolerance)
        .map_err(|e| format!("Error during resolving the incident's CPU monitoring dump: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn connectiondump_cpumonitoring(
    timestamp: u64,
    tolerance: u64,
    state: State<'_, Mutex<AppState>>,
) -> Result<Option<u64>, String> {
    blocking(state, move |cnx| {
        serve_connectiondump_cpumonitoring(cnx, timestamp, tolerance)
    })
    .await
}

pub fn serve_connectiondump_cpumemstats(
    cnx: &Connection,
    timestamp: u64,
    tolerance: u64,
) -> Result<Option<u64>, String> {
    store::connectiondump::get_connectiondump_cpumemstats(cnx, timestamp, tolerance)
        .map_err(|e| format!("Error during resolving the incident's CPU/Mem stats dump: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn connectiondump_cpumemstats(
    timestamp: u64,
    tolerance: u64,
    state: State<'_, Mutex<AppState>>,
) -> Result<Option<u64>, String> {
    blocking(state, move |cnx| {
        serve_connectiondump_cpumemstats(cnx, timestamp, tolerance)
    })
    .await
}

pub fn serve_connectiondump_runningqueries(
    cnx: &Connection,
    tolerance: u64,
    timestamp: u64,
) -> Result<Option<u64>, String> {
    store::connectiondump::get_connectiondump_runningqueries(cnx, timestamp, tolerance)
        .map_err(|e| format!("Error during resolving the incidents's running queries: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn connectiondump_runningqueries(
    tolerance: u64,
    timestamp: u64,
    state: State<'_, Mutex<AppState>>,
) -> Result<Option<u64>, String> {
    blocking(state, move |cnx| {
        serve_connectiondump_runningqueries(cnx, tolerance, timestamp)
    })
    .await
}
