use crate::store::healthmeter;
use duckdb::Connection;
#[cfg(not(target_os = "emscripten"))]
use {super::blocking, crate::types::AppState, std::sync::Mutex, tauri::State};

pub fn serve_healthmeter_info(cnx: &Connection) -> Result<Option<String>, String> {
    healthmeter::get_timezone_info(cnx)
        .map_err(|e| format!("Error during fetching healthmeter info: {e}"))
}

#[cfg(not(target_os = "emscripten"))]
#[tauri::command]
pub async fn healthmeter_info(state: State<'_, Mutex<AppState>>) -> Result<Option<String>, String> {
    blocking(state, serve_healthmeter_info).await
}
