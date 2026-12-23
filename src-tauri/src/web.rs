//! The browser module (wasm32-unknown-emscripten). See handoff/wasm-server.md.
//!
//! The worker calls two exports (defined in main.rs, bodies here):
//! - `sps_invoke(cmd, args_json) -> char*`: one command, the same names and
//!   camelCase arguments the frontend passes to Tauri's `invoke`. Returns
//!   `{"ok":true,"data":…}` or `{"ok":false,"error":"…"}`, owned by the caller.
//! - `sps_free(ptr)`: frees what `sps_invoke` returned.
//!
//! Progress goes out through `sps_emit(name, payload_json)`, imported from
//! web/library.js, which hands it to `Module.onEvent`.

use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, Receiver};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use tracing::level_filters::LevelFilter;

use crate::handlers::types::{DatabaseInfo, IngestEvent};
use crate::handlers::{
    connectiondump::*, cpumemstats::*, cpumonitoring::*, database::*, fragmentation_ratio::*,
    healthmeter::*, notes::*, runningquery::*, sql::*, stuckquery::*, stuckthread::*,
    threaddump::*,
};
use crate::store::Store;
use crate::types::Selection;
use crate::util;

unsafe extern "C" {
    fn sem_trywait(sem: *mut c_void) -> c_int;
    /// web/library.js
    fn sps_emit(name: *const c_char, payload: *const c_char);
}

/// Emscripten's libc without pthreads has no `sem_timedwait`, which DuckDB's
/// task scheduler links against. With `threads = 1` (Store::init) nothing
/// should wait on it; if something does, try once and return instead of
/// blocking forever.
#[unsafe(no_mangle)]
pub extern "C" fn sem_timedwait(sem: *mut c_void, _abstime: *const c_void) -> c_int {
    unsafe { sem_trywait(sem) }
}

thread_local! {
    /// The one database, in memory, created on the first command.
    static STORE: RefCell<Option<Store>> = const { RefCell::new(None) };
    /// The running parse's event queue, drained by `drain_events`.
    static EVENTS: RefCell<Option<Receiver<IngestEvent>>> = const { RefCell::new(None) };
}

/// Warnings to stderr, which Emscripten forwards to the console. Called once,
/// from `main`, when the runtime loads.
pub fn init_logging() {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_max_level(LevelFilter::WARN)
        .init();
}

/// The body of the `sps_invoke` export (main.rs): run `cmd` and wrap the
/// outcome, a panic included, in the reply envelope.
///
/// The exports themselves live in the bin crate: exported from this lib,
/// they would make cargo's cdylib build of it pull in DuckDB, which isn't
/// built position-independent, and that link fails.
///
/// # Safety
/// `cmd` and `args` are NUL-terminated UTF-8; `args` may be null (no
/// arguments).
pub unsafe fn reply(cmd: *const c_char, args: *const c_char) -> CString {
    let cmd = unsafe { CStr::from_ptr(cmd) }
        .to_string_lossy()
        .into_owned();
    let args = if args.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(args) }
            .to_string_lossy()
            .into_owned()
    };

    let outcome = catch_unwind(AssertUnwindSafe(|| invoke(&cmd, &args)))
        .unwrap_or_else(|panic| Err(format!("{cmd} panicked: {}", panic_message(&panic))));
    let reply = match outcome {
        Ok(data) => json!({ "ok": true, "data": data }),
        Err(error) => json!({ "ok": false, "error": error }),
    };
    // serde_json escapes NULs inside strings, so the text has none
    CString::new(reply.to_string()).unwrap_or_default()
}

fn panic_message(panic: &Box<dyn std::any::Any + Send>) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".to_owned())
}

/// Hand every queued event to JS now. `Context::emit` calls this after each
/// send: with no threads, nothing else could read the queue mid-parse.
pub fn drain_events() {
    EVENTS.with_borrow(|events| {
        if let Some(events) = events {
            for event in events.try_iter() {
                emit(&event);
            }
        }
    });
}

fn emit(event: &IngestEvent) {
    let (Ok(name), Ok(payload)) = (
        CString::new(event.name()),
        serde_json::to_string(event).map(CString::new),
    ) else {
        return;
    };
    let Ok(payload) = payload else { return };
    unsafe { sps_emit(name.as_ptr(), payload.as_ptr()) };
}

fn store() -> Result<Store, String> {
    STORE.with_borrow_mut(|store| {
        if store.is_none() {
            *store = Some(Store::init(None::<&str>).map_err(|e| e.to_string())?);
        }
        Ok(store.clone().expect("set above"))
    })
}

/// One argument by its camelCase name, as Tauri would map it; a missing one
/// reads as null, so `Option` parameters may be left out.
fn arg<T: DeserializeOwned>(args: &Map<String, Value>, name: &str) -> Result<T, String> {
    serde_json::from_value(args.get(name).cloned().unwrap_or(Value::Null))
        .map_err(|e| format!("argument {name}: {e}"))
}

