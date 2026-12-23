fn main() {
    // The browser module has no Tauri: no context, icons or capabilities.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("emscripten") {
        return;
    }

    // `sps serve` embeds the browser build: fail here, with the fix, rather
    // than with rust-embed's error about a missing folder
    println!("cargo:rerun-if-changed=../build-web/index.html");
    if std::env::var_os("CARGO_FEATURE_SERVER").is_some()
        && !std::path::Path::new("../build-web/index.html").exists()
    {
        panic!(
            "feature `server` embeds the browser build, but build-web/ is missing: \
             run `pnpm build:web` first (needs emcc, see handoff/wasm-server.md)"
        );
    }

    tauri_build::build()
}
