#[cfg(not(target_os = "emscripten"))]
use memmap2::Mmap;
use time_tz::{OffsetResult, PrimitiveDateTimeExt, TimeZone, Tz, timezones};

use crate::{
    handlers::types::IngestEvent,
    parser::{
        Context,
        access::AccessLogParser,
        fragmentationratio::FragmentationRatioParser,
        healthmeter::{self, HealthMeterParser},
        runningquery::{self, RunningQueryParser},
    },
    store::healthmeter::get_all_server_time,
};
#[cfg(all(unix, not(target_os = "emscripten")))]
use memmap2::Advice;
#[cfg(not(target_os = "emscripten"))]
use rayon::{iter::ParallelIterator, slice::ParallelSlice};
use std::{
    fs,
    num::NonZeroUsize,
    ops::Deref,
    path::{Path, PathBuf},
    sync::mpsc::Sender,
};
use time::{Date, PlainDateTime, Time, UtcDateTime, format_description::BorrowedFormatItem};
use tracing::{error, info, warn};

use crate::{
    parser::{
        connectiondump::ConnectionDumpParser, cpumemstats::CPUMemStatsParser,
        cpumonitoring::CPUMonitoringParser, stuckquery::StuckQueryParser,
        stuckthread::StuckthreadParser, threaddump::ThreadDumpParser,
    },
    store::{self, Store, tables::Tables},
    types::{LogFiles, LogKind, ParseInt, Selection, TimestampError},
};

pub type Result<T> = std::result::Result<T, crate::error::Error>;

/// A whole file's bytes, read-only. Natively a memory map; on wasm, which has
/// no mmap (Emscripten's files live in memory anyway), the file read into a
/// buffer. Either way it derefs to `[u8]`, so parsers never see which.
pub struct FileBytes(FileBacking);

enum FileBacking {
    #[cfg(not(target_os = "emscripten"))]
    Mapped(Mmap),
    #[cfg_attr(not(target_os = "emscripten"), allow(dead_code))]
    Owned(Vec<u8>),
}

impl Deref for FileBytes {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match &self.0 {
            #[cfg(not(target_os = "emscripten"))]
            FileBacking::Mapped(map) => map,
            FileBacking::Owned(bytes) => bytes,
        }
    }
}

/// The file at `path` as bytes: mapped natively, read into memory on wasm.
pub fn map_file<P>(path: P) -> std::io::Result<FileBytes>
where
    P: AsRef<Path>,
{
    #[cfg(not(target_os = "emscripten"))]
    {
        let handle = std::fs::File::open(path)?;
        let map = unsafe { memmap2::Mmap::map(&handle)? };

        #[cfg(unix)]
        map.advise(Advice::Sequential)?;

        Ok(FileBytes(FileBacking::Mapped(map)))
    }

    #[cfg(target_os = "emscripten")]
    {
        Ok(FileBytes(FileBacking::Owned(std::fs::read(path)?)))
    }
}

pub fn unix_timestamp_millis(
    time: &str,
    date: &str,
    time_fmt: &[BorrowedFormatItem],
    date_fmt: &[BorrowedFormatItem],
    timezone: Option<&'static Tz>,
) -> std::result::Result<u64, TimestampError> {
    let parsed_time = Time::parse(time, time_fmt)?;
    let parsed_date = Date::parse(date, date_fmt)?;

    let timestamp = if let Some(timezone) = timezone {
        let timey_wimey =
            match PlainDateTime::new(parsed_date, parsed_time).assume_timezone(timezone) {
                OffsetResult::Some(x) => x,
                OffsetResult::Ambiguous(x, _) => {
                    warn!("Ambiguous Local Time, chose the earliest");
                    x
                }
                OffsetResult::None => {
                    warn!(
                        "{} {} time does not exist in {}",
                        parsed_time,
                        parsed_date,
                        timezone.name()
                    );
                    return Err(TimestampError::InvalidTime);
                }
            };
        timey_wimey
            .checked_to_utc()
            .ok_or(TimestampError::InvalidTime)?
            .unix_timestamp_nanos()
        // timey_wimey.unix_timestamp_nanos()
    } else {
        PlainDateTime::new(parsed_date, parsed_time)
            .assume_utc()
            .unix_timestamp_nanos()
    };
    let timestamp = timestamp / 1_000_000;
    let timestamp = u64::try_from(timestamp)?;
    Ok(timestamp)
}

