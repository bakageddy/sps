// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(target_os = "emscripten"))]
fn main() {
    sps_core::run();
}

#[cfg(target_os = "emscripten")]
fn main() {
    sps_core::web::main();
}

#[cfg(not(target_os = "emscripten"))]
use mimalloc::MiMalloc;
#[cfg(not(target_os = "emscripten"))]
#[global_allocator]
static GLOBAL: MiMalloc = MiMalloc;
