use std::sync::{Arc, Mutex};

use reqwest::Url;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio_util::sync::CancellationToken;
use tracing::warn;

use super::client::GlowrootClient;
use super::events::{Event, EventSink, Started};
use super::glowroot as api;
use super::run::{RunContext, SingleTrace, fetch_one, now_ms, run};
use super::session::Session;
use super::types::{Agent, AgentLayout, Collector, IngestConfig, IngestRun, TraceCount};
use crate::store::{self, Store};
use crate::types::AppState;

/// Emits the run's events to the frontend.
struct TauriSink(AppHandle);

impl EventSink for TauriSink {
    fn emit(&self, event: Event) {
        let name = event.name();
        let sent = match &event {
            Event::Started(payload) => self.0.emit(name, payload),
            Event::Listing(payload) => self.0.emit(name, payload),
            Event::Listed(payload) => self.0.emit(name, payload),
            Event::Progress(payload) => self.0.emit(name, payload),
            Event::Problem(payload) => self.0.emit(name, payload),
            Event::Finished(payload) => self.0.emit(name, payload),
        };
        if let Err(error) = sent {
            warn!("could not emit {name}: {error}");
        }
    }
}

/// The connected session, or the reason there is none. The lock is held only
/// for the clone, never across an `.await`.
fn current_session(state: &State<'_, Mutex<AppState>>) -> Result<Session, String> {
    state
        .lock()
        .unwrap()
        .glowroot
        .session()
        .ok_or_else(|| "Not connected: connect to a collector first".to_owned())
}

#[tauri::command]
pub async fn glowroot_connect(
    url: String,
    state: State<'_, Mutex<AppState>>,
) -> Result<Collector, String> {
    let url = Url::parse(url.trim()).map_err(|e| format!("Invalid collector URL: {e}"))?;
    let client = GlowrootClient::new(url).map_err(|e| e.to_string())?;

    // The latest attempt wins: this cancels one still in flight. The session
    // is stored only once the collector has answered.
    let token = state.lock().unwrap().glowroot.begin_connect();
    let collector = api::connect(&client, &token)
        .await
        .map_err(|e| format!("Failed to connect to glowroot: {e}"))?;

    let connected = state
        .lock()
        .unwrap()
        .glowroot
        .finish_connect(Session::new(client, token));
    if !connected {
        return Err("Connection attempt superseded by a newer one".to_owned());
    }
    Ok(collector)
}