pub fn utc_unix_timestamp_millis_optional_offset(
    time: &str,
    time_fmt: &[BorrowedFormatItem],
    zone: Option<&'static Tz>,
) -> std::result::Result<u64, TimestampError> {
    let time = PlainDateTime::parse(time, time_fmt)?;
    let timestamp = if let Some(zone) = zone {
        let offset = match time.assume_timezone(zone) {
            OffsetResult::Some(x) => x,
            OffsetResult::Ambiguous(x, _) => {
                warn!("Ambiguous Local Time, chose the earliest");
                x
            }
            OffsetResult::None => {
                warn!("{} time does not exist in {}", time, zone.name());
                return Err(TimestampError::InvalidTime);
            }
        };
        offset
            .checked_to_utc()
            .ok_or(TimestampError::InvalidTime)?
            .unix_timestamp_nanos()
            / 1_000_000
    } else {
        time.assume_utc().unix_timestamp_nanos() / 1_000_000
    };
    Ok(u64::try_from(timestamp)?)
}

pub fn utc_unix_timestamp_millis(
    time: &str,
    time_fmt: &[BorrowedFormatItem],
) -> std::result::Result<u64, TimestampError> {
    let time = UtcDateTime::parse(time, time_fmt)?;
    let timestamp = time.unix_timestamp_nanos() / 1_000_000;
    Ok(u64::try_from(timestamp)?)
}

pub fn parse_comma_separated_u64(value: &str) -> std::result::Result<u64, ParseInt> {
    let mut result = 0u64;
    for c in value.bytes() {
        match c {
            b'0'..=b'9' => {
                result *= 10;
                result += (c - b'0') as u64;
            }
            b',' => continue,
            c => return Err(ParseInt::InvalidDigit(c)),
        };
    }
    Ok(result)
}

/// `path` with symlinks resolved; None drops it. The browser module skips
/// this: its files are WORKERFS mounts (no symlinks), where `realpath` isn't
/// known to work, and a failure here would drop every file without a word.
fn resolve(path: PathBuf) -> Option<PathBuf> {
    #[cfg(not(target_os = "emscripten"))]
    return path.canonicalize().ok();
    #[cfg(target_os = "emscripten")]
    return Some(path);
}

/// Reads the root directory and strips the entry file with the suffix and prefix
/// and sorts them by reverse, as seen in log files like serverout0..49
/// where 49 is the oldest and must be processed first and 0 is the latest
pub fn get_files_reverse_sort<P>(
    root: P,
    prefix: &str,
    suffix: &str,
) -> std::io::Result<Vec<PathBuf>>
where
    P: AsRef<Path>,
{
    let mut entries: Vec<_> = fs::read_dir(root)?
        .flat_map(|e| e.ok())
        .flat_map(|e| {
            if e.file_name().to_string_lossy().starts_with(prefix) {
                Some(e.path())
            } else {
                None
            }
        })
        .flat_map(resolve)
        .collect();
    entries.sort_by_key(|p| {
        p.file_name()
            .and_then(|f| f.to_str())
            .and_then(|f| f.strip_suffix(suffix))
            .and_then(|f| f.strip_prefix(prefix))
            .and_then(|f| f.parse::<u8>().ok())
    });

    entries.reverse();

    Ok(entries)
}

