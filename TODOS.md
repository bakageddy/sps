# TODOs

Concrete pending work. Backend items are Dinesh's; frontend items are Claude's.
Contract details live as doc comments in `src/lib/api/*.ts` — those files are
the spec; reconcile against them, not memory.

## Backend — blocking features

- [ ] **Event-driven `parse_logs`**: validate + return immediately; detached
      thread runs `thread::scope`, emits `ingest:started` / `ingest:file`
      (additive per-file deltas) / `ingest:error` / `ingest:finished`.
      Contract + Rust sketch: `src/lib/api/ingest-events.ts`.
      Kills: ParseReport::default() placeholder, mutex-held-during-parse,
      main-thread freeze.
- [ ] **Running-query commands** (11, requirements in
      `src/lib/api/runningquery.ts`):
      `runningquery_{mssql,pgsql,mssql_blocking,spwho2}_snapshots`,
      `runningquery_{mssql_queries,pgsql_queries,mssql_blocking,spwho2}(timestamp)`,
      `runningquery_{mssql,pgsql}_longrunning`, `runningquery_mssql_longtxns`
      — the stuckquery_* store bodies over the runningquery_* tables; sp_who2
      is the one new shape (`status::VARCHAR`, `lastbatch` ms epoch). Plus
      the hub resolver `connectiondump_runningqueries(timestamp, tolerance)`
      (see the incident entry). Frontend is live: /runningqueries and the
      incident page's Queries panel.
- [ ] **SQL console commands** (3, requirements in `src/lib/api/sql.ts`):
      `sql_query(sql, limit, offset)` (SELECT-only + single-statement gate
      ON THE PARSED STATEMENT, `LIMIT limit+1 OFFSET offset` probe →
      hasMore, NO DESCRIBE of the user statement, cells stringified in
      Rust from row values), `sql_schema()`
      (information_schema + COUNT(*)), `sql_export_csv(sql, path)` (`COPY
      (<sql>) TO path (FORMAT CSV, HEADER)`, returns rows written).
      Capability: `save()` is covered by the existing `dialog:default`.
      Frontend is live at /sql.
- [ ] **`healthmeter_info()`** (requirements in `src/lib/api/healthmeter.ts`):
      `SELECT val FROM main.healthmeter WHERE key = 'Server Time' LIMIT 1`,
      returned verbatim — `Result<Option<String>, String>`, None when the
      table's empty or has no such key. No zone/offset parsing on the Rust
      side; the table has no column identifying which capture a row
      belongs to, so which row comes back absent an ORDER BY is accepted as
      unspecified for now. Frontend is live: the Ingest page's Display
      timezone control (Bundle / Local / UTC / Custom + paste) runs the raw
      string through `extractZone()` itself, applied app-wide through
      `formatTimestamp`.
- [ ] **Notes commands** (3, requirements in `src/lib/api/notes.ts`):
      `notes_list()`, `notes_upsert(note)` (`INSERT OR REPLACE`, PK
      created_at), `notes_delete(created_at)`; table `main.notes(created_at
      UBIGINT PRIMARY KEY, text, updated_at, route)` in schema.sql — must
      SURVIVE re-ingest
      (never truncated with the log tables). Frontend is live: Ctrl+\
      editor (explicit Ctrl+S save) + sidebar section.
- [ ] **`save_database(path)`** (requirements in `src/lib/api/database.ts`):
      `ATTACH '<path>' AS target; COPY FROM DATABASE memory TO target;
      DETACH target;` on the live in-memory connection — copy only, no
      reopen/switch (the frontend calls `open_database(path)` after a
      successful save). Needs DuckDB ≥ 0.10 and an empty/new target path.
      Frontend is live: "Save as…" in the sidebar database control, shown
      only while the open database is in-memory.
- [ ] **cpumemstats**: schema DONE (platform-split: windows_cpu_stats /
      windows_memory_stats / linux_stats, totals denormalized per row).
      Remaining: column-map parser (header is ground truth; jagged Total rows
      differ per platform), commands per `src/lib/api/cpumemstats.ts`
      (decide the behavior for a Windows dump present in only one table).
- [ ] **`cpumem_path_series`**: per-executable aggregate series (per-dump
      SUM over processes sharing a path, or a name when path is NULL) —
      requirements in `src/lib/api/cpumemstats.ts`. Frontend: rollup rows
      are clickable and plot it.
