use crate::{
    handlers::types::{CPUPoint, CPUThread, DumpSummary},
    store::{self, types::Frame},
};
use duckdb::Connection;
#[cfg(not(target_os = "emscripten"))]
use {
    super::blocking, crate::types::AppState, std::sync::Mutex, tauri::State, tracing::instrument,
};

pub fn serve_cpu_stacktrace(
    cnx: &Connection,
    tid: u64,
    timestamp: u64,
) -> Result<Option<Vec<Frame>>, String> {
    store::cpumonitoring::get_stackframes(cnx, tid, timestamp)
        .map_err(|e| format!("Error during fetching stack frames from database due to: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn cpu_stacktrace(
    tid: u64,
    timestamp: u64,
    state: State<'_, Mutex<AppState>>,
) -> Result<Option<Vec<Frame>>, String> {
    blocking(state, move |cnx| serve_cpu_stacktrace(cnx, tid, timestamp)).await
}

pub fn serve_cpu_dumps(cnx: &Connection) -> Result<Vec<DumpSummary>, String> {
    store::cpumonitoring::get_cpu_dumps(cnx)
        .map_err(|e| format!("Error during fetching CPUMonitoring dump summary: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn cpu_dumps(state: State<'_, Mutex<AppState>>) -> Result<Vec<DumpSummary>, String> {
    blocking(state, serve_cpu_dumps).await
}

pub fn serve_cpu_dump_threads(cnx: &Connection, timestamp: u64) -> Result<Vec<CPUThread>, String> {
    store::cpumonitoring::get_cpu_dump_threads(cnx, timestamp)
        .map_err(|e| format!("Error during fetching CPUMonitoring dump summary: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn cpu_dump_threads(
    timestamp: u64,
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<CPUThread>, String> {
    blocking(state, move |cnx| serve_cpu_dump_threads(cnx, timestamp)).await
}

pub fn serve_cpu_series(cnx: &Connection, tid: u64) -> Result<Vec<CPUPoint>, String> {
    store::cpumonitoring::get_cpu_series(cnx, tid)
        .map_err(|e| format!("Error during fetching CPUMonitoring Series: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn cpu_series(
    tid: u64,
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<CPUPoint>, String> {
    blocking(state, move |cnx| serve_cpu_series(cnx, tid)).await
}