/// The selected kinds' files; a kind left out gets none, so its parse runs on
/// nothing.
pub fn get_files<P>(root: P, selection: &Selection) -> std::io::Result<LogFiles>
where
    P: AsRef<Path>,
{
    let pick = |kind: LogKind, prefix: &str| -> std::io::Result<Vec<PathBuf>> {
        if selection.wants(kind) {
            get_files_reverse_sort(&root, prefix, ".txt")
        } else {
            Ok(Vec::new())
        }
    };
    let cpumonitoring = pick(LogKind::Cpumonitoring, "CPUMonitoring")?;
    let cpumemstats = pick(LogKind::Cpumemstats, "cpumemstats")?;
    let stuckthreads = pick(LogKind::Stuckthreads, "stuckthreads")?;
    let stuckqueries = pick(LogKind::Stuckqueries, "stuckqueries")?;
    let connectiondump = pick(LogKind::Connectiondump, "cd")?;
    let threaddump = pick(LogKind::Threaddump, "threaddump")?;
    let runningqueries = pick(LogKind::Runningqueries, "runningqueries")?;
    let fragmentation_ratio = pick(LogKind::Fragmentationratio, "FragmentationRatio")?;
    let accesslogs = pick(LogKind::Access, "access_log")?;
    let healthmeter = if selection.healthmeter {
        get_files_reverse_sort(&root, "HealthMeter.html", "")?
    } else {
        Vec::new()
    };
    Ok(LogFiles {
        healthmeter,
        cpumonitoring,
        cpumemstats,
        stuckthreads,
        stuckqueries,
        runningqueries,
        connectiondump,
        threaddump,
        fragmentation_ratio,
        accesslogs,
    })
}

pub fn get_timezone_info(store: Store) -> Result<Option<&'static Tz>> {
    let cnx = store.get()?;
    let possible_tz = get_all_server_time(&cnx)?;
    for tz in possible_tz {
        if let Some(tz) = tz
            && let Some((_, zone)) = tz.rsplit_once(" ")
            && zone.contains("/")
            && let Some(zone) = timezones::get_by_name(zone)
        {
            return Ok(Some(zone));
        }
    }
    Ok(None)
}