#[tauri::command]
pub async fn glowroot_login(
    username: String,
    password: String,
    state: State<'_, Mutex<AppState>>,
) -> Result<Collector, String> {
    let session = current_session(&state)?;
    api::login(&session.client, &username, &password, &session.token)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn glowroot_disconnect(state: State<'_, Mutex<AppState>>) -> Result<(), String> {
    let previous = state.lock().unwrap().glowroot.disconnect();
    if let Some(session) = previous {
        // Best effort, and nobody should wait for an unreachable collector. The
        // session token is already cancelled, so this request gets its own.
        tauri::async_runtime::spawn(async move {
            let _ = api::logout(&session.client, &CancellationToken::new()).await;
        });
    }
    Ok(())
}

#[tauri::command]
pub async fn glowroot_agents(
    top_level_id: Option<String>,
    from: u64,
    to: u64,
    state: State<'_, Mutex<AppState>>,
) -> Result<Vec<Agent>, String> {
    let session = current_session(&state)?;
    api::agents(
        &session.client,
        from,
        to,
        top_level_id.as_deref(),
        &session.token,
    )
    .await
    .map_err(|e| format!("Failed to fetch agents from glowroot: {e}"))
}

#[tauri::command]
pub async fn glowroot_agent_layout(
    agent_rollup_id: String,
    state: State<'_, Mutex<AppState>>,
) -> Result<AgentLayout, String> {
    let session = current_session(&state)?;
    api::agent_layout(&session.client, &agent_rollup_id, &session.token)
        .await
        .map_err(|e| format!("Failed to fetch agent layout from glowroot: {e}"))
}

#[tauri::command]
pub async fn glowroot_count(
    state: State<'_, Mutex<AppState>>,
    options: IngestConfig,
) -> Result<Vec<TraceCount>, String> {
    let session = current_session(&state)?;
    api::count(&session.client, &options, &session.token)
        .await
        .map_err(|e| format!("Failed to count traces on glowroot: {e}"))
}

/// What must hold before anything is registered.
pub(crate) fn validate(options: &IngestConfig) -> Result<(), String> {
    if options.transaction_types.is_empty() {
        return Err("Pick at least one transaction type".to_owned());
    }
    if !options.slow && !options.error {
        return Err("Pick slow traces, error traces, or both".to_owned());
    }
    if options.to == 0 || options.from >= options.to {
        return Err("The time window must end after it starts".to_owned());
    }
    if !(1..=32).contains(&options.workers) {
        return Err("Workers must be between 1 and 32".to_owned());
    }
    if options
        .requests_per_second
        .is_some_and(|rate| !(1..=1000).contains(&rate))
    {
        return Err("Requests per second must be between 1 and 1000".to_owned());
    }
    if options.max_traces == 0 {
        return Err("Max traces must be at least 1".to_owned());
    }
    if let Some(high) = options.duration_millis_high
        && high <= options.duration_millis_low
    {
        return Err("The maximum duration must be above the minimum".to_owned());
    }
    Ok(())
}

/// Insert the run row. Anything still marked running is left over from an app
/// that died, because a run holds the single slot for as long as it goes.
async fn register(store: Store, session: &Session, options: &IngestConfig) -> Result<u64, String> {
    let url = session
        .client
        .base_url()
        .as_str()
        .trim_end_matches('/')
        .to_owned();
    let agent = options.agent_rollup_id.clone();
    let json = serde_json::to_string(options).map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || -> Result<u64, store::error::Error> {
        let cnx = store.get()?;
        store::glowroot::fail_interrupted(&cnx)?;
        store::glowroot::begin_run(&cnx, &url, &agent, now_ms(), &json)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("Failed to register the run: {e}"))
}

#[tauri::command]
pub async fn glowroot_ingest(
    options: IngestConfig,
    app: AppHandle,
    state: State<'_, Mutex<AppState>>,
) -> Result<u64, String> {
    validate(&options)?;
    let session = current_session(&state)?;
    let (token, store) = {
        let mut app_state = state.lock().unwrap();
        let token = app_state
            .glowroot
            .reserve_run(&session)
            .map_err(str::to_owned)?;
        (token, app_state.store.clone())
    };

    let run_id = match register(store.clone(), &session, &options).await {
        Ok(id) => id,
        Err(error) => {
            state.lock().unwrap().glowroot.end_run();
            return Err(error);
        }
    };
    state.lock().unwrap().glowroot.set_run_id(run_id);

    let sink: Arc<dyn EventSink> = Arc::new(TauriSink(app.clone()));
    sink.emit(Event::Started(Started { run_id }));

    let ctx = RunContext {
        run_id,
        client: session.client.clone(),
        store,
        config: options,
        sink,
        cancel: token,
    };
    tauri::async_runtime::spawn(async move {
        run(&ctx).await;
        let state = app.state::<Mutex<AppState>>();
        state.lock().unwrap().glowroot.end_run();
    });
    Ok(run_id)
}

#[tauri::command]
pub async fn glowroot_cancel(run_id: u64, state: State<'_, Mutex<AppState>>) -> Result<(), String> {
    state.lock().unwrap().glowroot.cancel_run(run_id);
    Ok(())
}

/// Fetch one trace with everything it has, replacing an earlier copy. The
/// points table says whether its detail calls need `check-live-traces`.
#[tauri::command]
pub async fn glowroot_fetch_trace(
    agent_id: String,
    trace_id: String,
    state: State<'_, Mutex<AppState>>,
) -> Result<SingleTrace, String> {
    let session = current_session(&state)?;
    let store = state.lock().unwrap().store.clone();
    let lookup = {
        let (store, trace_id, agent_id) = (store.clone(), trace_id.clone(), agent_id.clone());
        tauri::async_runtime::spawn_blocking(move || {
            let cnx = store.get()?;
            store::glowroot::find_point(&cnx, &trace_id, Some(&agent_id))
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?
    };
    let check_live = lookup.is_some_and(|(_, check_live)| check_live);
    fetch_one(
        &session.client,
        &store,
        &agent_id,
        &trace_id,
        check_live,
        &session.token,
    )
    .await
    .map_err(|e| format!("Failed to fetch trace {trace_id}: {e}"))?
    .ok_or_else(|| format!("The collector no longer has trace {trace_id}"))
}

#[tauri::command]
pub async fn glowroot_runs(state: State<'_, Mutex<AppState>>) -> Result<Vec<IngestRun>, String> {
    let (store, running) = {
        let app_state = state.lock().unwrap();
        (app_state.store.clone(), app_state.glowroot.has_run())
    };
    tauri::async_runtime::spawn_blocking(move || -> Result<Vec<IngestRun>, store::error::Error> {
        let cnx = store.get()?;
        if !running {
            store::glowroot::fail_interrupted(&cnx)?;
        }
        store::glowroot::runs(&cnx)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("Failed to read the run history: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options() -> IngestConfig {
        serde_json::from_value(serde_json::json!({
            "agentRollupId": "a", "transactionTypes": ["Web"], "transactionName": null,
            "slow": true, "error": false, "from": 1000, "to": 2000,
            "durationMillisLow": 0, "durationMillisHigh": null, "maxTraces": 10,
            "workers": 4, "entries": true, "queries": true, "profiles": true,
            "skipExisting": true, "headline": null, "user": null,
            "errorMessage": null, "attribute": null
        }))
        .unwrap()
    }

    #[test]
    fn good_options_pass() {
        assert!(validate(&options()).is_ok());
    }

    #[test]
    fn each_bad_option_is_refused_before_anything_is_registered() {
        let bad = |change: fn(&mut IngestConfig)| {
            let mut o = options();
            change(&mut o);
            validate(&o).unwrap_err()
        };
        assert!(bad(|o| o.transaction_types.clear()).contains("transaction type"));
        assert!(bad(|o| (o.slow, o.error) = (false, false)).contains("slow traces"));
        assert!(bad(|o| o.to = 0).contains("window"));
        assert!(bad(|o| o.from = o.to).contains("window"));
        assert!(bad(|o| o.workers = 0).contains("Workers"));
        assert!(bad(|o| o.workers = 33).contains("Workers"));
        assert!(bad(|o| o.max_traces = 0).contains("Max traces"));
        assert!(bad(|o| o.requests_per_second = Some(0)).contains("Requests per second"));
        assert!(bad(|o| o.requests_per_second = Some(5000)).contains("Requests per second"));
        assert!(bad(|o| o.duration_millis_high = Some(0)).contains("maximum duration"));
    }
}
