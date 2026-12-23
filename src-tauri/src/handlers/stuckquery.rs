use crate::handlers::types::{
    BlockingSnapshot, MSSQLLongRunningQuery, MSSQLLongRunningTxn, MSSQLSnapshot,
    PGSQLLongRunningQuery, PGSQLSnapshot,
};
use crate::parser::query::{BlockingQuery, MSSQLQuery, PGSQLQuery};
use crate::store;
use crate::store::tables::Tables;
use duckdb::Connection;
#[cfg(not(target_os = "emscripten"))]
use {
    super::blocking, crate::types::AppState, std::sync::Mutex, tauri::State, tracing::instrument,
};

pub fn serve_stuckquery_mssql_snapshots(cnx: &Connection) -> Result<Vec<MSSQLSnapshot>, String> {
    store::query::get_mssql_snapshots(cnx, Tables::StuckqueryMSSQL)
        .map_err(|e| format!("Error during fetching MSSQL snapshots from database: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn stuckquery_mssql_snapshots(
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<MSSQLSnapshot>, String> {
    blocking(state, serve_stuckquery_mssql_snapshots).await
}

pub fn serve_stuckquery_mssql_blocking_snapshots(
    cnx: &Connection,
) -> Result<Vec<BlockingSnapshot>, String> {
    store::query::get_mssql_blocking_snapshots(cnx, Tables::StuckqueryBlockingMSSQL)
        .map_err(|e| format!("Error during fetching MSSQL Blocking snapshots from database: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn stuckquery_mssql_blocking_snapshots(
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<BlockingSnapshot>, String> {
    blocking(state, serve_stuckquery_mssql_blocking_snapshots).await
}

pub fn serve_stuckquery_pgsql_snapshots(cnx: &Connection) -> Result<Vec<PGSQLSnapshot>, String> {
    store::query::get_pgsql_snapshots(cnx, Tables::StuckqueryPGSQL)
        .map_err(|e| format!("Error during fetching PGSQL snapshots from database: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn stuckquery_pgsql_snapshots(
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<PGSQLSnapshot>, String> {
    blocking(state, serve_stuckquery_pgsql_snapshots).await
}

pub fn serve_stuckquery_pgsql_queries(
    cnx: &Connection,
    timestamp: u64,
) -> Result<Vec<PGSQLQuery<'static>>, String> {
    store::query::get_pgsql_queries(cnx, Tables::StuckqueryPGSQL, timestamp)
        .map_err(|e| format!("Error during fetching PGSQL queries from database: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn stuckquery_pgsql_queries(
    timestamp: u64,
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<PGSQLQuery<'static>>, String> {
    blocking(state, move |cnx| {
        serve_stuckquery_pgsql_queries(cnx, timestamp)
    })
    .await
}

pub fn serve_stuckquery_mssql_queries(
    cnx: &Connection,
    timestamp: u64,
) -> Result<Vec<MSSQLQuery<'static>>, String> {
    store::query::get_mssql_queries(cnx, Tables::StuckqueryMSSQL, timestamp)
        .map_err(|e| format!("Error during fetching MSSQL queries from database: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn stuckquery_mssql_queries(
    timestamp: u64,
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<MSSQLQuery<'static>>, String> {
    blocking(state, move |cnx| {
        serve_stuckquery_mssql_queries(cnx, timestamp)
    })
    .await
}

pub fn serve_stuckquery_mssql_blocking(
    cnx: &Connection,
    timestamp: u64,
) -> Result<Vec<BlockingQuery<'static>>, String> {
    store::query::get_mssql_blocking(cnx, Tables::StuckqueryBlockingMSSQL, timestamp)
        .map_err(|e| format!("Error during fetching MSSQL queries from database: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn stuckquery_mssql_blocking(
    timestamp: u64,
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<BlockingQuery<'static>>, String> {
    blocking(state, move |cnx| {
        serve_stuckquery_mssql_blocking(cnx, timestamp)
    })
    .await
}

pub fn serve_stuckquery_mssql_longrunning(
    cnx: &Connection,
) -> Result<Vec<MSSQLLongRunningQuery>, String> {
    store::query::get_mssql_long_running(cnx, Tables::StuckqueryMSSQL)
        .map_err(|e| format!("Error during fetching MSSQL Long running queries from database: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn stuckquery_mssql_longrunning(
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<MSSQLLongRunningQuery>, String> {
    blocking(state, serve_stuckquery_mssql_longrunning).await
}

pub fn serve_stuckquery_pgsql_longrunning(
    cnx: &Connection,
) -> Result<Vec<PGSQLLongRunningQuery>, String> {
    store::query::get_pgsql_long_running(cnx, Tables::StuckqueryPGSQL)
        .map_err(|e| format!("Error during fetching PGSQL long running queries from database: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn stuckquery_pgsql_longrunning(
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<PGSQLLongRunningQuery>, String> {
    blocking(state, serve_stuckquery_pgsql_longrunning).await
}

pub fn serve_stuckquery_mssql_longtxns(
    cnx: &Connection,
) -> Result<Vec<MSSQLLongRunningTxn>, String> {
    store::query::get_mssql_long_running_txn(cnx, Tables::StuckqueryMSSQL)
        .map_err(|e| format!("Error during fetching MSSQL long running txn from database: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn stuckquery_mssql_longtxns(
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<MSSQLLongRunningTxn>, String> {
    blocking(state, serve_stuckquery_mssql_longtxns).await
}
