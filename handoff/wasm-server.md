# wasm-server: sps in the browser

Branch `wasm-server`. The design was agreed on 2026-12-23. This file records the decisions; the code is the truth once it exists.

## Goal

A web build of sps that runs **entirely in the browser**: the parsers and DuckDB are compiled to one WebAssembly module inside a Web Worker, and the database is **in memory only**. A native `sps serve` command (feature `server`) serves the built site. It never receives log data.

- v1 scope: every parser and analyzer, plus the SQL console.
- Not on the web: Glowroot, opening or saving a database file, native dialogs.
- Accepted costs: slower than native (single-threaded), the wasm32 4 GiB memory ceiling, and data lost on reload.

## Proof (spike)

`spikes/duckdb-emscripten/` shows that duckdb-rs `bundled` at **exactly `=1.10505.0`** builds for `wasm32-unknown-emscripten` and runs under Node. It ran:

- sps's real `schema.sql` (32 tables, the `disabled_optimizers` setting);
- 200k `accesslogs` rows through the appender;
- window functions with `QUALIFY`, `quantile_cont`, `list`, `epoch_ms`, `strftime` and `regexp_matches`.

What it took:

| problem | fix |
| --- | --- |
| rustc links with `emcc` (the C driver), so libc++ is missing | `-C link-arg=-sDEFAULT_TO_CXX` |
| rustc uses wasm exceptions | compile DuckDB's C++ with `CXXFLAGS_wasm32_unknown_emscripten=-fwasm-exceptions` |
| no pthreads, so `sem_timedwait` is missing | a Rust `sem_timedwait` that calls `sem_trywait`, plus `SET threads = 1` |
| an unpinned `duckdb` resolved to 1.20001 (DuckDB 2.x, without `core_functions`) | pin `=1.10505.0` |

## Decisions

### Crate

- **One crate, `cfg`-gated.** No workspace split.
- **The browser module:** `cfg(target_os = "emscripten")`. Tauri, tokio/Glowroot, clap, mimalloc, r2d2, memmap2, `directories` and `tracing-appender` are native-only dependencies.
- **Feature `server` (native):** `sps serve`.
- **Single-threaded wasm:** no `thread::scope` or rayon on that path, and DuckDB runs with `threads = 1`.
- **File reads:** `util::FileBytes` owns the bytes: an mmap natively, `std::fs::read` on wasm.

### Context

`Context { zone, events: Option<mpsc::Sender<IngestEvent>> }`. It's `Clone`, and `Context::EMPTY` stays `const` (`events: None`).

| where | who owns the receiver |
| --- | --- |
| desktop | a thread that calls `app.emit` |
| CLI | a thread that logs |
| wasm | no thread: drain with `try_iter()` after each file; the channel must be **unbounded** |

### Command layer (option C)

- Each handler's body becomes a plain `fn(cnx: &Connection, args…) -> Result<T, String>`. The error strings stay as they are.
- The `#[tauri::command]` wrapper sits **directly below** its plain function, with its own native-only `cfg`, and calls it in `spawn_blocking`.
- wasm gets one synchronous dispatcher, `sps_invoke(cmd, args_json) -> result_json`: a `match` over command names, with camelCase argument structs (as Tauri renames them).
- `sql_export_csv` gets a separate web command that **returns the CSV text**; the frontend downloads it as a Blob.
- Checking that the two command lists match: parked. An unknown command is a loud runtime error.

### Worker and file input

- **Messages:** UI → worker `{kind:"invoke"|"mount", id, …}`; worker → UI `{kind:"result", id, ok, data|error}`, `{kind:"event", name, payload}` and `{kind:"ready"}`.
- **Files** are mounted with **WORKERFS**, which reads lazily. That only works inside a worker.
  - One dropped folder means one mount and one `parse_logs`; only the folder's top level is read, matching `get_files`.
  - Access logs are dropped as their own folder, so there's no special handling.
- **Events** reach the UI while a parse runs: Rust drains the channel after each file and calls an imported JS function, `sps_emit`, which calls `postMessage`.
- **`sps_invoke`** returns a `char*`. One worker helper does `UTF8ToString` and then `sps_free` in a `finally`.
- **Panics:** `catch_unwind` → `ok:false`. If the module aborts: a banner says the data is lost and the user reloads; no automatic restart.
- **Check:** `get_files` calls `canonicalize()` inside a `flat_map`, so a failure drops files silently. Verify that it works on WORKERFS.

### `sps serve` (feature `server`)

```
sps serve [--host 127.0.0.1] [--port 8080] [--cert cert.pem --key key.pem]
```

- `axum` + `tower-http` (compression, headers) and `axum-server` with rustls for HTTPS. The cert and key are a pair.
- The site is **embedded in the binary only** (rust-embed). No `--dir`, no environment-variable fallbacks.
- **Headers:**
  - COOP `same-origin` and COEP `require-corp` (needed for threads later);
  - `index.html` gets `no-cache`;
  - `_app/immutable/*` gets `immutable`;
  - `.wasm` gets `application/wasm`;
  - unknown paths fall back to `index.html`.
- **Build guard:** `build.rs` fails with a clear message if the feature is on and `build-web/` is missing.
- HTTPS matters: `http://<lan-ip>` isn't a secure context, and threads will need one.

### Build

1. `pnpm build:web`:
   - runs `cargo build --release --target wasm32-unknown-emscripten`; emcc runs wasm-opt through the `-Oz` link argument;
   - copies the module into `src/lib/wasm/`;
   - runs `VITE_TARGET=web vite build`, output in `build-web/`.
2. `cargo build --release --features server` embeds `build-web/`.

- CI adds one emsdk job (no tests).
- The flake dev shell moves to the root, for `x86_64-linux` and `aarch64-darwin`.

### Frontend

- `$lib/target.ts`: `WEB` from `VITE_TARGET`.
- `$lib/transport.ts` mirrors Tauri's `invoke` and `listen` exactly (the `{payload}` shape, `Promise<unlisten>`). Natively it re-exports Tauri. It also exposes `engine` with states `loading | ready | crashed` and `busy`.
- 13 `api/*.ts` files and `ingest.svelte.ts` change only their import line.
- **`DropZone` on the web:** HTML5 drop plus `<input webkitdirectory>`; each folder is mounted and then parsed.
- **Hidden on the web:**
  - Glowroot: the nav entry is hidden and its route redirects;
  - `DatabaseControl`: shows "In memory" instead;
  - the zoom control: the browser has its own.
- CSV export downloads a Blob.
- A `beforeunload` warning appears once a parse has succeeded.

## Steps

1. **Rust builds for wasm:** target-gated dependencies, the Context sender, the plain handler functions, sequential parsing, the shim and link flags. Checked by a Node smoke test on a real bundle folder through WORKERFS.
2. `sps_invoke`, `sps_emit`, `sps_free` and the C exports.
3. The frontend: transport, worker, DropZone, hidden UI, `pnpm build:web`.
4. `sps serve`.
5. The CI job and the root flake.

## Later

- Threads: nightly `-Zbuild-std` with atomics, pthreads, COOP/COEP.
- Downloading the database as a file.
- Keeping notes in `localStorage`.
- Size work.