/// Parse every selected kind under `root` into `store`. Progress goes to
/// `events`; `threads` caps the native workers and is ignored in the browser
/// module, which has no threads and parses one kind after another.
pub fn parse_and_persist<P>(
    root: P,
    store: Store,
    events: Option<Sender<IngestEvent>>,
    zone: Option<&'static Tz>,
    selection: &Selection,
    threads: Option<NonZeroUsize>,
) -> Result<()>
where
    P: AsRef<Path>,
{
    let LogFiles {
        threaddump,
        cpumonitoring,
        cpumemstats,
        stuckthreads,
        stuckqueries,
        runningqueries,
        connectiondump,
        healthmeter,
        fragmentation_ratio,
        accesslogs,
    } = get_files(root, selection)?;

    // HealthMeter first: it carries the bundle's zone, which every other
    // kind's timestamps need
    let mut ctx = Context { zone: None, events };
    warn_on_error(parse_healthmeter_and_persist(
        &healthmeter,
        store.clone(),
        &ctx,
    ));
    ctx.zone = if zone.is_none() {
        get_timezone_info(store.clone())?
    } else {
        zone
    };

    #[cfg(target_os = "emscripten")]
    {
        let _ = threads;
        warn_on_error(parse_cpumemstats_and_persist(
            &cpumemstats,
            store.clone(),
            ctx.clone(),
        ));
        warn_on_error(parse_cpumonitoring_and_persist(
            &cpumonitoring,
            store.clone(),
            ctx.clone(),
        ));
        warn_on_error(parse_stuckthreads_and_persist(
            &stuckthreads,
            store.clone(),
            ctx.clone(),
        ));
        warn_on_error(parse_threaddump_and_persist(
            &threaddump,
            store.clone(),
            ctx.clone(),
        ));
        warn_on_error(parse_stuckqueries_and_persist(
            &stuckqueries,
            store.clone(),
            ctx.clone(),
        ));
        warn_on_error(parse_runningqueries_and_persist(
            &runningqueries,
            store.clone(),
            ctx.clone(),
        ));
        warn_on_error(parse_connectiondump_and_persist(
            &connectiondump,
            store.clone(),
            ctx.clone(),
        ));
        warn_on_error(parse_fragmentation_ratio_and_persist(
            &fragmentation_ratio,
            store.clone(),
            ctx.clone(),
        ));
        warn_on_error(parse_accesslogs_and_persist(
            &accesslogs,
            store.clone(),
            ctx.clone(),
        ));
    }

    // Every kind, and every chunk of the chunked kinds, runs on these workers,
    // so at most `threads` files are being parsed and appended at once.
    // num_threads(0) is rayon's default: RAYON_NUM_THREADS, else one per core.
    #[cfg(not(target_os = "emscripten"))]
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads.map_or(0, NonZeroUsize::get))
        .thread_name(|i| format!("sps-parse-{i}"))
        .build()?;

    #[cfg(not(target_os = "emscripten"))]
    pool.scope(|s| {
        s.spawn(|_| {
            warn_on_error(parse_cpumemstats_and_persist(
                &cpumemstats,
                store.clone(),
                ctx.clone(),
            ))
        });

        s.spawn(|_| {
            warn_on_error(parse_cpumonitoring_and_persist(
                &cpumonitoring,
                store.clone(),
                ctx.clone(),
            ))
        });

        s.spawn(|_| {
            persist_in_parallel(&stuckthreads, |chunk| {
                parse_stuckthreads_and_persist(chunk, store.clone(), ctx.clone())
            })
        });

        s.spawn(|_| {
            persist_in_parallel(&threaddump, |chunk| {
                parse_threaddump_and_persist(chunk, store.clone(), ctx.clone())
            })
        });

        s.spawn(|_| {
            warn_on_error(parse_stuckqueries_and_persist(
                &stuckqueries,
                store.clone(),
                ctx.clone(),
            ))
        });

        s.spawn(|_| {
            warn_on_error(parse_runningqueries_and_persist(
                &runningqueries,
                store.clone(),
                ctx.clone(),
            ))
        });

        s.spawn(|_| {
            persist_in_parallel(&connectiondump, |chunk| {
                parse_connectiondump_and_persist(chunk, store.clone(), ctx.clone())
            })
        });

        s.spawn(|_| {
            warn_on_error(parse_fragmentation_ratio_and_persist(
                &fragmentation_ratio,
                store.clone(),
                ctx.clone(),
            ))
        });

        s.spawn(|_| {
            persist_in_parallel(&accesslogs, |chunk| {
                parse_accesslogs_and_persist(chunk, store.clone(), ctx.clone())
            })
        });

        // TODO:
        // let _query_monitoring
        // let _pgsql_log
    });

    if let Err(e) = store.checkpoint() {
        error!("Error during checkpointing database WAL: {e}");
    }

    Ok(())
}

fn warn_on_error(result: Result<()>) {
    if let Err(e) = result {
        warn!("Error during parsing/persisting: {e}");
    }
}

/// Runs `persist` over `files` on the current rayon pool (the one built in
/// `parse_and_persist`): at most one chunk per worker, every chunk at least
/// one file. Each chunk takes one pooled connection while it runs. Errors are
/// logged, as for the kinds that run as a single task.
#[cfg(not(target_os = "emscripten"))]
fn persist_in_parallel<F>(files: &[PathBuf], persist: F)
where
    F: Fn(&[PathBuf]) -> Result<()> + Sync,
{
    if files.is_empty() {
        return;
    }
    let chunk_size = files.len().div_ceil(rayon::current_num_threads());
    files
        .par_chunks(chunk_size)
        .for_each(|chunk| warn_on_error(persist(chunk)));
}

