use crate::{
    handlers::types::{CPUMemoryDumpSummary, CPUMemoryPoint, ProcessSeries, ProcessUsage},
    store,
};
use duckdb::Connection;
#[cfg(not(target_os = "emscripten"))]
use {
    super::blocking, crate::types::AppState, std::sync::Mutex, tauri::State, tracing::instrument,
};

pub fn serve_cpumem_dumps(cnx: &Connection) -> Result<Vec<CPUMemoryDumpSummary>, String> {
    store::cpumemstats::get_cpu_memory_summary(cnx)
        .map_err(|e| format!("Error during fetching cpumemstats dump summary: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn cpumem_dumps(
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<CPUMemoryDumpSummary>, String> {
    blocking(state, serve_cpumem_dumps).await
}

pub fn serve_cpumem_cpu_processes(
    cnx: &Connection,
    timestamp: u64,
) -> Result<Vec<ProcessUsage>, String> {
    store::cpumemstats::get_cpu_processes(cnx, timestamp)
        .map_err(|e| format!("Error during fetching cpumemstats dump summary: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn cpumem_cpu_processes(
    timestamp: u64,
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<ProcessUsage>, String> {
    blocking(state, move |cnx| serve_cpumem_cpu_processes(cnx, timestamp)).await
}

pub fn serve_cpumem_mem_processes(
    cnx: &Connection,
    timestamp: u64,
) -> Result<Vec<ProcessUsage>, String> {
    store::cpumemstats::get_mem_processes(cnx, timestamp)
        .map_err(|e| format!("Error during fetching cpumemstats dump summary: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn cpumem_mem_processes(
    timestamp: u64,
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<ProcessUsage>, String> {
    blocking(state, move |cnx| serve_cpumem_mem_processes(cnx, timestamp)).await
}

pub fn serve_cpumem_series(cnx: &Connection, pid: u64) -> Result<ProcessSeries, String> {
    store::cpumemstats::get_cpumem_series(cnx, pid)
        .map_err(|e| format!("Error during fetching cpumemstats series: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn cpumem_series(
    pid: u64,
    state: State<'_, Mutex<AppState>>,
) -> Result<ProcessSeries, String> {
    blocking(state, move |cnx| serve_cpumem_series(cnx, pid)).await
}

pub fn serve_cpumem_path_series(
    cnx: &Connection,
    path: Option<String>,
    name: Option<String>,
) -> Result<ProcessSeries, String> {
    store::cpumemstats::get_cpumem_path_series(cnx, path, name)
        .map_err(|e| format!("Error during fetching cpumemstats series: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn cpumem_path_series(
    path: Option<String>,
    name: Option<String>,
    state: State<'_, Mutex<AppState>>,
) -> Result<ProcessSeries, String> {
    blocking(state, move |cnx| serve_cpumem_path_series(cnx, path, name)).await
}

pub fn serve_cpumem_total_cpu(cnx: &Connection) -> Result<Vec<CPUMemoryPoint>, String> {
    store::cpumemstats::get_cpumem_cpu_total_series(cnx)
        .map_err(|e| format!("Error during fetching cpumemstats series: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn cpumem_total_cpu(
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<CPUMemoryPoint>, String> {
    blocking(state, serve_cpumem_total_cpu).await
}

pub fn serve_cpumem_total_memory(cnx: &Connection) -> Result<Vec<CPUMemoryPoint>, String> {
    store::cpumemstats::get_cpumem_mem_total_series(cnx)
        .map_err(|e| format!("Error during fetching cpumemstats series: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn cpumem_total_memory(
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<CPUMemoryPoint>, String> {
    blocking(state, serve_cpumem_total_memory).await
}
