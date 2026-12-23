use crate::{
    handlers::types::{ThreadDumpPoint, ThreadDumpSummary, ThreadDumpThread},
    parser::threaddump::Element,
    store::threaddump::{
        get_thread_points, get_thread_trace, get_threaddump, get_threaddump_summary,
    },
};
use duckdb::Connection;
#[cfg(not(target_os = "emscripten"))]
use {
    super::blocking, crate::types::AppState, std::sync::Mutex, tauri::State, tracing::instrument,
};

pub fn serve_threaddump_dumps(cnx: &Connection) -> Result<Vec<ThreadDumpSummary>, String> {
    get_threaddump_summary(cnx)
        .map_err(|e| format!("Error during fetching Thread Dump Summary: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn threaddump_dumps(
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<ThreadDumpSummary>, String> {
    blocking(state, serve_threaddump_dumps).await
}

pub fn serve_threaddump_threads(
    cnx: &Connection,
    timestamp: u64,
) -> Result<Vec<ThreadDumpThread>, String> {
    get_threaddump(cnx, timestamp).map_err(|e| format!("Error during fetching Thread Dump: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn threaddump_threads(
    timestamp: u64,
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<ThreadDumpThread>, String> {
    blocking(state, move |cnx| serve_threaddump_threads(cnx, timestamp)).await
}

pub fn serve_threaddump_trace(
    cnx: &Connection,
    tid: u64,
    timestamp: u64,
) -> Result<Vec<Element<'static>>, String> {
    get_thread_trace(cnx, timestamp, tid)
        .map_err(|e| format!("Error during fetching stacktrace from database: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn threaddump_trace(
    tid: u64,
    timestamp: u64,
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<Element<'static>>, String> {
    blocking(state, move |cnx| {
        serve_threaddump_trace(cnx, tid, timestamp)
    })
    .await
}

pub fn serve_threaddump_thread_series(
    cnx: &Connection,
    tid: u64,
) -> Result<Vec<ThreadDumpPoint>, String> {
    get_thread_points(cnx, tid)
        .map_err(|e| format!("Error during fetching thread points from database: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn threaddump_thread_series(
    tid: u64,
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<ThreadDumpPoint>, String> {
    blocking(state, move |cnx| serve_threaddump_thread_series(cnx, tid)).await
}