fn parse_fragmentation_ratio_and_persist(
    entries: &[PathBuf],
    store: Store,
    ctx: Context,
) -> Result<()> {
    let entries = entries
        .iter()
        .flat_map(|e| -> Result<(FileBytes, &Path)> { Ok((map_file(e)?, e)) });
    let cnx = store.get()?;
    let mut appender = store::appender(&cnx, Tables::FragmentationRatio)?;
    for (mmap, entry) in entries {
        info!("Parsing and Persisting: {:?}", entry.display());
        let result = FragmentationRatioParser::from_bytes_with_context(mmap.deref(), ctx.clone());
        if let Ok(parser) = result {
            let _ = ctx.emit(IngestEvent::File {
                kind: "FragmentationRatio",
                file: entry.to_path_buf(),
            });
            store::append_fragmentation_ratio(
                &mut appender,
                parser.into_iter().flat_map(|item| {
                    if let Err(e) = item {
                        let _ = ctx.emit(IngestEvent::Error {
                            file: Some(entry.to_path_buf()),
                            message: e.to_string(),
                        });
                        warn!("Error during parsing {:?} due to {}", entry.display(), e);
                        None
                    } else {
                        item.ok()
                    }
                }),
            )?;
        } else {
            let err = result.unwrap_err();
            let _ = ctx.emit(IngestEvent::Error {
                file: Some(entry.to_path_buf()),
                message: err.to_string(),
            });
            warn!(
                "Cannot convert bytes of {:?} to UTF8 due to {:?}",
                entry.display(),
                err
            );
            continue;
        }
    }
    store::flush(&mut appender)?;
    Ok(())
}

fn parse_stuckqueries_and_persist(entries: &[PathBuf], store: Store, ctx: Context) -> Result<()> {
    let entries = entries
        .iter()
        .flat_map(|e| -> Result<(FileBytes, &Path)> { Ok((map_file(e)?, e)) });

    let cnx = store.get()?;
    let mut appenders = store::StuckQueryAppenders::open(&cnx)?;
    for (mmap, entry) in entries {
        info!("Parsing and Persisting: {:?}", entry.display());
        let result = StuckQueryParser::from_bytes_with_context(mmap.deref(), ctx.clone());
        if let Ok(parser) = result {
            let _ = ctx.emit(IngestEvent::File {
                kind: "stuckqueries",
                file: entry.to_path_buf(),
            });
            store::append_stuckqueries(
                &mut appenders,
                parser.into_iter().flat_map(|item| {
                    if let Err(e) = item {
                        let _ = ctx.emit(IngestEvent::Error {
                            file: Some(entry.to_path_buf()),
                            message: e.to_string(),
                        });
                        warn!("Error during parsing {:?} due to {}", entry.display(), e);
                        None
                    } else {
                        item.ok()
                    }
                }),
            )?;
        } else {
            let err = result.unwrap_err();
            let _ = ctx.emit(IngestEvent::Error {
                file: Some(entry.to_path_buf()),
                message: err.to_string(),
            });
            warn!(
                "Cannot convert bytes of {:?} to UTF8 due to {:?}",
                entry.display(),
                err
            );
            continue;
        }
    }
    appenders.flush()?;
    Ok(())
}

pub fn parse_runningqueries_and_persist(
    entries: &[PathBuf],
    store: Store,
    ctx: Context,
) -> Result<()> {
    let entries = entries
        .iter()
        .flat_map(|e| -> Result<(FileBytes, &Path)> { Ok((map_file(e)?, e)) });

    let cnx = store.get()?;
    let mut appenders = store::RunningQueryAppenders::open(&cnx)?;
    for (mmap, entry) in entries {
        info!("Parsing and Persisting: {:?}", entry.display());
        let result = RunningQueryParser::from_bytes_with_context(mmap.deref(), ctx.clone());
        if let Ok(parser) = result {
            let _ = ctx.emit(IngestEvent::File {
                kind: "runningqueries",
                file: entry.to_path_buf(),
            });
            store::append_runningqueries(
                &mut appenders,
                parser.into_iter().flat_map(|item| {
                    if let Err(e) = item {
                        if let runningquery::error::Error::TableNotFound = e {
                            return None;
                        }
                        let _ = ctx.emit(IngestEvent::Error {
                            file: Some(entry.to_path_buf()),
                            message: e.to_string(),
                        });
                        warn!("Error during parsing {:?} due to {}", entry.display(), e);
                        None
                    } else {
                        item.ok()
                    }
                }),
            )?;
        } else {
            let err = result.unwrap_err();
            let _ = ctx.emit(IngestEvent::Error {
                file: Some(entry.to_path_buf()),
                message: err.to_string(),
            });
            warn!(
                "Cannot convert bytes of {:?} to UTF8 due to {:?}",
                entry.display(),
                err
            );
            continue;
        }
    }
    appenders.flush()?;
    Ok(())
}

