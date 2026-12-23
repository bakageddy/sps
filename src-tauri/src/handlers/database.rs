// These work on the Store itself, not a connection. Opening or saving a file
// is desktop-only: the browser's database lives in memory (web.rs answers
// those two commands itself).

use crate::store::Store;
#[cfg(not(target_os = "emscripten"))]
use {
    crate::handlers::types::DatabaseInfo, crate::types::AppState, std::sync::Mutex,
    tracing::instrument,
};

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub fn open_database(
    path: Option<String>,
    state: tauri::State<'_, Mutex<AppState>>,
) -> Result<DatabaseInfo, String> {
    let store = match Store::init(path.as_ref()) {
        Ok(store) => store,
        Err(e) => return Err(e.to_string()),
    };

    let mut guard = state.lock().unwrap();
    guard.store = store;
    drop(guard);

    Ok(DatabaseInfo { path })
}

#[cfg(not(target_os = "emscripten"))]
#[tauri::command]
pub fn save_database(path: String, state: tauri::State<'_, Mutex<AppState>>) -> Result<(), String> {
    state
        .lock()
        .unwrap()
        .store
        .persist(path)
        .map_err(|e| e.to_string())
}

/// The database file's path; None for an in-memory database.
pub fn serve_database_info(store: &Store) -> Result<Option<String>, String> {
    store.path().map_err(|e| e.to_string())
}

#[cfg(not(target_os = "emscripten"))]
#[instrument(skip(state))]
#[tauri::command]
pub fn database_info(state: tauri::State<'_, Mutex<AppState>>) -> Result<Option<String>, String> {
    serve_database_info(&state.lock().unwrap().store)
}
