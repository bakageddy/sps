use crate::{
    handlers::types::{
        BlockingSnapshot, MSSQLLongRunningQuery, MSSQLLongRunningTxn, MSSQLSnapshot,
        PGSQLLongRunningQuery, PGSQLSnapshot, SPWho2Snapshot,
    },
    parser::query::{BlockingQuery, MSSQLQuery, PGSQLQuery, SPWho2Query},
    store::{self, tables::Tables},
};
use duckdb::Connection;
#[cfg(not(target_os = "emscripten"))]
use {
    super::blocking, crate::types::AppState, std::sync::Mutex, tauri::State, tracing::instrument,
};

pub fn serve_runningquery_pgsql_snapshots(cnx: &Connection) -> Result<Vec<PGSQLSnapshot>, String> {
    store::query::get_pgsql_snapshots(cnx, Tables::RunningQueryPGSQL)
        .map_err(|e| format!("Error during fetching pgsql running query snapshots: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn runningquery_pgsql_snapshots(
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<PGSQLSnapshot>, String> {
    blocking(state, serve_runningquery_pgsql_snapshots).await
}

pub fn serve_runningquery_mssql_snapshots(cnx: &Connection) -> Result<Vec<MSSQLSnapshot>, String> {
    store::query::get_mssql_snapshots(cnx, Tables::RunningQueryMSSQL)
        .map_err(|e| format!("Error during fetching MSSQL snapshots from database: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn runningquery_mssql_snapshots(
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<MSSQLSnapshot>, String> {
    blocking(state, serve_runningquery_mssql_snapshots).await
}

pub fn serve_runningquery_mssql_blocking_snapshots(
    cnx: &Connection,
) -> Result<Vec<BlockingSnapshot>, String> {
    store::query::get_mssql_blocking_snapshots(cnx, Tables::RunningQueryBlockingMSSQL)
        .map_err(|e| format!("Error during fetching MSSQL Blocking snapshots from database: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn runningquery_mssql_blocking_snapshots(
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<BlockingSnapshot>, String> {
    blocking(state, serve_runningquery_mssql_blocking_snapshots).await
}

pub fn serve_runningquery_spwho2_snapshots(
    cnx: &Connection,
) -> Result<Vec<SPWho2Snapshot>, String> {
    store::query::get_mssql_spwho2_snapshots(cnx)
        .map_err(|e| format!("Error during fetching MSSQL Blocking snapshots from database: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn runningquery_spwho2_snapshots(
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<SPWho2Snapshot>, String> {
    blocking(state, serve_runningquery_spwho2_snapshots).await
}

pub fn serve_runningquery_pgsql_queries(
    cnx: &Connection,
    timestamp: u64,
) -> Result<Vec<PGSQLQuery<'static>>, String> {
    store::query::get_pgsql_queries(cnx, Tables::RunningQueryPGSQL, timestamp)
        .map_err(|e| format!("Error during fetching PGSQL queries from database: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn runningquery_pgsql_queries(
    timestamp: u64,
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<PGSQLQuery<'static>>, String> {
    blocking(state, move |cnx| {
        serve_runningquery_pgsql_queries(cnx, timestamp)
    })
    .await
}

pub fn serve_runningquery_mssql_queries(
    cnx: &Connection,
    timestamp: u64,
) -> Result<Vec<MSSQLQuery<'static>>, String> {
    store::query::get_mssql_queries(cnx, Tables::RunningQueryMSSQL, timestamp)
        .map_err(|e| format!("Error during fetching MSSQL queries from database: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn runningquery_mssql_queries(
    timestamp: u64,
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<MSSQLQuery<'static>>, String> {
    blocking(state, move |cnx| {
        serve_runningquery_mssql_queries(cnx, timestamp)
    })
    .await
}

pub fn serve_runningquery_spwho2(
    cnx: &Connection,
    timestamp: u64,
) -> Result<Vec<SPWho2Query<'static>>, String> {
    store::query::get_mssql_spwho2(cnx, timestamp)
        .map_err(|e| format!("Error during fetching MSSQL queries from database: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn runningquery_spwho2(
    timestamp: u64,
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<SPWho2Query<'static>>, String> {
    blocking(state, move |cnx| serve_runningquery_spwho2(cnx, timestamp)).await
}

pub fn serve_runningquery_mssql_blocking(
    cnx: &Connection,
    timestamp: u64,
) -> Result<Vec<BlockingQuery<'static>>, String> {
    store::query::get_mssql_blocking(cnx, Tables::RunningQueryBlockingMSSQL, timestamp)
        .map_err(|e| format!("Error during fetching MSSQL queries from database: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn runningquery_mssql_blocking(
    timestamp: u64,
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<BlockingQuery<'static>>, String> {
    blocking(state, move |cnx| {
        serve_runningquery_mssql_blocking(cnx, timestamp)
    })
    .await
}

pub fn serve_runningquery_mssql_longrunning(
    cnx: &Connection,
) -> Result<Vec<MSSQLLongRunningQuery>, String> {
    store::query::get_mssql_long_running(cnx, Tables::RunningQueryMSSQL)
        .map_err(|e| format!("Error during fetching MSSQL Long running queries from database: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn runningquery_mssql_longrunning(
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<MSSQLLongRunningQuery>, String> {
    blocking(state, serve_runningquery_mssql_longrunning).await
}

pub fn serve_runningquery_pgsql_longrunning(
    cnx: &Connection,
) -> Result<Vec<PGSQLLongRunningQuery>, String> {
    store::query::get_pgsql_long_running(cnx, Tables::RunningQueryPGSQL)
        .map_err(|e| format!("Error during fetching PGSQL long running queries from database: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn runningquery_pgsql_longrunning(
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<PGSQLLongRunningQuery>, String> {
    blocking(state, serve_runningquery_pgsql_longrunning).await
}

pub fn serve_runningquery_mssql_longtxns(
    cnx: &Connection,
) -> Result<Vec<MSSQLLongRunningTxn>, String> {
    store::query::get_mssql_long_running_txn(cnx, Tables::RunningQueryMSSQL)
        .map_err(|e| format!("Error during fetching MSSQL long running txn from database: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn runningquery_mssql_longtxns(
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<MSSQLLongRunningTxn>, String> {
    blocking(state, serve_runningquery_mssql_longtxns).await
}