- [x] **Stuck-thread commands** — DONE as `stuckthread_listview(from, to)`
      (aggregation in Rust: `get_stuckthread_aggregates`) +
      `stuckthread_trace(tid, begin)`. `src/lib/api/stuckthread.ts` mirrors
      the implemented shapes; frontend derives geometry only
      (`src/lib/stuckthread.ts`). Pages: /stuckthreads (strip + episodes /
      paths rollup + details/copy) and /stuckthreads/concurrency.
- [ ] **Stuck-query commands** (nine, requirements in
      `src/lib/api/stuckquery.ts`; pages live at /stuckqueries and
      /stuckthreads/queries; parser DONE): per flavor, NO unions —
      `stuckquery_{mssql,pgsql}_snapshots` (GROUP BY timestamp rollups),
      `stuckquery_mssql_blocking_snapshots` (SEPARATE command + separate
      list rows in the UI: chains + sessions per timestamp),
      `stuckquery_{mssql,pgsql}_queries(timestamp)`,
      `stuckquery_mssql_blocking(timestamp)` (pgsql has no blocking table),
      `stuckquery_{mssql,pgsql}_longrunning` (executions present in >1
      snapshot; identity mssql = session_id+txn_id, pgsql = pid+query),
      `stuckquery_mssql_longtxns` (GROUP BY session_id+txn_id, >1 snapshot,
      queries = DISTINCT statements in first-seen order).
- [ ] **Connection-dump commands** (five, requirements in
      `src/lib/api/connectiondump.ts`; page live at /connectiondump;
      parser DONE: Signal / PoolStats / Trace entries in
      `parser/connectiondump.rs`): `connectiondump_signals(from?,
      to?)` (alarm timeline; parser still needs a `suppressed` flag to split
      real dumps from "Skipping to dump" lines; Cause serialized via
      as_str, not enum-tagged),
      `connectiondump_pool_stats(from?, to?)` (used/free/total series),
      `connectiondump_snapshots()` + `connectiondump_traces(timestamp)`
      (browser pair, stuckqueries pattern), `connectiondump_holders(from?,
      to?)` (episodes grouped by **(thread id, startTime)** — id alone is a
      reused Java thread id, NOT a connection id; same id + same startTime
      across dumps = one continuing hold. Persist `appFrame` = first
      non-plumbing stack frame at store time; dedup full stacks by hash).
