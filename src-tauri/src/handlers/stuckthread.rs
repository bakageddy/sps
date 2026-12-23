use crate::{handlers::types::AggregatedStuckthread, parser::stuckthread::Frame, store};
use duckdb::Connection;
#[cfg(not(target_os = "emscripten"))]
use {
    super::blocking, crate::types::AppState, std::sync::Mutex, tauri::State, tracing::instrument,
};

pub fn serve_stuckthread_listview(
    cnx: &Connection,
    from: Option<u64>,
    to: Option<u64>,
) -> Result<Vec<AggregatedStuckthread>, String> {
    store::stuckthread::get_stuckthread_aggregates(cnx, from, to)
        .map_err(|e| format!("Error during fetching stuckthread aggregates: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn stuckthread_listview(
    from: Option<u64>,
    to: Option<u64>,
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<AggregatedStuckthread>, String> {
    blocking(state, move |cnx| serve_stuckthread_listview(cnx, from, to)).await
}

/// `Frame<'a>` comes back owned, hence `'static`.
pub fn serve_stuckthread_trace(
    cnx: &Connection,
    tid: u64,
    timestamp: u64,
) -> Result<Vec<Frame<'static>>, String> {
    store::stuckthread::get_stuckthread_trace(cnx, tid, timestamp)
        .map_err(|e| format!("Error during fetching stuckthread stacktrace: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub async fn stuckthread_trace(
    tid: u64,
    timestamp: u64,
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<Frame<'static>>, String> {
    blocking(state, move |cnx| {
        serve_stuckthread_trace(cnx, tid, timestamp)
    })
    .await
}