pub fn parse_cpumonitoring_and_persist(
    entries: &[PathBuf],
    store: Store,
    ctx: Context,
) -> Result<()>
where
{
    let entries = entries
        .iter()
        .flat_map(|e| -> Result<(FileBytes, &Path)> { Ok((map_file(e)?, e)) });

    let cnx = store.get()?;
    let mut appenders = store::CPUMonitoringAppenders::open(&cnx)?;
    for (mmap, entry) in entries {
        info!("Parsing and Persisting: {:?}", entry.display());
        let result = CPUMonitoringParser::from_bytes_with_context(mmap.deref(), ctx.clone());
        if let Ok(parser) = result {
            let _ = ctx.emit(IngestEvent::File {
                kind: "CPUMonitoring",
                file: entry.to_path_buf(),
            });
            store::append_cpumonitoring(
                &mut appenders,
                parser.into_iter().flat_map(|item| {
                    if let Err(e) = item {
                        let _ = ctx.emit(IngestEvent::Error {
                            file: Some(entry.to_path_buf()),
                            message: e.to_string(),
                        });
                        warn!("Error during parsing {:?} due to {}", entry.display(), e);
                        None
                    } else {
                        item.ok()
                    }
                }),
            )?;
        } else {
            let err = result.unwrap_err();
            let _ = ctx.emit(IngestEvent::Error {
                file: Some(entry.to_path_buf()),
                message: err.to_string(),
            });
            warn!(
                "Cannot convert bytes of {:?} to UTF8 due to {:?}",
                entry.display(),
                err
            );
            continue;
        }
    }
    appenders.flush()?;
    Ok(())
}

pub fn parse_cpumemstats_and_persist(
    entries: &[PathBuf],
    store: Store,
    ctx: Context,
) -> Result<()> {
    let entries = entries
        .iter()
        .flat_map(|e| -> Result<(FileBytes, &Path)> { Ok((map_file(e)?, e)) });

    let cnx = store.get()?;
    let mut appenders = store::CPUMemStatsAppenders::open(&cnx)?;
    for (mmap, entry) in entries {
        info!("Parsing and Persisting: {:?}", entry.display());
        let parser = CPUMemStatsParser::from_bytes_with_context(mmap.deref(), ctx.clone());
        if let Ok(parser) = parser {
            let _ = ctx.emit(IngestEvent::File {
                kind: "cpumemstats",
                file: entry.to_path_buf(),
            });
            store::append_cpumemstats(
                &mut appenders,
                parser.into_iter().flat_map(|item| {
                    if let Err(e) = item {
                        let _ = ctx.emit(IngestEvent::Error {
                            file: Some(entry.to_path_buf()),
                            message: e.to_string(),
                        });
                        warn!("Error during parsing {:?} due to {}", entry.display(), e);
                        None
                    } else {
                        item.ok()
                    }
                }),
            )?;
        } else {
            let err = parser.unwrap_err();
            let _ = ctx.emit(IngestEvent::Error {
                file: Some(entry.to_path_buf()),
                message: err.to_string(),
            });
            warn!(
                "Cannot convert bytes of {:?} to UTF8 due to {:?}",
                entry.display(),
                err.to_string()
            );
            continue;
        }
    }
    appenders.flush()?;
    Ok(())
}

pub fn parse_stuckthreads_and_persist(
    entries: &[PathBuf],
    store: Store,
    ctx: Context,
) -> Result<()> {
    let entries = entries
        .iter()
        .flat_map(|e| -> Result<(FileBytes, &Path)> { Ok((map_file(e)?, e)) });

    let cnx = store.get()?;
    let mut appenders = store::StuckthreadAppenders::open(&cnx)?;
    for (mmap, entry) in entries {
        info!("Parsing and persisting: {:?}", entry.display());
        let parser = StuckthreadParser::from_bytes_with_context(mmap.deref(), ctx.clone());
        if let Ok(parser) = parser {
            let _ = ctx.emit(IngestEvent::File {
                kind: "stuckthreads",
                file: entry.to_path_buf(),
            });
            store::append_stuckthread(
                &mut appenders,
                parser.into_iter().flat_map(|item| {
                    if let Err(e) = item {
                        let _ = ctx.emit(IngestEvent::Error {
                            file: Some(entry.to_path_buf()),
                            message: e.to_string(),
                        });
                        warn!("Error during parsing {:?} due to {}", entry.display(), e);
                        None
                    } else {
                        item.ok()
                    }
                }),
            )?;
        } else {
            let err = parser.unwrap_err();
            let _ = ctx.emit(IngestEvent::Error {
                file: Some(entry.to_path_buf()),
                message: err.to_string(),
            });
            warn!(
                "Cannot convert bytes of {:?} to UTF8 due to {:?}",
                entry.display(),
                err
            );
            continue;
        }
    }
    appenders.flush()?;
    Ok(())
}

