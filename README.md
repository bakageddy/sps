# SPS

Linux/Windows/MacOS GUI Application to analyze stability-performance-scalability logs, powered by Rust, Svelte, DuckDB and WebKit!

Hand-Written FSM-powered, single-pass, zero-copy, multi-threaded parser that can purely parse logs totalling 1GB in 0.2s, and persists the entire result under a second.

![Ingest](./assets/IngestHomePage.png)


![Notes](./assets/NotesPopup.png)

# Usage

```bash
sps --help

# Usage: sps [COMMAND]

# Commands:
# parse     Parses the performance logs in `path` and persists it to --database
# launch    Launches the GUI with the --database
# query     Executes a `query` against --database and serializes result to `stdout` as json
# schema    Prints the schema of the `database` to `stdout` in json
# logs      Prints the folder sps writes its logs to
# agents    Prints a guide for AI agents: which bundle file fills which table, and how they relate
# glowroot  Pulls traces from a Glowroot collector (embedded or Central)
# help      Print this message or the help of the given subcommand(s)

# Options:
#  -h, --help  Print help

# Attempts to find sps logs in the current working directory, parses it and keeps the result in memory.
sps parse
# Attempts to find sps logs in the current working directory, parses it and persists the results in foo.db
sps parse -d foo.db
# Attempts to parse path/to/sps/directory and persists the results in foo.db
sps parse path/to/sps/directory -d foo.db
# Attempts to parse path/to/sps/directory and persists the results in foo.db with the IANA zone Asia/Calcutta
sps parse path/to/sps/directory -d foo.db -z Asia/Calcutta 

# Prints the schema and statistics of the logs, helpful for discovery with agents
sps schema foo.db

# Prints the results of the query as json
sps query "SELECT 1" -d foo.db

# Exports the result of the query to the CSV file
sps query "SELECT * FROM threaddump" -d foo.db --export threaddump.csv

# Explicit pagination of query result
sps query "SELECT * FROM threaddump" -d foo.db --limit 10 --offset 10

# Launches the GUI, where you can parse a directory chosen from your file picker
sps launch 
# Launches the GUI with the results from the db
sps launch -d foo.db 

# Prints a guide for AI agents on the bundle's tables, and on the Glowroot tables
sps agents
sps agents glowroot

# Prints the folder sps writes its logs to
sps logs
```

## Glowroot traces

```bash
# Counts the slow and error traces per transaction type in the last 8 hours
sps glowroot count http://localhost:4000 --last 8h

# On Central: lists the agents and rollups to pass as --agent
sps glowroot agents http://central:4000 --user admin --last 8h

# Lists the trace points of the last 8 hours into traces.db (fast, one request per window)
sps glowroot ingest http://localhost:4000 -d traces.db --last 8h

# Fetches the headers (headline, user, thread statistics) of the listed traces, or everything with --mode full
sps glowroot ingest http://localhost:4000 -d traces.db --last 8h --mode headers

# Fetches one trace with its timers, entries, queries and profiles, e.g. a slow one from glowroot_points
sps glowroot trace http://localhost:4000 <trace-id> -d traces.db

# Prints the ingest runs recorded in traces.db
sps glowroot runs -d traces.db
```

The password for `--user` is read from `SPS_GLOWROOT_PASSWORD` or, with `--password-stdin`, from `stdin`. `sps glowroot ingest --help` lists the remaining options (duration band, filters, `--max-traces`/`--all`, workers and rate).

## In the browser

sps also runs entirely in a browser: the parsers and DuckDB are compiled to WebAssembly, and the logs are analyzed on the visitor's machine. `sps serve` hosts it; the logs never reach the server. It has every analyzer and the SQL console, but no Glowroot, and the database lives in the tab's memory (a reload clears it).

`sps serve` is in binaries built with the `server` feature, which embed the site:

```bash
# in the dev shell from flake.nix: rust with the emscripten target, emscripten, node, pnpm
nix develop --command pnpm build:web
cd src-tauri && cargo build --release --features server

# serves on http://127.0.0.1:8080
sps serve

# every interface, HTTPS with a PEM certificate and key
sps serve --host 0.0.0.0 --port 8443 --cert fullchain.pem --key privkey.pem
```

Without Nix: [emsdk](https://emscripten.org/docs/getting_started/downloads.html) (the version CI pins in `.github/workflows/ci.yml`) and `rustup target add wasm32-unknown-emscripten`. The design and the details are in [handoff/wasm-server.md](handoff/wasm-server.md).

# Installation

## Ubuntu

1. Download the matching .deb for your Ubuntu version from [releases](https://github.com/bakageddy/sps/releases)
2. Execute the following command

```bash
# For Example
curl -OL https://github.com/bakageddy/sps/releases/download/v2026.12.10/sps_2026.12.10_amd64_ubuntu-24.04.deb
sudo apt install ./sps_2026.12.10_amd64_ubuntu-24.04.deb
```

3. Open the Application from desktop or Launch it from command line with

```bash
sps launch
# or
sps
```

## MacOS M-Series

1. Download the .dmg file by copying the link from [releases](https://github.com/bakageddy/sps/releases) and executing:

```bash
curl -OL https://github.com/bakageddy/sps/releases/download/v2026.12.10/sps_2026.12.10_aarch64.dmg
```

2. Install either by using `open` in a terminal or with `finder`.

## Windows
1. Download the appropriate setup.exe file from [releases](https://github.com/bakageddy/sps/releases)
2. Run the setup artifact

# Contributing

0. Strictly no AI on the rust based code, however the frontend is your playground
1. Recommended IDE Setup

[VS Code](https://code.visualstudio.com/) + [Svelte](https://marketplace.visualstudio.com/items?itemName=svelte.svelte-vscode) + [Tauri](https://marketplace.visualstudio.com/items?itemName=tauri-apps.tauri-vscode) + [rust-analyzer](https://marketplace.visualstudio.com/items?itemName=rust-lang.rust-analyzer).
