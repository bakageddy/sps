use crate::handlers::types::{FragFlag, FragPoint, FragSnapshot};
use crate::parser::query::FragmentationRatioEntry;
use crate::store;
use duckdb::Connection;
#[cfg(not(target_os = "emscripten"))]
use {super::blocking, crate::types::AppState, std::sync::Mutex, tauri::State};

pub fn serve_fragmentation_snapshots(cnx: &Connection) -> Result<Vec<FragSnapshot>, String> {
    store::fragmentation_ratio::get_fragmentation_snapshots(cnx)
        .map_err(|e| format!("Failed to get the fragmentation snapshots from the database: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[tauri::command]
pub async fn fragmentation_snapshots(
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<FragSnapshot>, String> {
    blocking(state, serve_fragmentation_snapshots).await
}

pub fn serve_fragmentation_indices(
    cnx: &Connection,
    timestamp: u64,
) -> Result<Vec<FragmentationRatioEntry<'static>>, String> {
    store::fragmentation_ratio::get_fragmentation_indices(cnx, timestamp)
        .map_err(|e| format!("Failed to get the fragmentation indices from the database: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[tauri::command]
pub async fn fragmentation_indices(
    timestamp: u64,
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<FragmentationRatioEntry<'static>>, String> {
    blocking(state, move |cnx| {
        serve_fragmentation_indices(cnx, timestamp)
    })
    .await
}

pub fn serve_fragmentation_index_series(
    cnx: &Connection,
    schema: String,
    table: String,
    index: String,
) -> Result<Vec<FragPoint>, String> {
    store::fragmentation_ratio::get_fragmentation_series(cnx, schema, table, index)
        .map_err(|e| format!("Failed to get the fragmentation ratio series from the database: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[tauri::command]
pub async fn fragmentation_index_series(
    schema: String,
    table: String,
    index: String,
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<FragPoint>, String> {
    blocking(state, move |cnx| {
        serve_fragmentation_index_series(cnx, schema, table, index)
    })
    .await
}

pub fn serve_fragmentation_flagged(
    cnx: &Connection,
    min_pages: u64,
    min_ratio: f32,
) -> Result<Vec<FragFlag>, String> {
    store::fragmentation_ratio::get_fragmentation_flagged(cnx, min_pages, min_ratio).map_err(|e| {
        format!("Failed to get the fragmentation ratio flagged from the database: {e}")
    })
}

#[cfg(not(target_os = "emscripten"))]
#[tauri::command]
pub async fn fragmentation_flagged(
    min_pages: u64,
    min_ratio: f32,
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<FragFlag>, String> {
    blocking(state, move |cnx| {
        serve_fragmentation_flagged(cnx, min_pages, min_ratio)
    })
    .await
}
