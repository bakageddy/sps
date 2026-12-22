//! Spike: which way of appending access logs to DuckDB is fastest, and how
//! each scales with workers. Not part of the app.
//!
//!     cargo run --release --example insert_spike -- <access-folder> [threads]
//!
//! Every mode parses the same files, chunked over a rayon pool exactly like
//! `persist_in_parallel`, into a fresh database file (real schema.sql), then
//! CHECKPOINTs. Each mode runs with 1 worker and with `threads` workers
//! (default: one per core). The time covers parse + append + checkpoint,
//! not opening the database.
//!
//! Modes:
//! - parse:         parse only, nothing stored (the floor)
//! - rows/file:     today's code: store::append_accesslogs, one appender per file
//! - rows/chunk:    append_rows, one appender per chunk (all of a worker's files)
//! - arrow/chunk:   Arrow RecordBatches of BATCH_ROWS rows, one appender per chunk
//! - arrow/writer:  workers only parse and build batches; one thread appends
//!                  them all through a single connection (tests contention)

use std::{
    error::Error,
    fs,
    num::{NonZeroU32, NonZeroUsize},
    ops::Deref,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    thread,
    time::Instant,
};

use duckdb::{
    Appender,
    arrow::{
        array::{ArrayRef, StringBuilder, UInt16Builder, UInt32Builder, UInt64Builder},
        datatypes::{DataType, Field, Schema, SchemaRef},
        record_batch::RecordBatch,
    },
};
use memmap2::Mmap;
use rayon::prelude::*;
use sps_core::{
    parser::{
        access::{AccessLog, AccessLogParser},
        tokenizer,
    },
    store::{self, Store},
    util::map_file,
};

type R<T> = Result<T, Box<dyn Error + Send + Sync>>;

/// DuckDB's vector size. Whether the Arrow appender takes larger batches is
/// unverified, so batches stay at one vector.
const BATCH_ROWS: usize = 2048;
const TABLE: &str = "accesslogs";

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Parse,
    RowsPerFile,
    RowsPerChunk,
    ArrowPerChunk,
    ArrowWriter,
}

impl Mode {
    const ALL: [Mode; 5] = [
        Mode::Parse,
        Mode::RowsPerFile,
        Mode::RowsPerChunk,
        Mode::ArrowPerChunk,
        Mode::ArrowWriter,
    ];

    fn name(self) -> &'static str {
        match self {
            Mode::Parse => "parse",
            Mode::RowsPerFile => "rows/file",
            Mode::RowsPerChunk => "rows/chunk",
            Mode::ArrowPerChunk => "arrow/chunk",
            Mode::ArrowWriter => "arrow/writer",
        }
    }
}

fn main() -> R<()> {
    let mut args = std::env::args().skip(1);
    let dir = PathBuf::from(args.next().ok_or("usage: insert_spike <access-folder> [threads]")?);
    let threads = match args.next() {
        Some(n) => n.parse::<NonZeroUsize>()?,
        None => thread::available_parallelism()?,
    };

    let files = access_files(&dir)?;
    let bytes: u64 = files
        .iter()
        .map(|f| fs::metadata(f).map(|m| m.len()).unwrap_or(0))
        .sum();
    println!(
        "{} files, {:.1} MiB, up to {threads} workers, batches of {BATCH_ROWS} rows\n",
        files.len(),
        bytes as f64 / (1024.0 * 1024.0)
    );

    // Warm the page cache so the first mode is not charged for disk reads.
    for file in &files {
        let mmap = map_file(file)?;
        tokenizer::from_utf8(&mmap)?;
    }

    let mut worker_counts = vec![1, threads.get()];
    worker_counts.dedup();

    println!(
        "{:<13} {:>7} {:>11} {:>9} {:>12} {:>9}",
        "mode", "workers", "rows", "secs", "rows/s", "MiB/s"
    );
    for mode in Mode::ALL {
        for &workers in &worker_counts {
            match run(mode, &files, workers) {
                Ok((rows, secs)) => println!(
                    "{:<13} {:>7} {:>11} {:>9.3} {:>12.0} {:>9.1}",
                    mode.name(),
                    workers,
                    rows,
                    secs,
                    rows as f64 / secs,
                    bytes as f64 / (1024.0 * 1024.0) / secs
                ),
                Err(e) => println!("{:<13} {:>7} failed: {e}", mode.name(), workers),
            }
        }
    }
    Ok(())
}

/// Same rule as get_files: names starting `access_log`, ending `.txt`.
fn access_files(dir: &Path) -> R<Vec<PathBuf>> {
    let mut files: Vec<PathBuf> = fs::read_dir(dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("access_log") && n.ends_with(".txt"))
        })
        .collect();
    files.sort();
    if files.is_empty() {
        return Err(format!("no access_log*.txt in {}", dir.display()).into());
    }
    Ok(files)
}

