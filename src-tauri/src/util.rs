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
#[cfg(unix)]
use memmap2::Advice;
use std::{
    fs,
    ops::Deref,
    path::{Path, PathBuf},
};
use tauri::{AppHandle, Emitter};
use time::{Date, PlainDateTime, Time, UtcDateTime, format_description::BorrowedFormatItem};
use tracing::{error, info, warn};

use crate::{
    parser::{
        connectiondump::ConnectionDumpParser, cpumemstats::CPUMemStatsParser,
        cpumonitoring::CPUMonitoringParser, stuckquery::StuckQueryParser,
        stuckthread::StuckthreadParser, threaddump::ThreadDumpParser,
    },
    store::{self, Store},
    types::{LogFiles, LogKind, ParseInt, Selection, TimestampError},
};

pub type Result<T> = std::result::Result<T, crate::error::Error>;

pub fn map_file<P>(path: P) -> std::io::Result<Mmap>
where
    P: AsRef<Path>,
{
    let handle = std::fs::File::open(path)?;
    let map = unsafe { memmap2::Mmap::map(&handle)? };

    #[cfg(unix)]
    map.advise(Advice::Sequential)?;

    Ok(map)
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
        .flat_map(|e| e.canonicalize())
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

pub fn parse_and_persist<P>(
    root: P,
    store: Store,
    app: Option<AppHandle>,
    zone: Option<&'static Tz>,
    selection: &Selection,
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

    let result = parse_healthmeter_and_persist(&healthmeter, store.clone(), app.clone().as_ref());
    if let Err(ref e) = result {
        warn!("Error during parsing/persisting: {e}");
    }

    let zone = if zone.is_none() {
        get_timezone_info(store.clone())?
    } else {
        zone
    };
    let ctx = Context { zone, handle: app };

    std::thread::scope(|s| {
        let _ = s.spawn(|| -> Result<()> {
            let result = parse_cpumemstats_and_persist(&cpumemstats, store.clone(), ctx.clone());
            if let Err(ref e) = result {
                warn!("Error during parsing/persisting: {e}");
            }
            result
        });

        let _ = s.spawn(|| -> Result<()> {
            let result =
                parse_cpumonitoring_and_persist(&cpumonitoring, store.clone(), ctx.clone());
            if let Err(ref e) = result {
                warn!("Error during parsing/persisting: {e}");
            }
            result
        });

        let len = stuckthreads.len();
        if len <= 2 {
            s.spawn(|| -> Result<()> {
                let result =
                    parse_stuckthreads_and_persist(&stuckthreads, store.clone(), ctx.clone());
                if let Err(ref e) = result {
                    warn!("Error during parsing/persisting: {e}");
                }
                result
            });
        } else {
            for chunk in stuckthreads.chunks(len) {
                s.spawn(|| -> Result<()> {
                    let result = parse_stuckthreads_and_persist(chunk, store.clone(), ctx.clone());
                    if let Err(ref e) = result {
                        warn!("Error during parsing/persisting: {e}");
                    }
                    result
                });
            }
        }

        let len = threaddump.len();
        if len <= 2 {
            s.spawn(|| -> Result<()> {
                let result = parse_threaddump_and_persist(&threaddump, store.clone(), ctx.clone());
                if let Err(ref e) = result {
                    warn!("Error during parsing/persisting: {e}");
                }
                result
            });
        } else {
            for chunk in threaddump.chunks(len / 2) {
                s.spawn(|| -> Result<()> {
                    let result = parse_threaddump_and_persist(chunk, store.clone(), ctx.clone());
                    if let Err(ref e) = result {
                        warn!("Error during parsing/persisting: {e}");
                    }
                    result
                });
            }
        }

        let _ = s.spawn(|| -> Result<()> {
            let result = parse_stuckqueries_and_persist(&stuckqueries, store.clone(), ctx.clone());
            if let Err(ref e) = result {
                warn!("Error during parsing/persisting: {e}");
            }
            result
        });

        let _ = s.spawn(|| -> Result<()> {
            let result =
                parse_runningqueries_and_persist(&runningqueries, store.clone(), ctx.clone());
            if let Err(ref e) = result {
                warn!("Error during parsing/persisting: {e}");
            }
            result
        });

        let len = connectiondump.len();
        if len <= 2 {
            s.spawn(|| -> Result<()> {
                let result =
                    parse_connectiondump_and_persist(&connectiondump, store.clone(), ctx.clone());
                if let Err(ref e) = result {
                    warn!("Error during parsing/persisting: {e}");
                }
                result
            });
        } else {
            for chunk in connectiondump.chunks(len / 2) {
                s.spawn(|| -> Result<()> {
                    let result =
                        parse_connectiondump_and_persist(chunk, store.clone(), ctx.clone());
                    if let Err(ref e) = result {
                        warn!("Error during parsing/persisting: {e}");
                    }
                    result
                });
            }
        }

        s.spawn(|| -> Result<()> {
            let result = parse_fragmentation_ratio_and_persist(
                &fragmentation_ratio,
                store.clone(),
                ctx.clone(),
            );
            if let Err(ref e) = result {
                warn!("Error during parsing/persisting: {e}");
            }
            result
        });

        let len = accesslogs.len();
        if len <= 10 {
            s.spawn(|| -> Result<()> {
                let result = parse_accesslogs_and_persist(&accesslogs, store.clone(), ctx.clone());
                if let Err(ref e) = result {
                    warn!("Error during parsing/persisting: {e}");
                }
                result
            });
        } else {
            for chunk in accesslogs.chunks(len / 16) {
                s.spawn(|| -> Result<()> {
                    let result = parse_accesslogs_and_persist(chunk, store.clone(), ctx.clone());
                    if let Err(ref e) = result {
                        warn!("Error during parsing/persisting: {e}");
                    }
                    result
                });
            }
        }

        // TODO:
        // let _query_monitoring
        // let _pgsql_log
    });

    if let Err(e) = store.checkpoint() {
        error!("Error during checkpointing database WAL: {e}");
    }

    Ok(())
}

fn parse_fragmentation_ratio_and_persist(
    entries: &[PathBuf],
    store: Store,
    ctx: Context,
) -> Result<()> {
    let entries = entries
        .iter()
        .flat_map(|e| -> Result<(Mmap, &Path)> { Ok((map_file(e)?, e)) });
    let cnx = store.get()?;
    for (mmap, entry) in entries {
        info!("Parsing and Persisting: {:?}", entry.display());
        let result = FragmentationRatioParser::from_bytes_with_context(mmap.deref(), ctx.clone());
        if let Ok(parser) = result {
            let _ = ctx.emit(
                "ingest:file",
                IngestEvent::File {
                    kind: "FragmentationRatio",
                    file: entry.to_path_buf(),
                },
            );
            store::append_fragmentation_ratio(
                &cnx,
                parser.into_iter().flat_map(|item| {
                    if let Err(e) = item {
                        let _ = ctx.emit(
                            "ingest:error",
                            IngestEvent::Error {
                                file: Some(entry.to_path_buf()),
                                message: e.to_string(),
                            },
                        );
                        warn!("Error during parsing {:?} due to {}", entry.display(), e);
                        None
                    } else {
                        item.ok()
                    }
                }),
            )?;
        } else {
            let err = result.unwrap_err();
            let _ = ctx.emit(
                "ingest:error",
                IngestEvent::Error {
                    file: Some(entry.to_path_buf()),
                    message: err.to_string(),
                },
            );
            warn!(
                "Cannot convert bytes of {:?} to UTF8 due to {:?}",
                entry.display(),
                err
            );
            continue;
        }
    }
    Ok(())
}

fn parse_stuckqueries_and_persist(entries: &[PathBuf], store: Store, ctx: Context) -> Result<()> {
    let entries = entries
        .iter()
        .flat_map(|e| -> Result<(Mmap, &Path)> { Ok((map_file(e)?, e)) });

    let cnx = store.get()?;
    for (mmap, entry) in entries {
        info!("Parsing and Persisting: {:?}", entry.display());
        let result = StuckQueryParser::from_bytes_with_context(mmap.deref(), ctx.clone());
        if let Ok(parser) = result {
            let _ = ctx.emit(
                "ingest:file",
                IngestEvent::File {
                    kind: "stuckqueries",
                    file: entry.to_path_buf(),
                },
            );
            store::append_stuckqueries(
                &cnx,
                parser.into_iter().flat_map(|item| {
                    if let Err(e) = item {
                        let _ = ctx.emit(
                            "ingest:error",
                            IngestEvent::Error {
                                file: Some(entry.to_path_buf()),
                                message: e.to_string(),
                            },
                        );
                        warn!("Error during parsing {:?} due to {}", entry.display(), e);
                        None
                    } else {
                        item.ok()
                    }
                }),
            )?;
        } else {
            let err = result.unwrap_err();
            let _ = ctx.emit(
                "ingest:error",
                IngestEvent::Error {
                    file: Some(entry.to_path_buf()),
                    message: err.to_string(),
                },
            );
            warn!(
                "Cannot convert bytes of {:?} to UTF8 due to {:?}",
                entry.display(),
                err
            );
            continue;
        }
    }
    Ok(())
}

pub fn parse_runningqueries_and_persist(
    entries: &[PathBuf],
    store: Store,
    ctx: Context,
) -> Result<()> {
    let entries = entries
        .iter()
        .flat_map(|e| -> Result<(Mmap, &Path)> { Ok((map_file(e)?, e)) });

    let cnx = store.get()?;
    for (mmap, entry) in entries {
        info!("Parsing and Persisting: {:?}", entry.display());
        let result = RunningQueryParser::from_bytes_with_context(mmap.deref(), ctx.clone());
        if let Ok(parser) = result {
            let _ = ctx.emit(
                "ingest:file",
                IngestEvent::File {
                    kind: "runningqueries",
                    file: entry.to_path_buf(),
                },
            );
            store::append_runningqueries(
                &cnx,
                parser.into_iter().flat_map(|item| {
                    if let Err(e) = item {
                        if let runningquery::error::Error::TableNotFound = e {
                            return None;
                        }
                        let _ = ctx.emit(
                            "ingest:error",
                            IngestEvent::Error {
                                file: Some(entry.to_path_buf()),
                                message: e.to_string(),
                            },
                        );
                        warn!("Error during parsing {:?} due to {}", entry.display(), e);
                        None
                    } else {
                        item.ok()
                    }
                }),
            )?;
        } else {
            let err = result.unwrap_err();
            let _ = ctx.emit(
                "ingest:error",
                IngestEvent::Error {
                    file: Some(entry.to_path_buf()),
                    message: err.to_string(),
                },
            );
            warn!(
                "Cannot convert bytes of {:?} to UTF8 due to {:?}",
                entry.display(),
                err
            );
            continue;
        }
    }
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
        .flat_map(|e| -> Result<(Mmap, &Path)> { Ok((map_file(e)?, e)) });

    let cnx = store.get()?;
    for (mmap, entry) in entries {
        info!("Parsing and Persisting: {:?}", entry.display());
        let result = CPUMonitoringParser::from_bytes_with_context(mmap.deref(), ctx.clone());
        if let Ok(parser) = result {
            let _ = ctx.emit(
                "ingest:file",
                IngestEvent::File {
                    kind: "CPUMonitoring",
                    file: entry.to_path_buf(),
                },
            );
            store::append_cpumonitoring(
                &cnx,
                parser.into_iter().flat_map(|item| {
                    if let Err(e) = item {
                        let _ = ctx.emit(
                            "ingest:error",
                            IngestEvent::Error {
                                file: Some(entry.to_path_buf()),
                                message: e.to_string(),
                            },
                        );
                        warn!("Error during parsing {:?} due to {}", entry.display(), e);
                        None
                    } else {
                        item.ok()
                    }
                }),
            )?;
        } else {
            let err = result.unwrap_err();
            let _ = ctx.emit(
                "ingest:error",
                IngestEvent::Error {
                    file: Some(entry.to_path_buf()),
                    message: err.to_string(),
                },
            );
            warn!(
                "Cannot convert bytes of {:?} to UTF8 due to {:?}",
                entry.display(),
                err
            );
            continue;
        }
    }
    Ok(())
}

pub fn parse_cpumemstats_and_persist(
    entries: &[PathBuf],
    store: Store,
    ctx: Context,
) -> Result<()> {
    let entries = entries
        .iter()
        .flat_map(|e| -> Result<(Mmap, &Path)> { Ok((map_file(e)?, e)) });

    let cnx = store.get()?;
    for (mmap, entry) in entries {
        info!("Parsing and Persisting: {:?}", entry.display());
        let parser = CPUMemStatsParser::from_bytes_with_context(mmap.deref(), ctx.clone());
        if let Ok(parser) = parser {
            let _ = ctx.emit(
                "ingest:file",
                IngestEvent::File {
                    kind: "cpumemstats",
                    file: entry.to_path_buf(),
                },
            );
            store::append_cpumemstats(
                &cnx,
                parser.into_iter().flat_map(|item| {
                    if let Err(e) = item {
                        let _ = ctx.emit(
                            "ingest:error",
                            IngestEvent::Error {
                                file: Some(entry.to_path_buf()),
                                message: e.to_string(),
                            },
                        );
                        warn!("Error during parsing {:?} due to {}", entry.display(), e);
                        None
                    } else {
                        item.ok()
                    }
                }),
            )?;
        } else {
            let err = parser.unwrap_err();
            let _ = ctx.emit(
                "ingest:error",
                IngestEvent::Error {
                    file: Some(entry.to_path_buf()),
                    message: err.to_string(),
                },
            );
            warn!(
                "Cannot convert bytes of {:?} to UTF8 due to {:?}",
                entry.display(),
                err.to_string()
            );
            continue;
        }
    }
    Ok(())
}

pub fn parse_stuckthreads_and_persist(
    entries: &[PathBuf],
    store: Store,
    ctx: Context,
) -> Result<()> {
    let entries = entries
        .iter()
        .flat_map(|e| -> Result<(Mmap, &Path)> { Ok((map_file(e)?, e)) });

    let cnx = store.get()?;
    for (mmap, entry) in entries {
        info!("Parsing and persisting: {:?}", entry.display());
        let parser = StuckthreadParser::from_bytes_with_context(mmap.deref(), ctx.clone());
        if let Ok(parser) = parser {
            let _ = ctx.emit(
                "ingest:file",
                IngestEvent::File {
                    kind: "stuckthreads",
                    file: entry.to_path_buf(),
                },
            );
            store::append_stuckthread(
                &cnx,
                parser.into_iter().flat_map(|item| {
                    if let Err(e) = item {
                        let _ = ctx.emit(
                            "ingest:error",
                            IngestEvent::Error {
                                file: Some(entry.to_path_buf()),
                                message: e.to_string(),
                            },
                        );
                        warn!("Error during parsing {:?} due to {}", entry.display(), e);
                        None
                    } else {
                        item.ok()
                    }
                }),
            )?;
        } else {
            let err = parser.unwrap_err();
            let _ = ctx.emit(
                "ingest:error",
                IngestEvent::Error {
                    file: Some(entry.to_path_buf()),
                    message: err.to_string(),
                },
            );
            warn!(
                "Cannot convert bytes of {:?} to UTF8 due to {:?}",
                entry.display(),
                err
            );
            continue;
        }
    }
    Ok(())
}

fn parse_connectiondump_and_persist(entries: &[PathBuf], store: Store, ctx: Context) -> Result<()> {
    let entries = entries
        .iter()
        .flat_map(|e| -> Result<(Mmap, &Path)> { Ok((map_file(e)?, e)) });
    let cnx = store.get()?;
    for (mmap, entry) in entries {
        info!("Parsing and persisting: {:?}", entry.display());
        let parser = ConnectionDumpParser::from_bytes_with_context(mmap.deref(), ctx.clone());

        if let Ok(parser) = parser {
            let _ = ctx.emit(
                "ingest:file",
                IngestEvent::File {
                    kind: "connectiondump",
                    file: entry.to_path_buf(),
                },
            );
            store::append_connectiondump(
                &cnx,
                parser.into_iter().flat_map(|item| {
                    if let Err(e) = item {
                        if let crate::parser::connectiondump::error::Error::UnrecognizedConnectionDumpEntry(_) = e {
                        } else {
                            let _ = ctx.emit("ingest:error", IngestEvent::Error { file: Some(entry.to_path_buf()), message: e.to_string() });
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
            let _ = ctx.emit(
                "ingest:error",
                IngestEvent::Error {
                    file: Some(entry.to_path_buf()),
                    message: err.to_string(),
                },
            );
            warn!(
                "Cannot convert bytes of {:?} to UTF8 due to {:?}",
                entry.display(),
                err
            );
            continue;
        }
    }
    Ok(())
}

pub fn parse_threaddump_and_persist(entries: &[PathBuf], store: Store, ctx: Context) -> Result<()> {
    let entries = entries
        .iter()
        .flat_map(|e| -> Result<(Mmap, &Path)> { Ok((map_file(e)?, e)) });
    let cnx = store.get()?;

    for (mmap, entry) in entries {
        info!("Parsing and persisting: {:?}", entry.display());
        let parser = ThreadDumpParser::from_bytes_with_context(mmap.deref(), ctx.clone());
        if let Ok(parser) = parser {
            let _ = ctx.emit(
                "ingest:file",
                IngestEvent::File {
                    kind: "threaddump",
                    file: entry.to_path_buf(),
                },
            );
            store::append_threaddump(
                &cnx,
                parser.into_iter().flat_map(|item| {
                    if let Err(e) = item {
                        let _ = ctx.emit(
                            "ingest:error",
                            IngestEvent::Error {
                                file: Some(entry.to_path_buf()),
                                message: e.to_string(),
                            },
                        );
                        warn!("Error during parsing {:?} due to {}", entry.display(), e);
                        None
                    } else {
                        item.ok()
                    }
                }),
            )?;
        } else {
            let err = parser.unwrap_err();
            let _ = ctx.emit(
                "ingest:error",
                IngestEvent::Error {
                    file: Some(entry.to_path_buf()),
                    message: err.to_string(),
                },
            );
            warn!(
                "Cannot convert bytes of {:?} to UTF8 due to {:?}",
                entry.display(),
                err
            );
            continue;
        }
    }
    Ok(())
}

pub fn parse_accesslogs_and_persist(entries: &[PathBuf], store: Store, ctx: Context) -> Result<()> {
    let entries = entries
        .iter()
        .flat_map(|e| -> Result<(Mmap, &Path)> { Ok((map_file(e)?, e)) });
    let cnx = store.get()?;
    for (mmap, entry) in entries {
        info!("Parsing and persisting {:?}", entry.display());
        let parser = AccessLogParser::from_bytes_with_context(mmap.deref(), ctx.clone());
        if let Ok(parser) = parser {
            let _ = ctx.emit(
                "ingest:file",
                IngestEvent::File {
                    kind: "accesslogs",
                    file: entry.to_path_buf(),
                },
            );

            store::append_accesslogs(
                &cnx,
                parser.into_iter().flat_map(|item| {
                    if let Err(e) = item {
                        let _ = ctx.emit(
                            "ingest:error",
                            IngestEvent::Error {
                                file: Some(entry.to_path_buf()),
                                message: e.to_string(),
                            },
                        );
                        warn!("Error during parsing {:?} due to {}", entry.display(), e);
                        None
                    } else {
                        item.ok()
                    }
                }),
            )?;
        } else {
            let err = parser.unwrap_err();
            let _ = ctx.emit(
                "ingest:error",
                IngestEvent::Error {
                    file: Some(entry.to_path_buf()),
                    message: err.to_string(),
                },
            );
            warn!(
                "Cannot convert bytes of {:?} to UTF8 due to {:?}",
                entry.display(),
                err
            );
            continue;
        }
    }
    Ok(())
}

pub fn parse_healthmeter_and_persist(
    entries: &[PathBuf],
    store: Store,
    app: Option<&AppHandle>,
) -> Result<()> {
    let entries = entries
        .iter()
        .flat_map(|e| -> Result<(Mmap, &Path)> { Ok((map_file(e)?, e)) });
    let cnx = store.get()?;
    for (mmap, entry) in entries {
        info!("Parsing and persisting: {:?}", entry.display());
        let parser = HealthMeterParser::try_from(mmap.deref());
        if let Ok(parser) = parser {
            if let Some(a) = app {
                a.emit(
                    "ingest:file",
                    IngestEvent::File {
                        kind: "healthmeter",
                        file: entry.to_path_buf(),
                    },
                )
                .unwrap()
            }

            store::append_healthmeter(
                &cnx,
                parser.into_iter().flat_map(|item| {
                    if let Err(e) = item {
                        if let healthmeter::error::Error::InvalidKey = e {
                            return None;
                        } else if let Some(a) = app {
                            a.emit(
                                "ingest:error",
                                IngestEvent::Error {
                                    file: Some(entry.to_path_buf()),
                                    message: e.to_string(),
                                },
                            )
                            .unwrap()
                        }
                        warn!("Error during parsing {:?} due to {}", entry.display(), e);
                        None
                    } else {
                        item.ok()
                    }
                }),
            )?;
        } else {
            let err = parser.unwrap_err();
            if let Some(a) = app {
                a.emit(
                    "ingest:error",
                    IngestEvent::Error {
                        file: Some(entry.to_path_buf()),
                        message: err.to_string(),
                    },
                )
                .unwrap()
            }
            warn!(
                "Cannot convert bytes of {:?} to UTF8 due to {:?}",
                entry.display(),
                err
            );
            continue;
        }
    }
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
