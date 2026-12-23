// Built twice: natively (the desktop app and the CLI) and as the browser
// module for wasm32-unknown-emscripten (see handoff/wasm-server.md), which
// leaves out everything gated on `not(target_os = "emscripten")`.

pub mod error;
pub mod handlers;
pub mod parser;
pub mod store;
pub mod types;
pub mod util;

#[cfg(not(target_os = "emscripten"))]
pub mod agents;
#[cfg(not(target_os = "emscripten"))]
pub mod arg;
#[cfg(not(target_os = "emscripten"))]
pub mod ingest;
#[cfg(not(target_os = "emscripten"))]
pub mod logging;
#[cfg(all(feature = "server", not(target_os = "emscripten")))]
pub mod serve;

#[cfg(target_os = "emscripten")]
pub mod web;

#[cfg(not(target_os = "emscripten"))]
use std::path::PathBuf;
#[cfg(not(target_os = "emscripten"))]
use std::sync::Mutex;

#[cfg(not(target_os = "emscripten"))]
use crate::{
    arg::{AgentsTopic, Command},
    store::{Store, sql},
    types::AppState,
};
#[cfg(not(target_os = "emscripten"))]
use arg::AppArgs;
#[cfg(not(target_os = "emscripten"))]
use clap::Parser;
#[cfg(not(target_os = "emscripten"))]
use handlers::{
    connectiondump::*, cpumemstats::*, cpumonitoring::*, database::*, fragmentation_ratio::*,
    healthmeter::*, notes::*, parse::*, runningquery::*, sql::*, stuckquery::*, stuckthread::*,
    threaddump::*,
};
#[cfg(not(target_os = "emscripten"))]
use ingest::browse::{
    glowroot_facets, glowroot_scatter, glowroot_trace_detail, glowroot_trace_profile,
    glowroot_transactions,
};
#[cfg(not(target_os = "emscripten"))]
use ingest::handlers::{
    glowroot_agent_layout, glowroot_agents, glowroot_cancel, glowroot_connect, glowroot_count,
    glowroot_disconnect, glowroot_fetch_trace, glowroot_ingest, glowroot_login, glowroot_runs,
};
#[cfg(not(target_os = "emscripten"))]
use ingest::session::GlowrootState;
#[cfg(not(target_os = "emscripten"))]
use tauri::Manager;
#[cfg(not(target_os = "emscripten"))]
use tracing::{info, warn};

