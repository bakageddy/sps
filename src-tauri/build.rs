fn main() {
    // The browser module has no Tauri: no context, icons or capabilities.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("emscripten") {
        return;
    }
    tauri_build::build()
}
