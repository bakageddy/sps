// The serde shapes the frontend receives: shared with the browser module.
pub mod types;

// Each command is a plain `serve_<command>(cnx, args…)` that both builds
// call, with its `#[tauri::command]` wrapper right below it (desktop only).
// The browser module's dispatcher (web.rs) calls the `serve_*` fns directly.
pub mod connectiondump;
pub mod cpumemstats;
pub mod cpumonitoring;
pub mod database;
pub mod fragmentation_ratio;
pub mod healthmeter;
pub mod notes;
pub mod runningquery;
pub mod sql;
pub mod stuckquery;
pub mod stuckthread;
pub mod threaddump;

// Parsing needs the window for progress events: desktop only; web.rs has its
// own parse_logs.
#[cfg(not(target_os = "emscripten"))]
pub mod parse;

/// Run `serve` on a pooled connection on Tauri's blocking pool, for the
/// desktop wrappers. DuckDB has no async API, so every query command is async
/// and blocks there instead: a slow query never freezes the webview, and the
/// several-at-once fetches of a page run in parallel instead of queuing on
/// the main thread. The state's Mutex guard is a temporary dropped at the end
/// of the `let`, never held across the `.await`.
#[cfg(not(target_os = "emscripten"))]
pub(crate) async fn blocking<T, F>(
    state: tauri::State<'_, std::sync::Mutex<crate::types::AppState>>,
    serve: F,
) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&duckdb::Connection) -> Result<T, String> + Send + 'static,
{
    let cnx = state
        .lock()
        .unwrap()
        .store
        .get()
        .map_err(|e| format!("Error during obtaining database connection: {e}"))?;
    tauri::async_runtime::spawn_blocking(move || serve(&cnx))
        .await
        .map_err(|e| e.to_string())?
}