fn data<T: Serialize>(result: Result<T, String>) -> Result<Value, String> {
    serde_json::to_value(result?).map_err(|e| e.to_string())
}

/// The browser's half of the command layer: the same commands as the
/// desktop's `generate_handler!` (lib.rs), minus Glowroot.
fn invoke(cmd: &str, args: &str) -> Result<Value, String> {
    let args: Map<String, Value> = if args.trim().is_empty() {
        Map::new()
    } else {
        serde_json::from_str(args).map_err(|e| format!("arguments of {cmd}: {e}"))?
    };
    let a = &args;

    // commands on the Store itself
    match cmd {
        "parse_logs" => return parse_logs(arg(a, "path")?).map(|()| Value::Null),
        "open_database" => {
            let path: Option<String> = arg(a, "path")?;
            if path.is_some() {
                return Err("Opening a database file is not available in the browser".into());
            }
            let fresh = Store::init(None::<&str>).map_err(|e| e.to_string())?;
            STORE.with_borrow_mut(|store| *store = Some(fresh));
            return data(Ok(DatabaseInfo { path: None }));
        }
        "save_database" => {
            return Err("Saving the database is not available in the browser".into());
        }
        "database_info" => return data(serve_database_info(&store()?)),
        _ => {}
    }

    let store = store()?;
    let cnx = store.get().map_err(|e| e.to_string())?;
    let cnx = &cnx;
    match cmd {
        "cpu_dumps" => data(serve_cpu_dumps(cnx)),
        "cpu_dump_threads" => data(serve_cpu_dump_threads(cnx, arg(a, "timestamp")?)),
        "cpu_stacktrace" => data(serve_cpu_stacktrace(
            cnx,
            arg(a, "tid")?,
            arg(a, "timestamp")?,
        )),
        "cpu_series" => data(serve_cpu_series(cnx, arg(a, "tid")?)),

        "cpumem_dumps" => data(serve_cpumem_dumps(cnx)),
        "cpumem_cpu_processes" => data(serve_cpumem_cpu_processes(cnx, arg(a, "timestamp")?)),
        "cpumem_mem_processes" => data(serve_cpumem_mem_processes(cnx, arg(a, "timestamp")?)),
        "cpumem_series" => data(serve_cpumem_series(cnx, arg(a, "pid")?)),
        "cpumem_path_series" => data(serve_cpumem_path_series(
            cnx,
            arg(a, "path")?,
            arg(a, "name")?,
        )),
        "cpumem_total_cpu" => data(serve_cpumem_total_cpu(cnx)),
        "cpumem_total_memory" => data(serve_cpumem_total_memory(cnx)),

        "stuckthread_listview" => data(serve_stuckthread_listview(
            cnx,
            arg(a, "from")?,
            arg(a, "to")?,
        )),
        "stuckthread_trace" => data(serve_stuckthread_trace(
            cnx,
            arg(a, "tid")?,
            arg(a, "timestamp")?,
        )),

        "stuckquery_mssql_blocking_snapshots" => {
            data(serve_stuckquery_mssql_blocking_snapshots(cnx))
        }
        "stuckquery_mssql_snapshots" => data(serve_stuckquery_mssql_snapshots(cnx)),
        "stuckquery_pgsql_snapshots" => data(serve_stuckquery_pgsql_snapshots(cnx)),
        "stuckquery_mssql_queries" => {
            data(serve_stuckquery_mssql_queries(cnx, arg(a, "timestamp")?))
        }
        "stuckquery_pgsql_queries" => {
            data(serve_stuckquery_pgsql_queries(cnx, arg(a, "timestamp")?))
        }
        "stuckquery_mssql_blocking" => {
            data(serve_stuckquery_mssql_blocking(cnx, arg(a, "timestamp")?))
        }
        "stuckquery_pgsql_longrunning" => data(serve_stuckquery_pgsql_longrunning(cnx)),
        "stuckquery_mssql_longrunning" => data(serve_stuckquery_mssql_longrunning(cnx)),
        "stuckquery_mssql_longtxns" => data(serve_stuckquery_mssql_longtxns(cnx)),

        "connectiondump_signals" => data(serve_connectiondump_signals(
            cnx,
            arg(a, "includeSuppressed")?,
            arg(a, "from")?,
            arg(a, "to")?,
        )),
        "connectiondump_pool_stats" => data(serve_connectiondump_pool_stats(
            cnx,
            arg(a, "from")?,
            arg(a, "to")?,
        )),
        "connectiondump_snapshots" => data(serve_connectiondump_snapshots(cnx)),
        "connectiondump_traces" => data(serve_connectiondump_traces(cnx, arg(a, "timestamp")?)),
        "connectiondump_holders" => data(serve_connectiondump_holders(
            cnx,
            arg(a, "from")?,
            arg(a, "to")?,
        )),
        "connectiondump_threaddump" => data(serve_connectiondump_threaddump(
            cnx,
            arg(a, "timestamp")?,
            arg(a, "tolerance")?,
        )),
        "connectiondump_cpumonitoring" => data(serve_connectiondump_cpumonitoring(
            cnx,
            arg(a, "timestamp")?,
            arg(a, "tolerance")?,
        )),
        "connectiondump_cpumemstats" => data(serve_connectiondump_cpumemstats(
            cnx,
            arg(a, "timestamp")?,
            arg(a, "tolerance")?,
        )),
        "connectiondump_runningqueries" => data(serve_connectiondump_runningqueries(
            cnx,
            arg(a, "tolerance")?,
            arg(a, "timestamp")?,
        )),

        "threaddump_dumps" => data(serve_threaddump_dumps(cnx)),
        "threaddump_threads" => data(serve_threaddump_threads(cnx, arg(a, "timestamp")?)),
        "threaddump_trace" => data(serve_threaddump_trace(
            cnx,
            arg(a, "tid")?,
            arg(a, "timestamp")?,
        )),
        "threaddump_thread_series" => data(serve_threaddump_thread_series(cnx, arg(a, "tid")?)),

        "runningquery_pgsql_snapshots" => data(serve_runningquery_pgsql_snapshots(cnx)),
        "runningquery_pgsql_queries" => {
            data(serve_runningquery_pgsql_queries(cnx, arg(a, "timestamp")?))
        }
        "runningquery_pgsql_longrunning" => data(serve_runningquery_pgsql_longrunning(cnx)),
        "runningquery_mssql_queries" => {
            data(serve_runningquery_mssql_queries(cnx, arg(a, "timestamp")?))
        }
        "runningquery_mssql_snapshots" => data(serve_runningquery_mssql_snapshots(cnx)),
        "runningquery_mssql_longrunning" => data(serve_runningquery_mssql_longrunning(cnx)),
        "runningquery_mssql_longtxns" => data(serve_runningquery_mssql_longtxns(cnx)),
        "runningquery_mssql_blocking_snapshots" => {
            data(serve_runningquery_mssql_blocking_snapshots(cnx))
        }
        "runningquery_mssql_blocking" => {
            data(serve_runningquery_mssql_blocking(cnx, arg(a, "timestamp")?))
        }
        "runningquery_spwho2_snapshots" => data(serve_runningquery_spwho2_snapshots(cnx)),
        "runningquery_spwho2" => data(serve_runningquery_spwho2(cnx, arg(a, "timestamp")?)),

        "fragmentation_snapshots" => data(serve_fragmentation_snapshots(cnx)),
        "fragmentation_indices" => data(serve_fragmentation_indices(cnx, arg(a, "timestamp")?)),
        "fragmentation_index_series" => data(serve_fragmentation_index_series(
            cnx,
            arg(a, "schema")?,
            arg(a, "table")?,
            arg(a, "index")?,
        )),
        "fragmentation_flagged" => data(serve_fragmentation_flagged(
            cnx,
            arg(a, "minPages")?,
            arg(a, "minRatio")?,
        )),

        "notes_list" => data(serve_notes_list(cnx)),
        "notes_upsert" => data(serve_notes_upsert(cnx, arg(a, "note")?)),
        "notes_delete" => data(serve_notes_delete(cnx, arg(a, "createdAt")?)),

        "sql_schema" => data(serve_sql_schema(cnx)),
        "sql_query" => data(serve_sql_query(
            cnx,
            arg(a, "sql")?,
            arg(a, "limit")?,
            arg(a, "offset")?,
        )),
        "sql_export_csv_text" => data(serve_sql_export_csv_text(cnx, arg(a, "sql")?)),

        "healthmeter_info" => data(serve_healthmeter_info(cnx)),

        _ => Err(format!("unknown command: {cmd}")),
    }
}

/// The desktop's parse_logs, single-threaded: Start, a File/Error event as
/// each file finishes (drained as they are queued), then Finished on success.
fn parse_logs(path: String) -> Result<(), String> {
    let store = store()?;
    let (events, received) = mpsc::channel::<IngestEvent>();
    EVENTS.with_borrow_mut(|slot| *slot = Some(received));

    emit(&IngestEvent::Start {
        path: path.clone().into(),
    });
    let result = util::parse_and_persist(&path, store, Some(events), None, &Selection::ALL, None);
    drain_events();
    EVENTS.with_borrow_mut(|slot| *slot = None);
    if result.is_ok() {
        emit(&IngestEvent::Finished);
    }
    result.map_err(|e| format!("Error during parsing {path}: {e}"))
}
