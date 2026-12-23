# Benchmark: access log ingest

How fast sps parses access logs and stores them in DuckDB, measured with a
spike, `src-tauri/examples/insert_spike.rs`, on the `accesslog-optimization`
branch (December 2026). The spike has since been removed; it is in commit
`99635d5`.

## Summary

- **Parsing alone:** about **2.9 million rows/s (~2.5 GB/s)** with 16 workers:
  59 files, 2.5 GB, in about 1 second.
- **Parse and store, as sps did when measured** (one appender per file):
  about **7.1 s** for the same bundle (~410,000 rows/s). sps now uses one
  appender per chunk (`rows/chunk` below).
- **With `checkpoint_threshold = '10GB'` during the ingest:** about
  **5.9 s** (~490,000 rows/s), about 16% faster with no code change.
- Storing, not parsing, takes most of the time: parsing is ~1 s of ~6–7 s.

## Setup

|            |                                                                                     |
| ---------- | ----------------------------------------------------------------------------------- |
| Data       | one bundle's `access` folder: 59 files, 2519.3 MiB, 2,925,000 rows (29.25 lakh)     |
| Workers    | 16 (rayon pool, files split into one chunk per worker, as in `persist_in_parallel`) |
| Database   | a fresh file with the real `schema.sql` for every run, unless noted                 |
| Timing     | parse + append + final `CHECKPOINT`; opening the database is not timed              |
| Page cache | warmed before the first mode, so no run is charged for disk reads                   |

Reproduce: restore the spike from `99635d5`, then run it from `src-tauri`:

```
git checkout 99635d5 -- src-tauri/examples/insert_spike.rs
```

```
cargo run --release --example insert_spike -- <bundle>/access 16
```

At `99635d5` the spike calls the old `store::append_accesslogs(&cnx, …)`;
with the current store it needs the appender-taking form.

## Modes

| Mode           | What it does                                                                     |
| -------------- | -------------------------------------------------------------------------------- |
| `parse`        | parse only, nothing stored: the floor for everything else                        |
| `rows/file`    | today's code: `store::append_accesslogs`, one appender per file                  |
| `rows/chunk`   | the same row appends, one appender per worker for all its files                  |
| `arrow/chunk`  | Arrow `RecordBatch`es of 2048 rows, one appender per worker                      |
| `arrow/writer` | workers parse and build batches; one thread appends them all over one connection |

## Results (16 workers)

Times are seconds for the whole bundle. Values marked ≈ were computed from a
reported rows/s figure, as 2,925,000 rows ÷ rows/s.

| Mode           | On disk (default) | On disk, `checkpoint_threshold = '10GB'` | In memory | In memory, then `Store::persist` to a file |
| -------------- | ----------------- | ---------------------------------------- | --------- | ------------------------------------------ |
| `parse`        | 0.993             | 1.045                                    | 0.999     | 1.007                                      |
| `rows/file`    | ≈ 7.13            | **5.947**                                | ≈ 4.18    | 9.079                                      |
| `rows/chunk`   | ≈ 6.39            | 5.919                                    | ≈ 2.59    | 8.437                                      |
| `arrow/chunk`  | ≈ 6.36            | 6.177                                    | ≈ 2.79    | 7.980                                      |
| `arrow/writer` | ≈ 7.13            | 7.380                                    | ≈ 32.5    | not measured                               |

The same results as rows per second:

| Mode           | On disk (default) | On disk, 10GB threshold | In memory  | Memory, then persist |
| -------------- | ----------------- | ----------------------- | ---------- | -------------------- |
| `parse`        | ~2,950,000        | ~2,800,000              | ~2,930,000 | ~2,900,000           |
| `rows/file`    | 410,000           | ≈ 492,000               | 700,000    | ≈ 322,000            |
| `rows/chunk`   | 458,000           | ≈ 494,000               | 1,130,000  | ≈ 347,000            |
| `arrow/chunk`  | 460,000           | ≈ 474,000               | 1,050,000  | ≈ 367,000            |
| `arrow/writer` | 410,000           | ≈ 396,000               | 90,000     | not measured         |

Final `CHECKPOINT` alone: about **1 s** of the default on-disk time, measured
with a run that left it out.

## Findings

1. **Parsing is not the bottleneck.** It takes ~1 s at ~2.5 GB/s; storing
   takes the other 5–6 s. Faster timestamp parsing could save at most a
   fraction of that second.
2. **Arrow does not help.** `arrow/chunk` and `rows/chunk` are within a few
   percent of each other in every setup, sometimes one ahead, sometimes the
   other. The per-value `ToSql` conversion is not where the time goes.
3. **One writer thread is slower than parallel appenders** in every setup.
   Parallel appenders to one table do not conflict. In memory, the single
   writer collapses to 90,000 rows/s; the cause is not known (one guess: its
   one large uncommitted transaction cannot be written out to a file in
   memory and spills).
4. **Writing to disk costs ~3.7 s** (`rows/chunk`: 6.4 s on disk against 2.6 s
   in memory), of which ~1 s is the final checkpoint.
5. **Loading in memory and then copying to the file is slower:**
   `COPY FROM DATABASE` (`Store::persist`) took ~5.8 s on its own, more than
   writing to the file directly.
6. **Automatic checkpoints during the ingest cost ~16% of today's time.** With
   `checkpoint_threshold = '10GB'`, `rows/file` drops from ~7.1 s to 5.9 s
   and catches up with `rows/chunk`: the gap between one appender per file
   and one per chunk on disk was the extra commits each triggering a
   checkpoint, not the appenders themselves.

## Caveats

- Every figure is from a single run; differences under ~5% are noise.
- The 10GB-threshold run also had `disabled_optimizers =
'compressed_materialization'` active in `schema.sql`; if the earlier runs
  did not, two things changed at once. The pattern in finding 6 points to the
  threshold, but a `rows/file` run with only the optimizer line active would
  confirm it.
- No 1-worker results were recorded, so these numbers do not show how each
  mode scales with workers.
- With a high threshold the WAL can grow to about the size of the ingested
  data before the final checkpoint: ~2.5 GB of free disk for this bundle.