- [ ] **NMC correlation — threaddump link (future)**: when the pool is
      exhausted, a thread dump in the window shows the WAITER side directly
      (threads parked in `ConnectionPool.getConnection` /
      `getConnDetailFromPool`); cd0 traces are the HOLDER side. Join by
      thread name/id (`http-nio-8080-exec-11` style names appear in both) —
      needs the threaddump parser first. Same window pattern also joins
      stuckthreads (victims) and stuckqueries (why holders won't release).
- [ ] **Thread-dump commands** (three, requirements in
      `src/lib/api/threaddump.ts`; page live at /threaddump; parser DONE):
      `threaddump_dumps()` (GROUP BY timestamp + per-state conditional
      counts), `threaddump_threads(timestamp)` (census; State payload
      FLATTENED onto the row — struct variants + `#[serde(tag="state")]` +
      `#[serde(flatten)]` on Thread.state, or a DTO; wire names
      waitingOn/lock/lockOwnerTid/lockOwnerName, BLOCKED-first ordering),
      `threaddump_trace(tid, timestamp)` (Option<Vec<Element>>, frames and
      lock lines in ORIGINAL interleaving, `#[serde(tag="kind")]`, Frame
      tuple → {method, source}). Deadlock detection is FRONTEND
      (`src/lib/threaddump.ts`) — no command.
      PLUS `threaddump_thread_series(tid)` → the thread's row per dump it
      appears in (same flattened State payload; plain SELECT WHERE tid =
      $1, no join to traces). Powers the per-thread timeline on /threaddump
      (cpumonitoring model: strip over trace; consecutive rows with the
      same state/waitingOn/lockOwnerTid = unchanged = stuck). NO STACK
      FINGERPRINTING anywhere — Dinesh's call; stacks are never hashed.
- [ ] **Connection-dump incident resolvers** (three now, one later;
      requirements in `src/lib/api/connectiondump.ts`; page live at
      /connectiondump/incident): each `connectiondump_<subsystem>(signalTs,
      tolerance) -> Option<u64>` = the LATEST dump of that log within
      `tolerance` ms of signalTs (MAX over BETWEEN — not nearest: each
      trigger dumps cpumonitoring ×2 / cpumemstats ×3 / threaddump ×3, and
      the last sample is the settled one). `Result<Option<u64>, String>`:
      no dump in window → Ok(None) (empty table included); DB/query
      failure → Err like every other command.
      `tolerance` is a PARAMETER (live knob); frontend default is still
      4000 = first-dump alignment only — RAISE to the burst span once the
      repeat interval is known (needed anyway to confirm the cpumonitoring
      2s fragment-merge can't swallow a repeat). Subsystems:
      `threaddump`, `cpumonitoring`, `cpumemstats`, `runningqueries`
      (UNION of the four runningquery_* tables' distinct timestamps; the
      log is periodic, so LATEST-in-window = the tick just after the
      signal). NO joined census command — the frontend joins
      threaddump ⋈ cpu ⋈ holds by exact tid (`lib/connectiondump.ts
      buildCensus`) from the existing per-timestamp commands.
      EXCLUDED from the hub on purpose: stuck threads AND stuck queries —
      both ride the valve trigger, never a performance-dump signal.
- [ ] **Overview commands**: `cpumem_total_cpu` / `cpumem_total_memory` —
      requirements in `src/lib/api/cpumemstats.ts` (frontend page is live at
      /cpumemstats/overview).
- [ ] **`database_info` shape**: return `Option<DatabaseInfo { path }>`
      (always Some — store always exists; path None = in-memory). Currently
      `Option<String>`, which breaks the sidebar chip.

## Backend — future features

- [ ] **Full-text search over stacktraces** (cpumonitoring_stacktraces first).
      Later expands to search across threaddumps, stuckthreads, and cpu
      threads once their parsers exist (most of those log kinds are still
      TODO parser-side). Frontend will need a search page/contract when the
      backend shape settles.

## Backend — correctness

### Stuckthread (from review 2026-09-01/02; Dinesh fixing)

- [ ] Parser: header path violates the PROGRESS INVARIANT — a line not
      starting with `[` is never consumed, so next() returns the same
      Err(HeaderNotFound) forever (infinite loop). Real serverout files are
      mixed-content, so this fires on normal input. (The `while ... break`
      is an `if` in costume — original skip-until-header intent lost.)
- [ ] Parser: add a mixed-content fixture (valve entries with foreign log
      lines between them + one corrupt entry) asserting termination, one
      Err per bad segment, and correct event count. Current fixtures are
      pure valve lines and cannot catch the above.
- [ ] Parser: `ParseTID` error message is a copy-paste of HeaderNotFound's
      ("Cannot find header...") — lies at the boundary. Also
      `timestamp - duration` is a naked u64 subtraction (garbled duration
      → debug panic).
- [ ] Parser: comment the atomically-written-record invariant where
      `has_stacktrace` classifies Begin/End (it's load-bearing).
- [x] ~~Old aggregator (`get_stuckthreads_aggregate_minimal`) bugs
      (double-emit, dropped orphaned ends, HashMap flush order)~~ —
      OBSOLETE: replaced by `get_stuckthread_aggregates`.
- [ ] NEW aggregator (`get_stuckthread_aggregates`): the "found a pending
      begin" branch fires for ANY row with that tid — a re-reported WARNING
      closes the pending episode as if it completed (one real episode →
      several short "completed" ones) and then opens a fresh one. Check
      `request.is_none()` before pairing; merge re-reports instead.
- [ ] NEW aggregator: `begin` is the raw warning log-line timestamp — the
      valve fires AFTER the threshold, so episodes render ~threshold late.
      Decide: keep as-is (frontend displays what it gets) or derive
      begin = ts - duration. Write the decision down either way.
- [ ] Pairing safety net (end names are EMPTY so name-join is impossible):
      verify pairs by deriving start from both sides (begin.ts - begin.dur
      ≈ end.ts - end.dur within epsilon); mispairs from missing ends fail
      this check by construction.
- [ ] CONFIRMED in the field: corrupt timestamps (~1.8e19 ms, i.e. wrapped
      u64 subtraction in a release build) reached the frontend and crashed
      the /stuckthreads render until it grew guards (`formatTimestamp`,
      unkeyed eaches, `<svelte:boundary>`). The guards make it survivable,
      not correct — fix the subtraction at the source (see the ParseTID /
      naked-u64 parser item above).

- [ ] `get_stackframes`: add `ORDER BY idx` (row order is not guaranteed
      without it; preserve_insertion_order is likely, not promised).
- [ ] `get_cpu_series`: add `ORDER BY timestamp` (chart line + bisect assume
      sorted points).
- [ ] Error message policy sweep: pick embed-source OR chain-rendering
      (recommended: chain — bare per-layer Display + `report()` helper at the
      handler boundary walking `source()`), apply to ALL variants.
      Currently mixed; `#[error("Parsing Error")]` drops its source's story.
      Also: "quering" → "querying".
- [ ] Decide file-level atomicity for ingest: partial-file-on-corruption is
      the current (silent) choice; transaction-per-file gives all-or-nothing
      while keeping streaming. Write the decision as a comment on
      `append_cpumonitoring`.
- [ ] Ban panics in command-reachable code: `state.lock().unwrap()`,
      `store.get().unwrap()` in the parse thread. A panic in a Tauri command
      on Linux aborts the process (nounwind FFI boundary). Consider
      `#![warn(clippy::unwrap_used)]`.

## Backend — performance (measure first)

- [ ] Flamegraph the ingest 0.7s: `cargo flamegraph --release -- parse ...`.
      Wrapper per-value allocation (CString towers under append_row) →
      Arrow appender (IDEAS.md). Time inside libduckdb → it's the DB working;
      check preserve_insertion_order=false and re-bench against in-memory DB
      to isolate the file-backed WAL/checkpoint tax.
- [ ] Pin the pool-size invariant in a comment:
      `pool = 12 log kinds; no query headroom needed because ingest ≤ 1s` —
      and note dev (debug) builds violate the ≤1s assumption daily.

## Hygiene

- [ ] `util.rs`: remove the `let something = Vec::new()` lifetime probe
      (doesn't compile as-is); future probes → `#[cfg(test)]` or
      `_named // TODO(dinesh)` so WIP is legible.
- [ ] Split `util.rs` into `ingest` (discovery + orchestration + pipeline)
      and an `fs`/mmap helper; make `Store.0` private behind methods
      (`init`, `path`, `pool_clone`/`with_conn`).
- [ ] Move shared row types out of `handlers::types` if store keeps importing
      them (storage layer depending on wire layer is inverted).
- [ ] Zoom permission: if Ctrl+± rejects, add
      `"core:webview:allow-set-webview-zoom"` to `capabilities/default.json`.

## Backend — index fragmentation page (contract: `src/lib/api/fragmentation.ts`)

- [ ] `fragmentation_snapshots() -> Vec<FragSnapshot>` — one row per
      capture (index count, max ratio, total pages), timestamp ascending.
- [ ] `fragmentation_indices(timestamp: u64) -> Vec<FragIndex>` — one
      capture's rows, ratio descending.
- [ ] `fragmentation_index_series(schema, table, index) -> Vec<FragPoint>`
      — one index across captures, timestamp ascending.
      Frontend treats `ratio` as 0–100 (avg_fragmentation_in_percent); if
      the log prints 0–1, scale in the parser, not here.
- [ ] `fragmentation_flagged(min_pages: u64, min_ratio: f64) -> Vec<FragFlag>`
      — one row per index flagged (ratio ≥ min_ratio AND pages ≥ min_pages)
      in at least one capture, with capture counts, first/last flagged
      time and the newest reading; latest ratio descending. Thresholds
      come from the UI (defaults 200 pages / 30 %).

## Backend — Glowroot ingest (contracts: `src/lib/api/glowroot.ts`, `glowroot-events.ts`; wire reference: `docs/glowroot-http-api.md`)

Backend and frontend are both in. Verified against the load-simulation Central
(0.14.8-beta.4): a 20-trace run stored 20 traces with their entries, queries,
query texts, timers and profiles in under two seconds. Also verified against an
embedded 0.14.0 (offline viewer on localhost:4000): about 2,000 requests over at
most 5 connections.

**Commands** (names and argument shapes: the contract file). All nine exist in
`ingest/handlers.rs` and are registered in `lib.rs`:
- [x] `glowroot_connect`, `glowroot_login`, `glowroot_disconnect` — the session
      lives in `AppState.glowroot` (`ingest/session.rs`); the latest connect
      wins, a disconnect cancels everything running on the session.
- [x] `glowroot_agents`, `glowroot_agent_layout` — an empty agent id means the
      embedded agent, whose layout is read fresh from the global layout each
      time (a login changes its permissions).
- [x] `glowroot_count` — window, agent, type and name only: the endpoint rejects
      the duration band and the text filters, so the number is an upper bound.
- [x] `glowroot_ingest`, `glowroot_cancel`, `glowroot_runs` — one run at a time,
      cancellable, history from the database; a run left "running" by a
      crash is marked failed.

**Events** — `ingest/events.rs`, emitted by the single writer (`ingest/run.rs`),
progress coalesced to about five a second; `finished` exactly once.

**How a run works**, one module each: `listing.rs` splits a window newest half
first until every page fits (the server keeps the slowest N, so an overflowing
page lost its fastest traces, not its oldest), `fetch.rs` reads the header and
only the parts it says exist, `run.rs` fetches with `workers` requests in
flight and one writer commits batches of up to 100 in a transaction each.
`client.rs` is the only way to reach the collector: retry with jittered backoff
on throttling, 502/503/504 and connection errors, cancellation everywhere.
Every request of a run passes one `pace.rs` pacer: at most `workers` in flight,
at most `requestsPerSecond` started, listing at most 2 at a time. A 503, a 429
or Cassandra throttling pauses everyone (honouring `Retry-After`, up to a
minute) and halves the requests in flight, which grow back by one as requests
succeed. A 401/403 ends the run as failed; so do 3 traces in a row refused for
overload, and 25 failures of any kind in a row.

**Storage** — `schema.sql`, `store/glowroot.rs`. Child tables carry a growing
`trace_key` instead of agent and trace ids, and no keys or indices: DuckDB's
per-row-group min/max makes `WHERE trace_key = ?` cheap because a trace's rows
are written together. `options` and the other JSON columns are plain strings,
see the first open item.

**Open**
- [ ] DuckDB's JSON extension is not bundled: the embedded engine reports
      `install_mode = REPOSITORY`, so an `options JSON` column would need a
      network download on a fresh machine and could stop the app opening a
      database. The columns are `STRING` for now. Enabling the `duckdb` crate's
      `json` feature would bundle it and allow real `JSON` columns.
- [ ] Query texts are fetched one request at a time inside a trace, so the first
      traces of a run are slow until the text cache warms up.
- [ ] DuckDB aborts (debug) on a sorted query over a table another connection is
      updating ("Assertion `min_val <= input`" in its integer compression).
      `runs()` avoids it by sorting in Rust; the SQL console is still exposed.
      Untried fix: `SET disabled_optimizers = 'compressed_materialization'` on
      every pooled connection.
- [ ] Two `parser::stuckquery` MSSQL tests fail on `main` ("cannot parse integer
      from empty string"); unrelated to the ingest (Dinesh).
- [x] CLI: `sps glowroot ingest URL -d DB [--last 8h | --from … --to …] …` with
      every GUI option as a flag (`--help` lists them), plus `glowroot agents`,
      `glowroot count` and `glowroot runs`. Ctrl-C cancels cleanly (exit 130).
- [x] Ingest modes: `points` (CLI default; only `glowroot_points`, 20,893
      points in 2.3 s on the embedded test collector), `headers` (one request
      per trace, `details_fetched` false) and `full` (the contract's default,
      so the GUI is unchanged). `--all` drops the cap. `sps glowroot trace` and
      `glowroot_fetch_trace` fetch one trace whole (run id 0).
- [ ] GUI for the above: a points list with a fetch button per row (later).
- [x] Logs go to an hourly file in `sps logs` (12 kept) and WARN+ to stderr;
      stdout carries only command output.
- [x] `sps agents` / `sps agents glowroot`: guides for AI agents (files →
      tables, how they relate), prose in `src/agents/*.md`, columns filled from
      `schema.sql`; a test fails when a table has no section.
- [ ] `tests/glowroot_live.rs` (ignored by default) runs an ingest against a real
      collector: `SPS_GLOWROOT_URL=http://host:4000 SPS_GLOWROOT_AGENT=agent-id
      cargo test --test glowroot_live -- --ignored`; `SPS_GLOWROOT_HOURS`,
      `SPS_GLOWROOT_MAX` and `SPS_GLOWROOT_WORKERS` size it.

## Frontend (Claude)

- [ ] Trace browser for the ingested Glowroot traces (list, filter, detail
      with timer and entry trees, per-trace queries): the backend has landed.
- [ ] Nothing else blocking. On request: `user` column in cpumemstats table,
      chart point-click → dump selection, ingest "indexing…" phase
      (see IDEAS.md).