/// One mode with `workers` workers into a fresh database. Returns the rows
/// stored (or parsed, for `parse`) and the seconds taken.
fn run(mode: Mode, files: &[PathBuf], workers: usize) -> R<(u64, f64)> {
    let db = std::env::temp_dir().join(format!(
        "sps-insert-spike-{}-{workers}.duckdb",
        mode.name().replace('/', "-")
    ));
    remove_database(&db);

    // One connection per worker, plus the writer's in arrow/writer.
    let connections = NonZeroU32::try_from(workers as u32 + 1)?;
    let store = Store::init_with_size(Some(&db), connections)?;
    let pool = rayon::ThreadPoolBuilder::new().num_threads(workers).build()?;
    let chunk_size = files.len().div_ceil(workers);

    let start = Instant::now();
    let rows = if mode == Mode::ArrowWriter {
        run_with_writer(&pool, &store, files, chunk_size, workers)?
    } else {
        pool.install(|| {
            files
                .par_chunks(chunk_size)
                .map(|chunk| run_chunk(mode, chunk, &store, None))
                .sum::<R<u64>>()
        })?
    };
    store.checkpoint()?;
    let secs = start.elapsed().as_secs_f64();

    if mode != Mode::Parse {
        let stored: i64 = store
            .get()?
            .query_row(&format!("SELECT count(*) FROM {TABLE}"), [], |r| r.get(0))?;
        if stored as u64 != rows {
            return Err(format!("appended {rows} rows but the table has {stored}").into());
        }
    }

    drop(store);
    remove_database(&db);
    Ok((rows, secs))
}

/// The spike's own database and WAL in the temp folder, from an earlier run.
fn remove_database(db: &Path) {
    let _ = fs::remove_file(db);
    let _ = fs::remove_file(db.with_extension("duckdb.wal"));
}

fn run_with_writer(
    pool: &rayon::ThreadPool,
    store: &Store,
    files: &[PathBuf],
    chunk_size: usize,
    workers: usize,
) -> R<u64> {
    let (tx, rx) = mpsc::sync_channel::<RecordBatch>(workers * 2);
    thread::scope(|s| {
        let writer = s.spawn(move || -> R<()> {
            let cnx = store.get()?;
            let mut appender = cnx.appender_to_db(TABLE, "main")?;
            for batch in rx {
                appender.append_record_batch(batch)?;
            }
            appender.flush()?;
            Ok(())
        });

        let parsed = pool.install(|| {
            files
                .par_chunks(chunk_size)
                .map(|chunk| run_chunk(Mode::ArrowWriter, chunk, store, Some(&tx)))
                .sum::<R<u64>>()
        });
        drop(tx);
        let written = writer.join().map_err(|_| "writer thread panicked")?;
        written?;
        parsed
    })
}

fn run_chunk(
    mode: Mode,
    chunk: &[PathBuf],
    store: &Store,
    tx: Option<&mpsc::SyncSender<RecordBatch>>,
) -> R<u64> {
    let mut rows = 0u64;
    match mode {
        Mode::Parse => {
            for file in chunk {
                let mmap = map_file(file)?;
                rows += entries(&mmap)?.count() as u64;
            }
        }
        Mode::RowsPerFile => {
            let cnx = store.get()?;
            for file in chunk {
                let mmap = map_file(file)?;
                store::append_accesslogs(&cnx, entries(&mmap)?.inspect(|_| rows += 1))?;
            }
        }
        Mode::RowsPerChunk => {
            let cnx = store.get()?;
            let mut appender = cnx.appender_to_db(TABLE, "main")?;
            for file in chunk {
                let mmap = map_file(file)?;
                append_rows(&mut appender, entries(&mmap)?.inspect(|_| rows += 1))?;
            }
            appender.flush()?;
        }
        Mode::ArrowPerChunk => {
            let cnx = store.get()?;
            let mut appender = cnx.appender_to_db(TABLE, "main")?;
            let mut batch = Batch::new();
            for file in chunk {
                let mmap = map_file(file)?;
                for entry in entries(&mmap)? {
                    rows += 1;
                    if batch.push(&entry) {
                        appender.append_record_batch(batch.finish()?)?;
                    }
                }
            }
            if batch.len > 0 {
                appender.append_record_batch(batch.finish()?)?;
            }
            appender.flush()?;
        }
        Mode::ArrowWriter => {
            let tx = tx.ok_or("arrow/writer needs the channel")?;
            let mut batch = Batch::new();
            for file in chunk {
                let mmap = map_file(file)?;
                for entry in entries(&mmap)? {
                    rows += 1;
                    if batch.push(&entry) {
                        tx.send(batch.finish()?)?;
                    }
                }
            }
            if batch.len > 0 {
                tx.send(batch.finish()?)?;
            }
        }
    }
    Ok(rows)
}

