//! The browser module (wasm32-unknown-emscripten). See handoff/wasm-server.md.
//!
//! Step 1 only: a smoke test. `main` parses each folder named on the command
//! line into an in-memory store and prints what landed, so the Node build
//! (linked with -sNODERAWFS=1, which maps the host's files) shows whether the
//! parsers, the store and file discovery work under Emscripten. Step 2
//! replaces it with the exports the worker calls.

use std::ffi::{c_int, c_void};
use std::sync::mpsc;

use tracing::level_filters::LevelFilter;

use crate::handlers::types::IngestEvent;
use crate::store::Store;
use crate::types::Selection;
use crate::util;

unsafe extern "C" {
    fn sem_trywait(sem: *mut c_void) -> c_int;
}

/// Emscripten's libc without pthreads has no `sem_timedwait`, which DuckDB's
/// task scheduler links against. With `threads = 1` (Store::init) nothing
/// should wait on it; if something does, try once and return instead of
/// blocking forever.
#[unsafe(no_mangle)]
pub extern "C" fn sem_timedwait(sem: *mut c_void, _abstime: *const c_void) -> c_int {
    unsafe { sem_trywait(sem) }
}

/// Warnings to stderr, which Emscripten forwards to the console.
fn init_logging() {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_max_level(LevelFilter::WARN)
        .init();
}

pub fn main() {
    init_logging();
    let folders: Vec<String> = std::env::args().skip(1).collect();
    if folders.is_empty() {
        eprintln!("usage: node sps.cjs <bundle folder>...");
        std::process::exit(2);
    }

    let store = match Store::init(None::<&str>) {
        Ok(store) => store,
        Err(e) => {
            eprintln!("cannot create the in-memory store: {e}");
            std::process::exit(1);
        }
    };

    for folder in &folders {
        // no threads: the queue only grows while the parse runs, and is
        // drained once it returns
        let (events, received) = mpsc::channel::<IngestEvent>();
        let result = util::parse_and_persist(
            folder,
            store.clone(),
            Some(events),
            None,
            &Selection::ALL,
            None,
        );
        let mut files = std::collections::BTreeMap::<&str, usize>::new();
        let mut problems = 0usize;
        for event in received.try_iter() {
            match event {
                IngestEvent::File { kind, .. } => *files.entry(kind).or_default() += 1,
                IngestEvent::Error { .. } => problems += 1,
                _ => {}
            }
        }
        println!("{folder}: {files:?}, {problems} problems");
        if let Err(e) = result {
            eprintln!("parse of {folder} failed: {e}");
            std::process::exit(1);
        }
    }

    if let Err(e) = print_row_counts(&store) {
        eprintln!("cannot count rows: {e}");
        std::process::exit(1);
    }
}

/// Rows in every non-empty table of the main schema.
fn print_row_counts(store: &Store) -> Result<(), crate::store::error::Error> {
    let cnx = store.get()?;
    let tables: Vec<String> = cnx
        .prepare(
            "SELECT table_name FROM duckdb_tables() WHERE schema_name = 'main' ORDER BY table_name",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    for table in tables {
        let rows: u64 = cnx.query_row(
            &format!("SELECT count(*) FROM main.\"{table}\""),
            [],
            |row| row.get(0),
        )?;
        if rows > 0 {
            println!("  {table}: {rows}");
        }
    }
    Ok(())
}
