use crate::handlers::types::Note;
use crate::store::note;
use duckdb::Connection;
#[cfg(not(target_os = "emscripten"))]
use {super::blocking, crate::types::AppState, std::sync::Mutex, tauri::State};

pub fn serve_notes_list(cnx: &Connection) -> Result<Vec<Note>, String> {
    note::get_notes(cnx).map_err(|e| format!("Failed to fetch notes: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[tauri::command]
pub async fn notes_list(state: State<'_, Mutex<AppState>>) -> Result<Vec<Note>, String> {
    blocking(state, serve_notes_list).await
}

pub fn serve_notes_upsert(cnx: &Connection, note: Note) -> Result<(), String> {
    note::upsert(cnx, note).map_err(|e| format!("Error during updating/insering note: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[tauri::command]
pub async fn notes_upsert(note: Note, state: State<'_, Mutex<AppState>>) -> Result<(), String> {
    blocking(state, move |cnx| serve_notes_upsert(cnx, note)).await
}

pub fn serve_notes_delete(cnx: &Connection, created_at: u64) -> Result<(), String> {
    note::delete(cnx, created_at).map_err(|e| format!("Error during delete: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[tauri::command]
pub async fn notes_delete(
    created_at: u64,
    state: State<'_, Mutex<AppState>>,
) -> Result<(), String> {
    blocking(state, move |cnx| serve_notes_delete(cnx, created_at)).await
}
