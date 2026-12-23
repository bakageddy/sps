// The serde shapes the frontend receives: shared with the browser module.
pub mod types;

// Tauri commands. Desktop-only until step 2 of handoff/wasm-server.md splits
// each into a plain fn the browser module's dispatcher calls too.
#[cfg(not(target_os = "emscripten"))]
pub mod connectiondump;
#[cfg(not(target_os = "emscripten"))]
pub mod cpumemstats;
#[cfg(not(target_os = "emscripten"))]
pub mod cpumonitoring;
#[cfg(not(target_os = "emscripten"))]
pub mod database;
#[cfg(not(target_os = "emscripten"))]
pub mod fragmentation_ratio;
#[cfg(not(target_os = "emscripten"))]
pub mod healthmeter;
#[cfg(not(target_os = "emscripten"))]
pub mod notes;
#[cfg(not(target_os = "emscripten"))]
pub mod parse;
#[cfg(not(target_os = "emscripten"))]
pub mod runningquery;
#[cfg(not(target_os = "emscripten"))]
pub mod sql;
#[cfg(not(target_os = "emscripten"))]
pub mod stuckquery;
#[cfg(not(target_os = "emscripten"))]
pub mod stuckthread;
#[cfg(not(target_os = "emscripten"))]
pub mod threaddump;