/// The well-formed entries of one file; bad lines are skipped, as in the app.
fn entries(mmap: &Mmap) -> R<impl Iterator<Item = AccessLog<'_>>> {
    let text = tokenizer::from_utf8(mmap.deref())?;
    Ok(AccessLogParser::new(text).filter_map(Result::ok))
}

/// The same row shape as store::append_accesslogs, on a caller's appender.
fn append_rows<'a>(
    appender: &mut Appender<'_>,
    logs: impl Iterator<Item = AccessLog<'a>>,
) -> duckdb::Result<()> {
    appender.append_rows(logs.map(|e| {
        (
            e.timestamp,
            e.user,
            e.span_ms,
            e.method,
            e.encoding,
            e.status_code,
            e.uri,
            e.client_ip,
            e.server_ip,
            e.sent_bytes,
            e.query_params,
            e.headers,
        )
    }))
}

/// Column builders in accesslogs' column order. `method` and `encoding` go
/// in as Utf8 and rely on DuckDB casting them to the ENUM columns.
struct Batch {
    schema: SchemaRef,
    len: usize,
    timestamp: UInt64Builder,
    user: UInt64Builder,
    span_ms: UInt64Builder,
    method: StringBuilder,
    encoding: StringBuilder,
    status_code: UInt16Builder,
    uri: StringBuilder,
    client_ip: UInt32Builder,
    server_ip: UInt32Builder,
    sent_bytes: UInt32Builder,
    query_params: StringBuilder,
    headers: StringBuilder,
}

impl Batch {
    fn new() -> Self {
        let schema = Arc::new(Schema::new(vec![
            Field::new("timestamp", DataType::UInt64, false),
            Field::new("user", DataType::UInt64, true),
            Field::new("span_ms", DataType::UInt64, false),
            Field::new("method", DataType::Utf8, false),
            Field::new("encoding", DataType::Utf8, false),
            Field::new("status_code", DataType::UInt16, false),
            Field::new("uri", DataType::Utf8, false),
            Field::new("client_ip", DataType::UInt32, false),
            Field::new("server_ip", DataType::UInt32, false),
            Field::new("sent_bytes", DataType::UInt32, true),
            Field::new("query_params", DataType::Utf8, true),
            Field::new("headers", DataType::Utf8, true),
        ]));
        Self {
            schema,
            len: 0,
            timestamp: UInt64Builder::with_capacity(BATCH_ROWS),
            user: UInt64Builder::with_capacity(BATCH_ROWS),
            span_ms: UInt64Builder::with_capacity(BATCH_ROWS),
            method: StringBuilder::new(),
            encoding: StringBuilder::new(),
            status_code: UInt16Builder::with_capacity(BATCH_ROWS),
            uri: StringBuilder::new(),
            client_ip: UInt32Builder::with_capacity(BATCH_ROWS),
            server_ip: UInt32Builder::with_capacity(BATCH_ROWS),
            sent_bytes: UInt32Builder::with_capacity(BATCH_ROWS),
            query_params: StringBuilder::new(),
            headers: StringBuilder::new(),
        }
    }

    /// Adds one row; true once the batch holds BATCH_ROWS rows.
    fn push(&mut self, e: &AccessLog) -> bool {
        self.timestamp.append_value(e.timestamp);
        self.user.append_option(e.user);
        self.span_ms.append_value(e.span_ms);
        self.method.append_value(e.method.as_str());
        self.encoding.append_value(e.encoding.as_str());
        self.status_code.append_value(e.status_code);
        self.uri.append_value(&e.uri);
        self.client_ip.append_value(e.client_ip);
        self.server_ip.append_value(e.server_ip);
        self.sent_bytes.append_option(e.sent_bytes);
        self.query_params.append_option(e.query_params.as_deref());
        self.headers.append_option(e.headers.as_deref());
        self.len += 1;
        self.len == BATCH_ROWS
    }

    /// The rows so far as a RecordBatch; the builders start over empty.
    fn finish(&mut self) -> R<RecordBatch> {
        let columns: Vec<ArrayRef> = vec![
            Arc::new(self.timestamp.finish()),
            Arc::new(self.user.finish()),
            Arc::new(self.span_ms.finish()),
            Arc::new(self.method.finish()),
            Arc::new(self.encoding.finish()),
            Arc::new(self.status_code.finish()),
            Arc::new(self.uri.finish()),
            Arc::new(self.client_ip.finish()),
            Arc::new(self.server_ip.finish()),
            Arc::new(self.sent_bytes.finish()),
            Arc::new(self.query_params.finish()),
            Arc::new(self.headers.finish()),
        ];
        self.len = 0;
        Ok(RecordBatch::try_new(self.schema.clone(), columns)?)
    }
}
