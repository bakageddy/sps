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
| wasm | no thread: `Context::emit` drains it (`web::drain_events`) right after sending; the channel must be **unbounded** |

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
- **Events** reach the UI while a parse runs: every `emit` drains the channel into an imported JS function, `sps_emit` (`src-tauri/web/library.js`), which calls the module's `onEvent`; the worker posts it to the UI.
- **`sps_invoke`** returns a `char*`. One worker helper does `UTF8ToString` and then `sps_free` in a `finally`.
- **Panics:** `catch_unwind` → `ok:false`. If the module aborts: a banner says the data is lost and the user reloads; no automatic restart.
- **`canonicalize()`:** `get_files_reverse_sort` resolved each path inside a `flat_map`, so a failure would drop files silently. The browser module skips it (`util::resolve`): WORKERFS has no symlinks to resolve.

### `sps serve` (feature `server`)

```
sps serve [--host 127.0.0.1] [--port 8080] [--cert cert.pem --key key.pem]
```

- `axum` + `tower-http` (gzip/brotli, headers) and `axum-server` with rustls for HTTPS. `--cert` and `--key` are a pair (clap refuses one alone); both are PEM.
- The site is **embedded in the binary only** (rust-embed). No `--dir`, no environment-variable fallbacks. All of it is in `src-tauri/src/serve.rs`.
- **Responses:**
  - COOP `same-origin` and COEP `require-corp` on everything (needed for threads later);
  - an ETag from rust-embed's compile-time SHA-256; a matching `If-None-Match` gets a 304;
  - `_app/immutable/*` (hashed names) is cached for a year; `index.html` and `wasm/sps.*` (stable names) get `no-cache`;
  - an extensionless unknown path gets `index.html` (the app's own routes); a missing file with an extension is a 404.
- **Shutdown:** Ctrl+C stops accepting, open downloads get 5 seconds.
- **Build guard:** `build.rs` fails with "run `pnpm build:web` first" if the feature is on and `build-web/index.html` is missing.
- HTTPS matters: `http://<lan-ip>` isn't a secure context, and threads will need one.

### Build

1. `pnpm build:web` (`scripts/build-web.sh`):
   - `cargo rustc --profile web --target wasm32-unknown-emscripten --bin sps` with the module's link arguments: the exports (`_main,_sps_invoke,_sps_free`; `ccall,UTF8ToString,FS`), `MODULARIZE`, `EXPORT_ES6`, `ENVIRONMENT=worker`, `-lworkerfs.js` and `-Oz` (emcc runs wasm-opt). They go on the **bin** link only: in `.cargo/config.toml` they would also reach cargo's cdylib link of the lib, which has no `main`;
   - `VITE_TARGET=web vite build`, output in `build-web/`;
   - copies `sps.js` and `sps.wasm` into `build-web/wasm/`. The worker imports `/wasm/sps.js` at run time, so the desktop build never needs them.
   - `pnpm build:web wasm` stops after the module.
2. `cargo build --release --features server` embeds `build-web/`.

- The rest of the wasm setup is in `src-tauri/.cargo/config.toml`: `CC`/`CXX`/`AR` and `CXXFLAGS=-fwasm-exceptions` for the target, `DEFAULT_TO_CXX`, memory growth up to 4 GiB, and `--js-library=web/library.js` (`sps_emit`).
- `profile.web` is release with `panic = "unwind"`, so `catch_unwind` works.
- **CI:** the `web` job in `ci.yml` (linux, build only, no tests): emsdk pinned to the flake's emcc (`EMSDK_VERSION`), `pnpm build:web`, then `cargo build --release --features server`.
- **Dev shell:** the root `flake.nix` (`x86_64-linux`, `aarch64-darwin`): rust with the emscripten std, emscripten, node and pnpm; `EM_CACHE` is `.emcache/`.

### Working on it

```
nix develop --command pnpm build:web wasm
pnpm dev:web
```

`pnpm dev:web` (port 1420) serves `/wasm/*` straight from `src-tauri/target/wasm32-unknown-emscripten/web/`, so after a Rust change rebuild the module only and reload. Frontend changes hot-reload as usual. Rust's `tracing` output goes to the browser console.

Without a browser, `src-tauri/web/smoke.cjs` drives the module under Node (its header has the build command, with `-sNODERAWFS=1`): it parses real folders and calls each command.

### Frontend

- `$lib/target.ts`: `WEB` from `VITE_TARGET`.
- `$lib/transport.svelte.ts` mirrors Tauri's `invoke` and `listen` exactly (the `{payload}` shape, `Promise<unlisten>`). Natively it calls Tauri. It also exposes `engine` (`state: loading | ready | crashed`, `pending`, `crash`) and `mount(files)`.
- `$lib/worker.ts` is the worker: it loads the module, mounts, invokes and forwards events.
- The 14 `api/*.ts` files, `ingest.svelte.ts` and `glowroot.svelte.ts` change only their import line.
- **`DropZone` on the web:** HTML5 drop plus `<input webkitdirectory>`, top level only; each folder is mounted and then parsed. Loose dropped files form one more group.
- **Hidden on the web:**
  - Glowroot: the nav entry is hidden and its route redirects;
  - `DatabaseControl`: shows "In memory" instead;
  - the zoom control: the browser has its own.
- CSV export downloads a Blob.
- A `beforeunload` warning appears once a parse has succeeded.

## Steps

All five are done.

1. **Rust builds for wasm:** target-gated dependencies, the Context sender, sequential parsing, the shim and link flags. Checked by a Node smoke test on real bundle folders (`e00cdbe`).
2. The plain handler functions, `sps_invoke`, `sps_emit`, `sps_free` and the C exports (`3838210`).
3. The frontend: transport, worker, DropZone, hidden UI, `pnpm build:web`; checked in a browser (`a547373`).
4. `sps serve` (`d5871c3`).
5. The CI job and the root flake.

## Later

- Threads: nightly `-Zbuild-std` with atomics, pthreads, COOP/COEP.
- Downloading the database as a file.
- Keeping notes in `localStorage`.
- Size work (the module is about 26 MB, served compressed).
- **Separate the GUI from the server (roadmap):** `sps serve` is the whole native binary, so Tauri is linked in and a headless server needs `libwebkit2gtk-4.1` and GTK just to start. Plan: a default `gui` feature gating Tauri (`lib.rs`, `handlers/`, `types.rs`), with the server built as `--no-default-features --features server`.
- Publishing the `sps serve` binary from a release: the ubuntu-22.04 leg of `release.yml` can build it after the bundles, in the same rust-cache.
- Unmounting old WORKERFS mounts after a parse (they only hold file handles).