#[cfg(not(target_os = "emscripten"))]
pub fn launch(database: Option<PathBuf>) {
    let database = database.clone();
    tauri::Builder::default()
        .setup(|app| {
            let store = Store::init(database)?;
            let state = AppState {
                store,
                glowroot: GlowrootState::default(),
            };
            app.manage(Mutex::new(state));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            open_database,
            save_database,
            database_info,
            parse_logs,
            cpu_dumps,
            cpu_dump_threads,
            cpu_stacktrace,
            cpu_series,
            cpumem_dumps,
            cpumem_cpu_processes,
            cpumem_mem_processes,
            cpumem_series,
            cpumem_path_series,
            cpumem_total_cpu,
            cpumem_total_memory,
            stuckthread_listview,
            stuckthread_trace,
            stuckquery_mssql_blocking_snapshots,
            stuckquery_mssql_snapshots,
            stuckquery_pgsql_snapshots,
            stuckquery_mssql_queries,
            stuckquery_pgsql_queries,
            stuckquery_mssql_blocking,
            stuckquery_pgsql_longrunning,
            stuckquery_mssql_longrunning,
            stuckquery_mssql_longtxns,
            connectiondump_signals,
            connectiondump_pool_stats,
            connectiondump_snapshots,
            connectiondump_traces,
            connectiondump_holders,
            connectiondump_threaddump,
            connectiondump_cpumonitoring,
            connectiondump_cpumemstats,
            connectiondump_runningqueries,
            threaddump_dumps,
            threaddump_threads,
            threaddump_trace,
            threaddump_thread_series,
            runningquery_pgsql_snapshots,
            runningquery_pgsql_queries,
            runningquery_pgsql_longrunning,
            runningquery_mssql_queries,
            runningquery_mssql_snapshots,
            runningquery_mssql_longrunning,
            runningquery_mssql_longtxns,
            runningquery_mssql_blocking_snapshots,
            runningquery_mssql_blocking,
            runningquery_spwho2_snapshots,
            runningquery_spwho2,
            fragmentation_snapshots,
            fragmentation_indices,
            fragmentation_index_series,
            fragmentation_flagged,
            notes_list,
            notes_upsert,
            notes_delete,
            sql_schema,
            sql_query,
            sql_export_csv,
            healthmeter_info,
            glowroot_connect,
            glowroot_login,
            glowroot_disconnect,
            glowroot_agents,
            glowroot_agent_layout,
            glowroot_count,
            glowroot_ingest,
            glowroot_cancel,
            glowroot_runs,
            glowroot_fetch_trace,
            glowroot_facets,
            glowroot_transactions,
            glowroot_scatter,
            glowroot_trace_detail,
            glowroot_trace_profile,
        ])
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(not(target_os = "emscripten"))]
pub fn run() {
    logging::init();
    let args = AppArgs::parse();
    if let Some(command) = args.command {
        match command {
            Command::Launch { database } => {
                launch(database);
            }
            #[cfg(feature = "server")]
            Command::Serve {
                host,
                port,
                cert,
                key,
            } => {
                std::process::exit(serve::main(serve::Options {
                    host,
                    port,
                    tls: cert.zip(key),
                }));
            }
            Command::Agents { topic } => {
                let guide = match topic {
                    None => agents::BUNDLE,
                    Some(AgentsTopic::Glowroot) => agents::GLOWROOT,
                };
                match agents::render(guide) {
                    Ok(text) => print!("{text}"),
                    Err(e) => {
                        warn!("Cannot print the guide: {e}");
                        std::process::exit(1);
                    }
                }
            }
            Command::Logs => match logging::log_dir() {
                Some(dir) => println!("{}", dir.display()),
                None => {
                    warn!("No home directory, so no log folder");
                    std::process::exit(1);
                }
            },
            Command::Glowroot { command } => {
                std::process::exit(ingest::cli::main(command));
            }
            Command::Schema { database } => {
                let store = match Store::init(Some(&database)) {
                    Ok(x) => x,
                    Err(e) => {
                        warn!("Cannot load/initialize database due to: {e}");
                        std::process::exit(1);
                    }
                };

                let cnx = match store.get() {
                    Ok(c) => c,
                    Err(e) => {
                        warn!("Failed to obtain connection from the pool: {e}");
                        std::process::exit(1);
                    }
                };

                let schema = match sql::get_schema(&cnx) {
                    Ok(s) => s,
                    Err(e) => {
                        warn!("Failed to derive schema from {:?}: {e}", database.display());
                        std::process::exit(1);
                    }
                };

                let stdio = std::io::stdout().lock();
                if let Err(e) = serde_json::to_writer_pretty(stdio, &schema) {
                    warn!("Failed to serialize schema to stdio: {e}");
                    std::process::exit(1);
                }
            }
            Command::Parse {
                path,
                database,
                zone,
                only,
                all: _,
                no_healthmeter,
                threads,
            } => {
                let selection = types::Selection {
                    only,
                    healthmeter: !no_healthmeter,
                };
                // One worker per core unless --threads, and one pooled
                // connection per worker.
                let threads = threads.unwrap_or_else(|| {
                    std::thread::available_parallelism().unwrap_or(std::num::NonZeroUsize::MIN)
                });
                let connections =
                    std::num::NonZeroU32::try_from(threads).unwrap_or(std::num::NonZeroU32::MAX);
                let store = match Store::init_with_size(database, connections) {
                    Ok(x) => x,
                    Err(e) => {
                        warn!("Cannot load/initialize database due to: {e}");
                        std::process::exit(1);
                    }
                };

                if let Err(e) =
                    util::parse_and_persist(&path, store, None, zone, &selection, Some(threads))
                {
                    warn!(
                        "Error during parsing/persisting entries from {:?}: {e}",
                        path.display()
                    )
                };
            }
            Command::Query {
                sql,
                database,
                export,
                limit,
                offset,
            } => {
                let store = match Store::init(Some(&database)) {
                    Ok(s) => s,
                    Err(e) => {
                        warn!(
                            "Cannot load/initialize database on path {:?} due to {e}",
                            database.display()
                        );
                        std::process::exit(1);
                    }
                };

                let cnx = match store.get() {
                    Ok(c) => c,
                    Err(e) => {
                        warn!("Failed to obtain connection from the pool: {e}");
                        std::process::exit(1);
                    }
                };

                if let Some(export) = export {
                    match store::sql::export(&cnx, &sql, &export) {
                        Ok(rows) => {
                            info!("Serialized {rows} rows to {:?}", export.display());
                        }
                        Err(e) => {
                            warn!(
                                "Failed to export/execute query {sql} to {} due to {e}",
                                export.display()
                            );
                            std::process::exit(1);
                        }
                    }
                } else {
                    let res = match store::sql::execute_query(&cnx, &sql, limit, offset) {
                        Ok(res) => res,
                        Err(e) => {
                            warn!("Failed to execute query {sql} due to {e}");
                            std::process::exit(1);
                        }
                    };

                    if let Some(res) = res {
                        let stdio = std::io::stdout().lock();
                        if let Err(e) = serde_json::to_writer_pretty(stdio, &res) {
                            warn!("Failed to serialize result into json: {e}");
                            std::process::exit(1);
                        }
                    } else {
                        info!("Query {sql} returned no results");
                    }
                }
            }
        }
    } else {
        launch(None);
    }
}
