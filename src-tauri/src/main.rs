// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(target_os = "emscripten"))]
fn main() {
    sps_core::run();
}

#[cfg(not(target_os = "emscripten"))]
use mimalloc::MiMalloc;
#[cfg(not(target_os = "emscripten"))]
#[global_allocator]
static GLOBAL: MiMalloc = MiMalloc;

// The browser module: the runtime calls main on load, then the worker calls
// the exports below (see src/web.rs).

#[cfg(target_os = "emscripten")]
use std::ffi::{CString, c_char};

#[cfg(target_os = "emscripten")]
fn main() {
    sps_core::web::init_logging();
    // nothing in Rust calls the exports; keep them through LTO
    std::hint::black_box((sps_invoke as *const (), sps_free as *const ()));
}

/// One command; the reply must go back through `sps_free`.
///
/// # Safety
/// `cmd` and `args` are NUL-terminated UTF-8; `args` may be null.
#[cfg(target_os = "emscripten")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sps_invoke(cmd: *const c_char, args: *const c_char) -> *mut c_char {
    unsafe { sps_core::web::reply(cmd, args) }.into_raw()
}

/// # Safety
/// `ptr` came from `sps_invoke` and is freed once.
#[cfg(target_os = "emscripten")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sps_free(ptr: *mut c_char) {
    if !ptr.is_null() {
        drop(unsafe { CString::from_raw(ptr) });
    }
}
