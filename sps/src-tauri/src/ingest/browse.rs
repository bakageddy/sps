//! Commands of the trace view: they read what runs stored, so they work with
//! no collector connected. Fetching a trace is `glowroot_fetch_trace`.

use std::sync::Mutex;

use tauri::State;

use super::profile::{ProfileTree, flatten_profile};
use crate::store::glowroot_view::{
    self as view, Facet, ScatterFilter, ScatterPoint, Scope, TraceDetail, Transactions,
};
use crate::store::{self, Store};
use crate::types::AppState;

/// Run `read` on a pooled connection off the async runtime.
async fn read<T, F>(state: &State<'_, Mutex<AppState>>, what: &str, read: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&duckdb::Connection) -> Result<T, String> + Send + 'static,
{
    let store: Store = state.lock().unwrap().store.clone();
    let what = what.to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        let cnx = store
            .get()
            .map_err(|e| format!("Failed to read {what}: {e}"))?;
        read(&cnx).map_err(|e| format!("Failed to read {what}: {e}"))
    })
    .await
    .map_err(|e| e.to_string())?
}

fn db(error: store::error::Error) -> String {
    error.to_string()
}

#[tauri::command]
pub async fn glowroot_facets(state: State<'_, Mutex<AppState>>) -> Result<Vec<Facet>, String> {
    read(&state, "the stored agents", |cnx| {
        view::facets(cnx).map_err(db)
    })
    .await
}

#[tauri::command]
pub async fn glowroot_transactions(
    scope: Scope,
    state: State<'_, Mutex<AppState>>,
) -> Result<Transactions, String> {
    read(&state, "the transactions", move |cnx| {
        view::transactions(cnx, &scope).map_err(db)
    })
    .await
}

#[tauri::command]
pub async fn glowroot_scatter(
    scope: Scope,
    filter: ScatterFilter,
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<ScatterPoint>, String> {
    read(&state, "the traces", move |cnx| {
        view::scatter(cnx, &scope, &filter).map_err(db)
    })
    .await
}

#[tauri::command]
pub async fn glowroot_trace_detail(
    agent_id: String,
    trace_id: String,
    state: State<'_, Mutex<AppState>>,
) -> Result<Option<TraceDetail>, String> {
    read(&state, "the trace", move |cnx| {
        view::trace_detail(cnx, &agent_id, &trace_id).map_err(db)
    })
    .await
}

#[tauri::command]
pub async fn glowroot_trace_profile(
    trace_key: u64,
    kind: String,
    state: State<'_, Mutex<AppState>>,
) -> Result<Option<ProfileTree>, String> {
    if kind != "main" && kind != "aux" {
        return Err(format!("Unknown profile kind {kind:?}: main or aux"));
    }
    read(
        &state,
        "the profile",
        move |cnx| match view::profile_text(cnx, trace_key, &kind).map_err(db)? {
            Some(text) => flatten_profile(&text)
                .map(Some)
                .map_err(|e| format!("the stored profile is not readable: {e}")),
            None => Ok(None),
        },
    )
    .await
}