fn parse_connectiondump_and_persist(entries: &[PathBuf], store: Store, ctx: Context) -> Result<()> {
    let entries = entries
        .iter()
        .flat_map(|e| -> Result<(FileBytes, &Path)> { Ok((map_file(e)?, e)) });
    let cnx = store.get()?;
    let mut appenders = store::ConnectionDumpAppenders::open(&cnx)?;
    for (mmap, entry) in entries {
        info!("Parsing and persisting: {:?}", entry.display());
        let parser = ConnectionDumpParser::from_bytes_with_context(mmap.deref(), ctx.clone());

        if let Ok(parser) = parser {
            let _ = ctx.emit(IngestEvent::File {
                kind: "connectiondump",
                file: entry.to_path_buf(),
            });
            store::append_connectiondump(
                &mut appenders,
                parser.into_iter().flat_map(|item| {
                    if let Err(e) = item {
                        if let crate::parser::connectiondump::error::Error::UnrecognizedConnectionDumpEntry(_) = e {
                        } else {
                            let _ = ctx.emit(IngestEvent::Error { file: Some(entry.to_path_buf()), message: e.to_string() });
                            warn!(
                                "Error during parsing {:?} due to {}",
                                entry.display(),
                                e
                            )
                        }
                        None
                    } else {
                        item.ok()
                    }
                }),
            )?;
        } else {
            let err = parser.unwrap_err();
            let _ = ctx.emit(IngestEvent::Error {
                file: Some(entry.to_path_buf()),
                message: err.to_string(),
            });
            warn!(
                "Cannot convert bytes of {:?} to UTF8 due to {:?}",
                entry.display(),
                err
            );
            continue;
        }
    }
    appenders.flush()?;
    Ok(())
}

pub fn parse_threaddump_and_persist(entries: &[PathBuf], store: Store, ctx: Context) -> Result<()> {
    let entries = entries
        .iter()
        .flat_map(|e| -> Result<(FileBytes, &Path)> { Ok((map_file(e)?, e)) });
    let cnx = store.get()?;
    let mut appenders = store::ThreaddumpAppenders::open(&cnx)?;

    for (mmap, entry) in entries {
        info!("Parsing and persisting: {:?}", entry.display());
        let parser = ThreadDumpParser::from_bytes_with_context(mmap.deref(), ctx.clone());
        if let Ok(parser) = parser {
            let _ = ctx.emit(IngestEvent::File {
                kind: "threaddump",
                file: entry.to_path_buf(),
            });
            store::append_threaddump(
                &mut appenders,
                parser.into_iter().flat_map(|item| {
                    if let Err(e) = item {
                        let _ = ctx.emit(IngestEvent::Error {
                            file: Some(entry.to_path_buf()),
                            message: e.to_string(),
                        });
                        warn!("Error during parsing {:?} due to {}", entry.display(), e);
                        None
                    } else {
                        item.ok()
                    }
                }),
            )?;
        } else {
            let err = parser.unwrap_err();
            let _ = ctx.emit(IngestEvent::Error {
                file: Some(entry.to_path_buf()),
                message: err.to_string(),
            });
            warn!(
                "Cannot convert bytes of {:?} to UTF8 due to {:?}",
                entry.display(),
                err
            );
            continue;
        }
    }
    appenders.flush()?;
    Ok(())
}

