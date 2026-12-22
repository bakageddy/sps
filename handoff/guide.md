# Handoff: state of sps as of 2026-12-22

Written at the end of a long Claude Code session on the Linux machine, to pick
the work up on the Mac. Read this first; it records decisions that are not in
the code or the commit messages.

## Working agreements (for any Claude session on this repo)

- **No Claude attribution** in commits or PRs: no `Co-Authored-By`, no
  "Generated with" lines. Plain subject + body. Subject style: `add: …`,
  `remove: …`, `version: vYYYY.MM.DD`.
- **Discuss before editing.** A question opens a discussion, not a work order.
  "got it" is an acknowledgement, not approval; wait for "ok", "yes", "do it".
- **No builds or tests without asking** (`cargo check/build/test`). svelte-check
  has been fine to run.
- **No deletions, amends, force-pushes or history rewrites without a per-action
  yes.** Propose the exact command and stop.
- **Edit files with an editor tool, never python/sed scripts.**
- Shell commands handed to Dinesh: one bare command per block, no inline `#`
  comments (his zsh passes them as arguments), always name the remote
  (`origin`).
- Frontend: Svelte 5 runes, headless D3, plain CSS themes. Contract comments in
  `src/lib/api/*.ts` describe shapes and ordering in words, never SQL. Say
  "indices", not "indexes".
- Don't read dependency sources (duckdb etc.); label claims about their
  internals as unverified.
- Never hash or compare stack traces to group them.

## Git state

- `main`: v2026.12.10 released, tagged and pushed (commits `b18b1a6`, `72ce68e`).
- `duckdb_migration`: main's release merged into it locally (`34895aa`); it was
  not pushed as of 2026-12-14. Check before relying on it.
- `glowroot-gui` (current): `0b9ce77` has the Glowroot traces view and the
  first access-log work; the commit after it has everything listed under
  "Since 0b9ce77" below.
