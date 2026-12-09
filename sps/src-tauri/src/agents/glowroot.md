# sps: Glowroot traces guide for agents

sps can pull request traces from a Glowroot collector, an agent's embedded UI
or Glowroot Central, into the same kind of DuckDB database as the log bundle.
Traces explain *why* a request was slow: its timers, the queries it ran, its
log entries and sampled call stacks.

## Workflow

1. `sps glowroot count <url> --last 8h` shows how many slow and error traces
   each transaction type has in the window. It counts before the duration band
   and text filters, so it is an upper bound.
2. On Central, `sps glowroot agents <url>` lists the agents and rollups to pass
   as `--agent`. An embedded collector has one agent: leave `--agent` out.
3. `sps glowroot ingest <url> -d traces.duckdb --last 8h …` lists the traces.
   `--mode` says how much of each to fetch:
   - `points` (the default): only the points, into `glowroot_points`. No
     request per trace, so even a long window lists in seconds.
   - `headers`: one request per trace, into `glowroot_traces`: headline, name,
     user, error and thread statistics, but no entries, queries or profiles.
   - `full`: everything, which takes many requests per trace (mostly query
     texts) and is slow on large windows.

   `--max-traces` caps the list (newest kept); `--all` lists everything in the
   window instead. `sps glowroot ingest --help` lists every option: types,
   name, duration band (`--min`, `--max`), text filters, workers and rate.
4. `sps glowroot trace <url> <trace-id> -d traces.duckdb` fetches one trace
   with everything it has. The usual way to work is to list points, choose
   traces from `glowroot_points`, and fetch those one at a time. `--agent` is
   needed only for a trace that is not in `glowroot_points`.
5. `sps schema traces.duckdb` and `sps query "<sql>" -d traces.duckdb` read
   them, as for a bundle.

Notes for running it:

- The newest traces are fetched first, so when `--max-traces` cuts the list the
  newest are kept.
- Traces already in the database are skipped unless `--replace` is given, so
  repeating a command only adds what is new. Points are never stored twice.
- Log in with `--user`; the password comes from `SPS_GLOWROOT_PASSWORD` or
  `--password-stdin`.
- sps slows down by itself when the collector answers that it is busy, and stops
  a run that keeps being refused. Lower `--workers` or `--rate` on a collector
  that is shared with other people.
- `--json` prints the result to stdout; progress goes to stderr. Ctrl-C stops a
  run and keeps what was already fetched.

## Times and units

`start_time`, `capture_time`, `started_at` and `finished_at` are UTC, in
milliseconds since the Unix epoch. Durations are nanoseconds (`_nanos`), sizes
bytes (`_bytes`). Glowroot reports a thread statistic it could not measure as -1.
Columns holding JSON text: `detail`, `location_stack`, `error_exception`, `tree`
and the run's `options`.

## How the tables relate

`glowroot_traces` has one row per trace. Every other trace table refers to it by
`trace_key`, a number sps assigns as it stores each trace. A trace is
identified in Glowroot by `agent_id` plus `trace_id`; `trace_key` is only sps's
own, and a trace fetched again gets a new one. Each trace belongs to the run
(`run_id`) that stored it; a trace fetched on its own with `glowroot trace` has
`run_id` 0. `glowroot_points` joins to `glowroot_traces` on `agent_id` and
`trace_id`.

Query texts are stored once in `glowroot_query_texts` and referred to by
`text_key` from `glowroot_trace_entries` and `glowroot_trace_queries`.

Trees (timers, entries) are flattened in pre-order: `idx` is a node's position,
`parent_idx` its parent's (empty at a root) and `depth` how deep it is.

## Tables

### glowroot_runs

One row per ingest: where from, which agent, when, how it ended (`outcome` is
running, completed, cancelled or failed, with a `message` when it failed) and
how many traces were planned (`total`), stored and failed. `options` holds every
option the run used.

<!-- columns: glowroot_runs -->

### glowroot_traces

One row per trace: transaction type and name, headline, user, when it started
and was captured, how long it took, whether it errored (`error_message`,
`error_exception`), CPU, blocked and waited time and allocated memory of its main
and auxiliary threads, and how many entries, queries and profile samples it has.
`entries_existence`, `queries_existence` and `profile_existence` are yes, no or
expired: "no" means the trace never had that part, "expired" that the collector
had already deleted it, so the matching table has no rows for the trace.
`details_fetched` is false for a trace stored by a headers-mode run: its
entries, queries and profiles were not asked for, whatever the existence
columns say. Fetch it with `glowroot trace` to get them.

<!-- columns: glowroot_traces -->

### glowroot_points

One row per trace a points-mode run listed: `capture_time`, `duration_nanos`,
the `transaction_type` it was listed under, and whether it is a slow trace, an
error trace or both (`slow`, `error`). This is what to filter and sort when
choosing which traces to fetch. Headline, name and user are not in a point;
they need the trace's header.

<!-- columns: glowroot_points -->

### glowroot_trace_attributes

The trace's attributes, one row per value.

<!-- columns: glowroot_trace_attributes -->

### glowroot_trace_timers

Where the trace's time went: the timer tree of the main thread, the auxiliary
threads and async work (`kind` is main, aux or async; `idx` is the position
within its kind). `total_nanos` is the time inside the timer, `timer_count` how
often it ran.

<!-- columns: glowroot_trace_timers -->

### glowroot_trace_entries

The trace's log entries in the order they happened, `start_offset_nanos` after
the trace started. An entry is either a `message` or a query (`prefix`, the text
through `text_key`, and `suffix`, which often says how many rows came back).

<!-- columns: glowroot_trace_entries -->

### glowroot_trace_queries

Per trace, one row per distinct query: how often it ran (`execution_count`), the
total time (`total_nanos`) and rows (`total_rows`, when known).

<!-- columns: glowroot_trace_queries -->

### glowroot_query_texts

Every distinct query text once. `truncated` means only its beginning and end
are known because the collector no longer had the whole text.

<!-- columns: glowroot_query_texts -->

### glowroot_trace_profiles

Sampled call stacks of the main (`kind` = main) and auxiliary threads, as the
JSON text Glowroot sent: a tree of stack frames with how many samples passed
through each. `sample_count` is how many samples were taken.

<!-- columns: glowroot_trace_profiles -->
