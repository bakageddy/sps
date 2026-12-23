use crate::handlers::types::IngestEvent;
use crate::types::{AppState, Selection};
use crate::util;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::mpsc;
use tauri::AppHandle;
use tauri::Emitter;
use tracing::instrument;

#[instrument(skip(state))]
#[tauri::command]
pub async fn parse_logs(
    path: String,
    state: tauri::State<'_, Mutex<AppState>>,
    app_handle: AppHandle,
) -> Result<(), String> {
    let store = state.lock().unwrap().store.clone();
    tauri::async_runtime::spawn_blocking(move || {
        // The parse queues its progress; this thread hands it to the window.
        // Start and Finished go through the same queue, so they stay in order
        // around the file events.
        let (events, received) = mpsc::channel::<IngestEvent>();
        let forward = std::thread::spawn(move || {
            for event in received {
                let _ = app_handle.emit(event.name(), &event);
            }
        });

        let _ = events.send(IngestEvent::Start {
            path: PathBuf::from(&path),
        });
        let result = util::parse_and_persist(
            path.clone(),
            store,
            Some(events.clone()),
            None,
            &Selection::ALL,
            None,
        );
        if result.is_ok() {
            let _ = events.send(IngestEvent::Finished);
        }
        // the last sender gone ends the forwarding loop
        drop(events);
        let _ = forward.join();

        result.map_err(|e| format!("Error during parsing {path}: {e}"))
    })
    .await
    .map_err(|e| e.to_string())?
}