- **Pushing from the Linux machine fails** (`Permission denied (publickey)`:
  no ssh-askpass in Claude's sandbox). Dinesh pushes himself.

## Nothing Rust has been compiled since the traces work

`cargo check` has not run on: the ScatterFilter headline/user/limit change,
the `--only` / `--all` / `--no-healthmeter` flags, the `flush_results`
removal, or the test removal. Run `cargo check` first thing.

## Glowroot traces view (Glowroot tab → Traces)

Recreates Glowroot 0.14's Transactions page, slow-traces tab, over the traces
in the open database, laid out like Glowroot (Dinesh supplied a screenshot as
the wireframe).

- Top: agent picker | type picker, range picker on the right.
- Left: transaction list aggregated from stored traces. **No "limit exceeded"
  bucket** (the point of the feature). Sorts: total time (%), average time
  (ms), trace count, max time (ms). Ten rows, "Show more" doubles.
  "Not fetched yet" = points whose trace header is not stored.
- Right card: title, a single "Slow traces (N)" tab (the other Glowroot tabs
  need aggregates we don't store), chart toolbar (zoom out, refresh, help),
  scatter (canvas; drag-box zoom, double-click back, click opens the trace),
  criteria form applied by **Refresh**: response time >/<, headline/URL, user,
  include slow/error, result limit (default 500).
- Decisions:
  - Ranges count back from the **newest stored trace** of the agent and type,
    not from now (the database is usually a snapshot of the past).
  - Headline/user filters are case-insensitive and only match stored traces;
    point-only (hollow) dots never match a set filter.
  - Result limit keeps the **slowest** N. The frontend asks for N+1 to know it
    was cut ("Showing the slowest 500…", "+" on the tab count).
  - Slow dots are blue, not Glowroot's gold, to stay distinct from red errors.
  - Captured-trace bias is labelled: these are slow/errored traces only.
- Files: `src/lib/components/glowroot/{TracesView,TransactionTree,
  SlowTraceScatter,TraceModal,ProfileTree}.svelte`, `units.ts`,
  `src/lib/glowroot-traces.svelte.ts`, `src/lib/api/glowroot.ts`;
  backend `store/glowroot_view.rs`, `ingest/browse.rs`, `ingest/profile.rs`
  (iterative JSON flattening for profile trees deeper than serde's limit).
- The `glowroot_view` tests were removed at Dinesh's request.
- Not visually verified in the running app yet.

## DuckDB crash during concurrent ingest

Symptom: a `StringCompress` assertion when the Traces tab read the database
while a Glowroot Central ingest appended to it. Workaround added to
`schema.sql`:

    SET GLOBAL disabled_optimizers = 'compressed_materialization';

GLOBAL because the schema runs on one pooled connection. **Unverified**: run a
Central ingest with the Traces tab open to confirm. Throttling WARN lines from
Central (Cassandra RequestThrottlingException) are expected retries.

## Access logs

- They live in a **separate folder of the bundle, usually `access`**. sps does
  not look for it; it reads whatever path the CLI is given:

      sps parse <bundle>/access -d bundle.duckdb --only access --zone Area/City

  Pass `--zone`: that folder has no `HealthMeter.html`.
- Files: names starting `access_log`, ending `.txt`. Table `accesslogs`
  (IPs stored as UINTEGER; `span_ms` = logged seconds × 1000).
- Documented in `src-tauri/src/agents/bundle.md` (printed by `sps agents`).
- **Open bug in `AccessLogParser::next`:** after skipping `#` lines, the loop
  consumes the first non-comment line (`let _ = tok.get_line();`) and then
  parses the *next* line, so every call drops one entry: half the requests are
  lost. The first bug (state never leaving `Initial`, zero rows) is fixed.

## CLI: choosing what to parse

    sps parse <path> -d db                         every kind (= --all)
    sps parse <path> -d db --only connectiondump,threaddump
    sps parse <path> -d db --no-healthmeter

- `--only` kinds: cpumemstats, cpumonitoring, connectiondump, threaddump,
  stuckthreads, stuckqueries, runningqueries, fragmentationratio, access.
- `--all` conflicts with `--only`. HealthMeter is read regardless (it carries
  the zone) unless `--no-healthmeter`.
- Implemented by filtering in `get_files(root, &Selection)`; unselected kinds
  get no files. `types::{LogKind, Selection}`; the GUI passes
  `Selection::ALL`.

## Since 0b9ce77

- `flush_results` removed: it flushed brand-new, empty appenders, so it never
  wrote anything.
- CLI flags above; agent guide updated for access logs and the flags.
- `glowroot_view` tests removed; `store/glowroot.rs` test fixtures back to
  private.
- Dinesh's own edits: `ok_or` cleanups in `util.rs`, `dbg!` removed from
  `access.rs`.

## Known UI issues, not fixed

- **Shell layout breaks** (sidebar stops partway, page content pushed down,
  window scrolls): `.shell { height: 100vh }` in `src/routes/+layout.svelte`.
  Likely WebKitGTK computing `vh` wrong under fractional scaling. Proposed fix:
  `height: 100%` (html/body are already 100%). Not applied.
- **"Count traces in window" seems missing**: it is inside the Run section,
  which only renders once connected and the agent layout has loaded (Central:
  after picking an agent; a failed layout load hides it silently). Proposed:
  always show it once connected, disabled with the reason. Not applied.

## Parsing refactor: discussed, deferred

Decision (2026-12-22): **no changes to `parse_*_and_persist` or `Context` for
now.** What was found and proposed, for when it is picked up:

- Each `parse_*_and_persist` repeats ~50 lines: map file, UTF-8 check, emit
  `ingest:file`, report bad entries, append. cd's exception
  (`UnrecognizedConnectionDumpEntry` ignored) is an empty `if` branch inside a
  copy.
- **Silent file drop:** `.flat_map(|e| -> Result<(Mmap, &Path)> …)` discards a
  file that fails to map, with no event and no log.
- Appenders flush on drop and the error is swallowed; an explicit
  `appender.flush()?` at the end of each `append_*` would surface it.
- Thread results are reported with `warn!` only: the CLI still exits 0 and the
  GUI shows "finished" when a whole kind failed. Proposal: join the handles,
  emit kind-level `ingest:error`, return an error so `sps parse` exits non-zero
  (agents and scripts rely on the exit code).
- **Possible panic:** `chunks(len / 16)` when `len / 16 == 0` (e.g. access logs
  with 11–15 files). Check every chunked kind's divisor.
- **Possible pool timeouts:** chunking can start more threads than the r2d2
  pool's 12 connections; waiters fail after r2d2's default 30 s.
- File discovery is by name prefix in one folder (`cd` matches any `cd*.txt`).
- Smallest cleanup Dinesh did not reject outright: one `report(ctx, file, msg)`
  function, `let … else { continue }` instead of `if let Ok … else
  unwrap_err()`, `filter_map` + `match` for entries with cd's exception as a
  match arm. A generic `good_entries` adapter was rejected as too much
  machinery.
- Decoupling the UI handle from parsing (the smell: `Context` carries both the
  zone the parsers need and the `AppHandle` only the UI needs). Options:
  - channel of `IngestEvent` with one consumer at the edge: best decoupling,
    but can hang if a Sender outlives the work, unbounded queues can flood
    (use `sync_channel`), and "finished" must wait for the drain;
  - observer/sink trait (`TauriSink`, `CliSink`, test sink): simpler, no new
    failure modes, but still synchronous and needs `Sync`;
  - return a report: no live progress.
  - Leaning: sink trait plus a per-file error cap. Any option needs the cap.

## Code quality notes (from the session)

Strong: mmap + borrowed `&str` + `Cow` zero-copy parsers yielding a `Result`
per entry, streamed into DuckDB appenders; enums mapped to DuckDB ENUMs;
`Tables` as the single source of names; agent guide columns filled from
`schema.sql` (fails if a table is missing); one code path for CLI and GUI.

Weak: copy-paste orchestration in `util.rs` with magic numbers; silent failure
modes (no row counts, swallowed flush errors, exit code 0 on failure);
`error.rs` kitchen sink (acknowledged). The fix order suggested: shared ingest
loop with row counts and explicit flush, act on thread results, a row-count
test per parser.

## Repository layout

Done on 2026-12-22: the old Rust-only project (`old/`) is removed and the app
is the repo root (`src/`, `src-tauri/`, `package.json` at the top). The two
`.gitignore` files are merged, the template README is gone, and the
workflows no longer use `sps/` paths.

- `.github/workflows/ci.yml` runs on **every push to any branch** and on PRs:
  svelte-check + vite build, `cargo fmt --check` + clippy (no `cargo test`:
  the tests need the real log bundles in `src-tauri/test`, never pushed),
  a schema.sql check (applies, idempotent, every `Tables` name exists), then
  linux and macOS bundles as artifacts. Switched from npm to pnpm (the repo
  has no package-lock.json). Expect the first runs to fail on fmt or clippy:
  nothing had compiled when it was turned on.
- `.github/workflows/release.yml` alone builds and publishes tags
  (`git tag vYYYY.MM.DD && git push origin vYYYY.MM.DD`).
- On the Linux machine, the old checkout leaves untracked leftovers in `old/`
  and `sps/` (node_modules, .svelte-kit, build): safe to delete by hand.
