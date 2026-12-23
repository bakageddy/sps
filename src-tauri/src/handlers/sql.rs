use crate::handlers::types::{SQLResult, SQLTable};
use crate::store::sql;
use duckdb::Connection;
#[cfg(not(target_os = "emscripten"))]
use {super::blocking, crate::types::AppState, std::sync::Mutex, tauri::State};

pub fn serve_sql_schema(cnx: &Connection) -> Result<Vec<SQLTable>, String> {
    sql::get_schema(cnx).map_err(|e| format!("Error during fetching the schema: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[tauri::command]
pub async fn sql_schema(state: State<'_, Mutex<AppState>>) -> Result<Vec<SQLTable>, String> {
    blocking(state, serve_sql_schema).await
}

pub fn serve_sql_query(
    cnx: &Connection,
    sql: String,
    limit: u64,
    offset: u64,
) -> Result<Option<SQLResult>, String> {
    sql::execute_query(cnx, &sql, Some(limit), Some(offset))
        .map_err(|e| format!("Failed to execute query: {sql} due to {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[tauri::command]
pub async fn sql_query(
    state: State<'_, Mutex<AppState>>,
    sql: String,
    limit: u64,
    offset: u64,
) -> Result<Option<SQLResult>, String> {
    blocking(state, move |cnx| serve_sql_query(cnx, sql, limit, offset)).await
}

pub fn serve_sql_export_csv(cnx: &Connection, sql: String, path: String) -> Result<usize, String> {
    sql::export(cnx, &sql, &path)
        .map_err(|e| format!("Failed to export/execute query: {sql} to {path} due to {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[tauri::command]
pub async fn sql_export_csv(
    state: State<'_, Mutex<AppState>>,
    sql: String,
    path: String,
) -> Result<usize, String> {
    blocking(state, move |cnx| serve_sql_export_csv(cnx, sql, path)).await
}

/// The browser's export: the CSV as text, which the page downloads. Written
/// by the same COPY as the desktop export, to a scratch file in Emscripten's
/// in-memory file system, then read back and removed.
#[cfg(target_os = "emscripten")]
pub fn serve_sql_export_csv_text(cnx: &Connection, sql: String) -> Result<String, String> {
    const SCRATCH: &str = "/tmp/sps-export.csv";
    serve_sql_export_csv(cnx, sql, SCRATCH.to_owned())?;
    let text = std::fs::read_to_string(SCRATCH)
        .map_err(|e| format!("Failed to read the exported CSV back: {e}"));
    let _ = std::fs::remove_file(SCRATCH);
    text
}