pub fn parse_accesslogs_and_persist(entries: &[PathBuf], store: Store, ctx: Context) -> Result<()> {
    let entries = entries
        .iter()
        .flat_map(|e| -> Result<(FileBytes, &Path)> { Ok((map_file(e)?, e)) });
    let cnx = store.get()?;
    let mut appender = store::appender(&cnx, Tables::AccessLogs)?;
    for (mmap, entry) in entries {
        info!("Parsing and persisting {:?}", entry.display());
        let parser = AccessLogParser::from_bytes_with_context(mmap.deref(), ctx.clone());
        if let Ok(parser) = parser {
            let _ = ctx.emit(IngestEvent::File {
                kind: "accesslogs",
                file: entry.to_path_buf(),
            });

            store::append_accesslogs(
                &mut appender,
                parser.into_iter().flat_map(|item| {
                    if let Err(e) = item {
                        let _ = ctx.emit(IngestEvent::Error {
                            file: Some(entry.to_path_buf()),
                            message: e.to_string(),
                        });
                        warn!("Error during parsing {:?} due to {}", entry.display(), e);
                        None
                    } else {
                        item.ok()
                    }
                }),
            )?;
        } else {
            let err = parser.unwrap_err();
            let _ = ctx.emit(IngestEvent::Error {
                file: Some(entry.to_path_buf()),
                message: err.to_string(),
            });
            warn!(
                "Cannot convert bytes of {:?} to UTF8 due to {:?}",
                entry.display(),
                err
            );
            continue;
        }
    }
    store::flush(&mut appender)?;
    Ok(())
}

pub fn parse_healthmeter_and_persist(
    entries: &[PathBuf],
    store: Store,
    ctx: &Context,
) -> Result<()> {
    let entries = entries
        .iter()
        .flat_map(|e| -> Result<(FileBytes, &Path)> { Ok((map_file(e)?, e)) });
    let cnx = store.get()?;
    let mut appender = store::appender(&cnx, Tables::HealthMeter)?;
    for (mmap, entry) in entries {
        info!("Parsing and persisting: {:?}", entry.display());
        let parser = HealthMeterParser::try_from(mmap.deref());
        if let Ok(parser) = parser {
            let _ = ctx.emit(IngestEvent::File {
                kind: "healthmeter",
                file: entry.to_path_buf(),
            });

            store::append_healthmeter(
                &mut appender,
                parser.into_iter().flat_map(|item| {
                    if let Err(e) = item {
                        if let healthmeter::error::Error::InvalidKey = e {
                            return None;
                        }
                        let _ = ctx.emit(IngestEvent::Error {
                            file: Some(entry.to_path_buf()),
                            message: e.to_string(),
                        });
                        warn!("Error during parsing {:?} due to {}", entry.display(), e);
                        None
                    } else {
                        item.ok()
                    }
                }),
            )?;
        } else {
            let err = parser.unwrap_err();
            let _ = ctx.emit(IngestEvent::Error {
                file: Some(entry.to_path_buf()),
                message: err.to_string(),
            });
            warn!(
                "Cannot convert bytes of {:?} to UTF8 due to {:?}",
                entry.display(),
                err
            );
            continue;
        }
    }
    store::flush(&mut appender)?;
    Ok(())
}

#[cfg(test)]
pub mod test {
    use crate::util;
    use std::assert;
    use time::macros::format_description;
    use time_tz;
    #[test]
    fn util_unix_timestamp_millis() {
        let time = "14:30:10.237";
        let date = "11-02-2026";
        let time_fmt = format_description!("[hour]:[minute]:[second].[subsecond]");
        let date_fmt = format_description!("[day]-[month]-[year]");
        let tz = time_tz::timezones::get_by_name("Asia/Calcutta");
        let timestamp = util::unix_timestamp_millis(time, date, time_fmt, date_fmt, tz);
        assert!(
            timestamp.is_ok(),
            "Error during conversion: {}",
            timestamp.unwrap_err()
        );
        let timestamp = timestamp.unwrap();
        assert_eq!(timestamp, 1770800410237);
    }
}
