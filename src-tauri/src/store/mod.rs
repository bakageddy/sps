pub mod connectiondump;
pub mod cpumemstats;
pub mod cpumonitoring;
pub mod error;
pub mod fragmentation_ratio;
// Glowroot needs tokio and HTTP: not in the browser module
#[cfg(not(target_os = "emscripten"))]
pub mod glowroot;
#[cfg(not(target_os = "emscripten"))]
pub mod glowroot_view;
pub mod healthmeter;
pub mod note;
pub mod query;
pub mod sql;
pub mod stuckthread;
pub mod tables;
pub mod threaddump;
pub mod types;

use std::{iter, num::NonZeroU32, path::Path};

#[cfg(not(target_os = "emscripten"))]
use duckdb::DuckdbConnectionManager;
use duckdb::{Appender, Connection, params};
#[cfg(not(target_os = "emscripten"))]
use r2d2::{Pool, PooledConnection};
#[cfg(target_os = "emscripten")]
use std::rc::Rc;

use crate::{
    parser::{
        access::AccessLog,
        connectiondump::{ConnectionDumpEntry, Signal, Stats, TraceDump},
        cpumemstats::StatTable,
        cpumonitoring::CPUMonitoring,
        fragmentationratio::FragmentationRatioTable,
        healthmeter::HCell,
        runningquery::{RunningQuery, RunningQueryTable},
        stuckquery::{StuckQuery, StuckQueryTable},
        stuckthread::Stuckthread,
        threaddump::{
            Element::{self},
            ThreadDump,
        },
    },
    store::{self, tables::Tables},
};

/// What `Store::get` hands out: a pooled connection natively, a clone of the
/// one connection in the browser module. Both deref to `Connection`.
#[cfg(not(target_os = "emscripten"))]
pub type Cnx = PooledConnection<DuckdbConnectionManager>;
#[cfg(target_os = "emscripten")]
pub type Cnx = Connection;

#[cfg(not(target_os = "emscripten"))]
pub struct Store(Pool<DuckdbConnectionManager>);

/// The browser module has no threads, so no r2d2 (its pool starts a reaper
/// thread): one connection, and `get` hands out `try_clone`s of it, which
/// share its database.
#[cfg(target_os = "emscripten")]
pub struct Store(Rc<Connection>);

#[cfg(target_os = "emscripten")]
impl Store {
    pub fn init<P>(path: Option<P>) -> Result<Self, store::error::Error>
    where
        P: AsRef<Path>,
    {
        let cnx = match path {
            Some(path) => Connection::open(path)?,
            None => Connection::open_in_memory()?,
        };
        // no worker threads: the module is built without pthreads
        cnx.execute_batch("SET threads = 1;")?;
        cnx.execute_batch(include_str!("../../schema.sql"))?;
        Ok(Self(Rc::new(cnx)))
    }

    /// `connections` is for the native pool; there is one connection here.
    pub fn init_with_size<P>(
        path: Option<P>,
        _connections: NonZeroU32,
    ) -> Result<Self, store::error::Error>
    where
        P: AsRef<Path>,
    {
        Self::init(path)
    }

    pub fn get(&self) -> Result<Cnx, store::error::Error> {
        Ok(self.0.try_clone()?)
    }
}

impl Store {
    pub fn path(&self) -> Result<Option<String>, store::error::Error> {
        let cnx = self.get()?;
        let path = cnx.path().map(|p| p.to_string_lossy().to_string());
        Ok(path)
    }

    pub fn checkpoint(&self) -> Result<(), store::error::Error> {
        let cnx = self.get()?;
        let query = "CHECKPOINT;";
        cnx.execute_batch(query)?;
        Ok(())
    }

    pub fn persist<P>(&self, path: P) -> Result<(), store::error::Error>
    where
        P: AsRef<Path>,
    {
        let cnx = self.get()?;
        let path = path.as_ref();
        let query = format!(
            r"
                ATTACH '{}' AS target;
                COPY FROM DATABASE memory TO target;
                DETACH target;
            ",
            path.display()
        );
        cnx.execute_batch(&query)?;
        Ok(())
    }
}

#[cfg(not(target_os = "emscripten"))]
impl Store {
    pub fn pool(&self) -> Pool<DuckdbConnectionManager> {
        self.0.clone()
    }
    pub fn init<P>(path: Option<P>) -> Result<Self, store::error::Error>
    where
        P: AsRef<Path>,
    {
        Self::init_with_size(path, NonZeroU32::new(32).unwrap())
    }

    /// `init` with a pool of `connections` instead of 32. `sps parse` sizes it
    /// to its worker threads, one connection per worker.
    pub fn init_with_size<P>(
        path: Option<P>,
        connections: NonZeroU32,
    ) -> Result<Self, store::error::Error>
    where
        P: AsRef<Path>,
    {
        let mgr = if let Some(path) = path {
            DuckdbConnectionManager::file(path)?
        } else {
            DuckdbConnectionManager::memory()?
        };

        let schema = include_str!("../../schema.sql");
        let pool = Pool::builder().max_size(connections.get()).build(mgr)?;
        let cnx = pool.get()?;
        cnx.execute_batch(schema)?;

        Ok(Self(pool))
    }

    pub fn get(&self) -> Result<Cnx, store::error::Error> {
        Ok(self.0.get()?)
    }
}

impl Clone for Store {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

// The append_* functions write to appenders their caller opened, so one
// appender (or one set, for kinds that fill several tables) serves every file
// of a chunk and is flushed once, at the end, with its error reported.

/// An appender to `table` in the main schema.
pub fn appender(cnx: &Connection, table: Tables) -> Result<Appender<'_>, store::error::Error> {
    Ok(cnx.appender_to_db(table.as_str(), "main")?)
}

/// Writes out what `appender` holds. Dropping an appender also flushes, but
/// loses the error.
pub fn flush(appender: &mut Appender<'_>) -> Result<(), store::error::Error> {
    Ok(appender.flush()?)
}

pub struct CPUMonitoringAppenders<'c> {
    cpu: Appender<'c>,
    traces: Appender<'c>,
}

impl<'c> CPUMonitoringAppenders<'c> {
    pub fn open(cnx: &'c Connection) -> Result<Self, store::error::Error> {
        Ok(Self {
            cpu: appender(cnx, Tables::CPUMonitoring)?,
            traces: appender(cnx, Tables::CPUMonitoringStackTraces)?,
        })
    }

    pub fn flush(&mut self) -> Result<(), store::error::Error> {
        flush(&mut self.cpu)?;
        flush(&mut self.traces)
    }
}

pub struct CPUMemStatsAppenders<'c> {
    linux_stat: Appender<'c>,
    windows_cpu: Appender<'c>,
    windows_mem: Appender<'c>,
}

impl<'c> CPUMemStatsAppenders<'c> {
    pub fn open(cnx: &'c Connection) -> Result<Self, store::error::Error> {
        Ok(Self {
            linux_stat: appender(cnx, Tables::LinuxStats)?,
            windows_cpu: appender(cnx, Tables::WindowsCPUStats)?,
            windows_mem: appender(cnx, Tables::WindowsMemoryStats)?,
        })
    }

    pub fn flush(&mut self) -> Result<(), store::error::Error> {
        flush(&mut self.linux_stat)?;
        flush(&mut self.windows_cpu)?;
        flush(&mut self.windows_mem)
    }
}

pub struct StuckthreadAppenders<'c> {
    stuckthread: Appender<'c>,
    traces: Appender<'c>,
}

impl<'c> StuckthreadAppenders<'c> {
    pub fn open(cnx: &'c Connection) -> Result<Self, store::error::Error> {
        Ok(Self {
            stuckthread: appender(cnx, Tables::Stuckthread)?,
            traces: appender(cnx, Tables::StuckthreadTraces)?,
        })
    }

    pub fn flush(&mut self) -> Result<(), store::error::Error> {
        flush(&mut self.stuckthread)?;
        flush(&mut self.traces)
    }
}

pub struct StuckQueryAppenders<'c> {
    pgsql: Appender<'c>,
    mssql: Appender<'c>,
    blocking: Appender<'c>,
}

impl<'c> StuckQueryAppenders<'c> {
    pub fn open(cnx: &'c Connection) -> Result<Self, store::error::Error> {
        Ok(Self {
            pgsql: appender(cnx, Tables::StuckqueryPGSQL)?,
            mssql: appender(cnx, Tables::StuckqueryMSSQL)?,
            blocking: appender(cnx, Tables::StuckqueryBlockingMSSQL)?,
        })
    }

    pub fn flush(&mut self) -> Result<(), store::error::Error> {
        flush(&mut self.pgsql)?;
        flush(&mut self.mssql)?;
        flush(&mut self.blocking)
    }
}

pub struct RunningQueryAppenders<'c> {
    pgsql: Appender<'c>,
    mssql: Appender<'c>,
    blocking: Appender<'c>,
    spwho2: Appender<'c>,
}

impl<'c> RunningQueryAppenders<'c> {
    pub fn open(cnx: &'c Connection) -> Result<Self, store::error::Error> {
        Ok(Self {
            pgsql: appender(cnx, Tables::RunningQueryPGSQL)?,
            mssql: appender(cnx, Tables::RunningQueryMSSQL)?,
            blocking: appender(cnx, Tables::RunningQueryBlockingMSSQL)?,
            spwho2: appender(cnx, Tables::RunningQuerySPWho2)?,
        })
    }

    pub fn flush(&mut self) -> Result<(), store::error::Error> {
        flush(&mut self.pgsql)?;
        flush(&mut self.mssql)?;
        flush(&mut self.blocking)?;
        flush(&mut self.spwho2)
    }
}

pub struct ConnectionDumpAppenders<'c> {
    connectiondump: Appender<'c>,
    traces: Appender<'c>,
}

impl<'c> ConnectionDumpAppenders<'c> {
    pub fn open(cnx: &'c Connection) -> Result<Self, store::error::Error> {
        Ok(Self {
            connectiondump: appender(cnx, Tables::ConnectionDump)?,
            traces: appender(cnx, Tables::ConnectionDumpTraces)?,
        })
    }

    pub fn flush(&mut self) -> Result<(), store::error::Error> {
        flush(&mut self.connectiondump)?;
        flush(&mut self.traces)
    }
}

pub struct ThreaddumpAppenders<'c> {
    threaddump: Appender<'c>,
    threads: Appender<'c>,
    traces: Appender<'c>,
}

impl<'c> ThreaddumpAppenders<'c> {
    pub fn open(cnx: &'c Connection) -> Result<Self, store::error::Error> {
        Ok(Self {
            threaddump: appender(cnx, Tables::Threaddump)?,
            threads: appender(cnx, Tables::ThreaddumpThreads)?,
            traces: appender(cnx, Tables::ThreaddumpTraces)?,
        })
    }

    pub fn flush(&mut self) -> Result<(), store::error::Error> {
        flush(&mut self.threaddump)?;
        flush(&mut self.threads)?;
        flush(&mut self.traces)
    }
}

pub fn append_cpumonitoring<'a>(
    appenders: &mut CPUMonitoringAppenders<'_>,
    iter: impl Iterator<Item = CPUMonitoring<'a>>,
) -> Result<(), store::error::Error> {
    let CPUMonitoringAppenders {
        cpu: cpu_appender,
        traces: trace_appender,
    } = appenders;
    for item in iter {
        cpu_appender.append_row((
            item.tid,
            item.timestamp,
            item.usage,
            item.state.as_str(),
            item.name,
        ))?;

        if let Some(frames) = item.trace {
            for (idx, frame) in iter::zip(0.., frames.0) {
                trace_appender.append_row((
                    item.tid,
                    item.timestamp,
                    idx,
                    frame.method,
                    frame.source,
                ))?;
            }
        }
    }

    Ok(())
}

pub fn append_cpumemstats<'a>(
    appenders: &mut CPUMemStatsAppenders<'_>,
    iter: impl Iterator<Item = StatTable<'a>>,
) -> Result<(), store::error::Error> {
    let CPUMemStatsAppenders {
        linux_stat,
        windows_cpu,
        windows_mem,
    } = appenders;

    for table in iter {
        match table {
            StatTable::WCPU(cputable) => {
                windows_cpu.append_rows(cputable.stats.iter().map(|s| {
                    (
                        cputable.timestamp,
                        cputable.total,
                        &s.path,
                        s.cpu,
                        s.pid,
                        &s.name,
                    )
                }))?;
            }
            StatTable::WMEM(memtable) => {
                windows_mem.append_rows(memtable.stats.iter().map(|s| {
                    (
                        memtable.timestamp,
                        memtable.total,
                        &s.path,
                        s.mem,
                        s.pid,
                        &s.name,
                    )
                }))?;
            }
            StatTable::UNIX(unix) => linux_stat.append_rows(unix.stats.iter().map(|s| {
                (
                    unix.timestamp,
                    unix.cpu,
                    unix.mem,
                    &s.user,
                    &s.name,
                    s.pid,
                    s.cpu,
                    s.mem,
                    &s.path,
                )
            }))?,
        }
    }

    Ok(())
}

pub fn append_stuckthread<'a>(
    appenders: &mut StuckthreadAppenders<'_>,
    iter: impl Iterator<Item = Stuckthread<'a>>,
) -> Result<(), store::error::Error> {
    let StuckthreadAppenders {
        stuckthread: appender,
        traces: traces_appender,
    } = appenders;
    for event in iter {
        let (timestamp, tid, duration, name, request, active) = match event {
            Stuckthread::Begin {
                start,
                tid,
                duration,
                name,
                request,
                trace,
                active,
            } => {
                for (idx, frame) in (0..).zip(trace.0) {
                    traces_appender.append_row((start, tid, idx, frame.method, frame.source))?;
                }
                (start, tid, duration, name, Some(request), active)
            }
            Stuckthread::End {
                end: timestamp,
                tid,
                duration,
                name,
                active,
            } => (timestamp, tid, duration, name, None, active),
        };
        appender.append_row((timestamp, tid, duration, name, request, active))?;
    }
    Ok(())
}

pub fn append_stuckqueries<'a>(
    appenders: &mut StuckQueryAppenders<'_>,
    iter: impl Iterator<Item = StuckQueryTable<'a>>,
) -> Result<(), store::error::Error> {
    let StuckQueryAppenders {
        pgsql: pgsql_appender,
        mssql: mssql_appender,
        blocking: block_appender,
    } = appenders;
    for result in iter {
        for query in result.queries {
            match query {
                StuckQuery::PGSQL(pgsql) => {
                    pgsql_appender.append_row((
                        result.timestamp,
                        pgsql.pid,
                        pgsql.query_time,
                        pgsql.txn_time,
                        pgsql.db_name,
                        pgsql.state.as_str(),
                        pgsql.waiting,
                        pgsql.query,
                        pgsql.state_change,
                        pgsql.application_name,
                        pgsql.client_addr,
                        pgsql.client_host,
                        pgsql.client_port,
                    ))?;
                }
                StuckQuery::MSSQL(mssql) => {
                    mssql_appender.append_row(params![
                        result.timestamp,
                        mssql.session_id,
                        mssql.status.as_str(),
                        mssql.txn_id,
                        mssql.blocked_by,
                        mssql.wait_type.map(|w| w.as_str()),
                        mssql.wait_resource,
                        mssql.wait_time_ms,
                        mssql.cpu_time_ms,
                        mssql.logical_reads,
                        mssql.reads,
                        mssql.writes,
                        mssql.elapsed,
                        mssql.statement,
                        mssql.command_text,
                        mssql.command,
                        mssql.login,
                        mssql.host,
                        mssql.db,
                        mssql.program,
                        mssql.host_process,
                        mssql.last_request_end,
                        mssql.login_time,
                        mssql.open_txn
                    ])?;
                }
                StuckQuery::Blocking(block) => {
                    block_appender.append_row((
                        result.timestamp,
                        block.head_blocker,
                        block.session_id,
                        block.txn_id,
                        block.blocking_session_id,
                        block.wait_type.map(|w| w.as_str()),
                        block.wait_duration,
                        block.wait_resource,
                        block.statement_start_offset,
                        block.statement_end_offset,
                        block.plan_handle,
                        block.sql_handle,
                        block.most_recent_sql_handle,
                        block.level,
                        block.blocker_query_or_most_recent_query,
                    ))?;
                }
            }
        }
    }
    Ok(())
}

pub fn append_runningqueries<'a>(
    appenders: &mut RunningQueryAppenders<'_>,
    iter: impl Iterator<Item = RunningQueryTable<'a>>,
) -> Result<(), store::error::Error> {
    let RunningQueryAppenders {
        pgsql: pgsql_appender,
        mssql: mssql_appender,
        blocking: block_appender,
        spwho2: spwho2_appender,
    } = appenders;
    for result in iter {
        for query in result.queries {
            match query {
                RunningQuery::PGSQL(pgsql) => {
                    pgsql_appender.append_row((
                        result.timestamp,
                        pgsql.pid,
                        pgsql.query_time,
                        pgsql.txn_time,
                        pgsql.db_name,
                        pgsql.state.as_str(),
                        pgsql.waiting,
                        pgsql.query,
                        pgsql.state_change,
                        pgsql.application_name,
                        pgsql.client_addr,
                        pgsql.client_host,
                        pgsql.client_port,
                    ))?;
                }
                RunningQuery::MSSQL(mssql) => {
                    mssql_appender.append_row(params![
                        result.timestamp,
                        mssql.session_id,
                        mssql.status.as_str(),
                        mssql.txn_id,
                        mssql.blocked_by,
                        mssql.wait_type.map(|w| w.as_str()),
                        mssql.wait_resource,
                        mssql.wait_time_ms,
                        mssql.cpu_time_ms,
                        mssql.logical_reads,
                        mssql.reads,
                        mssql.writes,
                        mssql.elapsed,
                        mssql.statement,
                        mssql.command_text,
                        mssql.command,
                        mssql.login,
                        mssql.host,
                        mssql.db,
                        mssql.program,
                        mssql.host_process,
                        mssql.last_request_end,
                        mssql.login_time,
                        mssql.open_txn
                    ])?;
                }
                RunningQuery::Blocking(block) => {
                    block_appender.append_row((
                        result.timestamp,
                        block.head_blocker,
                        block.session_id,
                        block.txn_id,
                        block.blocking_session_id,
                        block.wait_type.map(|w| w.as_str()),
                        block.wait_duration,
                        block.wait_resource,
                        block.statement_start_offset,
                        block.statement_end_offset,
                        block.plan_handle,
                        block.sql_handle,
                        block.most_recent_sql_handle,
                        block.level,
                        block.blocker_query_or_most_recent_query,
                    ))?;
                }
                RunningQuery::SPWho2(spwho2) => {
                    spwho2_appender.append_row((
                        result.timestamp,
                        spwho2.spid,
                        spwho2.status.as_str(),
                        spwho2.login,
                        spwho2.hostname,
                        spwho2.blocked_by,
                        spwho2.dbname,
                        spwho2.command,
                        spwho2.cputime,
                        spwho2.diskio,
                        spwho2.lastbatch,
                        spwho2.program_name,
                        spwho2.request_id,
                    ))?;
                }
            }
        }
    }
    Ok(())
}

pub fn append_connectiondump<'a>(
    appenders: &mut ConnectionDumpAppenders<'_>,
    iter: impl Iterator<Item = ConnectionDumpEntry<'a>>,
) -> Result<(), store::error::Error> {
    let ConnectionDumpAppenders {
        connectiondump: appender,
        traces: traces_appender,
    } = appenders;

    for entry in iter {
        match entry {
            ConnectionDumpEntry::Signal(Signal {
                cause,
                timestamp,
                tid,
                suppressed,
            }) => appender.append_row((
                timestamp,
                tid,
                None::<u64>,
                None::<u64>,
                None::<u64>,
                Some(cause.as_str()),
                Some(suppressed),
            ))?,
            ConnectionDumpEntry::Stats(Stats {
                tid,
                timestamp,
                used,
                free,
                total,
            }) => appender.append_row((
                timestamp,
                tid,
                Some(used),
                Some(free),
                Some(total),
                None::<&'static str>,
                None::<bool>,
            ))?,
            ConnectionDumpEntry::Trace(TraceDump {
                tid,
                timestamp,
                traces,
            }) => {
                appender.append_row((
                    timestamp,
                    tid,
                    None::<u64>,
                    None::<u64>,
                    None::<u64>,
                    None::<&'static str>,
                    None::<bool>,
                ))?;
                for trace in traces {
                    for (idx, frame) in (0..).zip(trace.stack_trace) {
                        traces_appender.append_row((
                            timestamp,
                            tid,
                            trace.duration,
                            trace.start_time,
                            idx,
                            frame,
                            trace.id,
                            &trace.invoked_by,
                            &trace.thread_name,
                        ))?;
                    }
                }
            }
        };
    }

    Ok(())
}

pub fn append_healthmeter<'a>(
    healthmeter: &mut Appender<'_>,
    iter: impl Iterator<Item = HCell<'a>>,
) -> Result<(), store::error::Error> {
    healthmeter.append_rows(iter.map(|c| (c.key, c.val)))?;
    Ok(())
}

pub fn append_fragmentation_ratio<'a>(
    frag: &mut Appender<'_>,
    iter: impl Iterator<Item = FragmentationRatioTable<'a>>,
) -> Result<(), store::error::Error> {
    for table in iter {
        for entry in table.values {
            frag.append_row((
                table.timestamp,
                entry.schema,
                entry.table,
                entry.index,
                entry.ratio,
                entry.page_count,
            ))?;
        }
    }
    Ok(())
}

pub fn append_threaddump<'a>(
    appenders: &mut ThreaddumpAppenders<'_>,
    iter: impl Iterator<Item = ThreadDump<'a>>,
) -> Result<(), store::error::Error> {
    let ThreaddumpAppenders {
        threaddump,
        threads,
        traces,
    } = appenders;

    for dump in iter {
        threaddump.append_row([dump.timestamp])?;
        for thread in dump.threads {
            let state = thread.state.as_str();
            let (object, lock, owner_id, owner_name) = match thread.state {
                crate::parser::threaddump::State::New
                | crate::parser::threaddump::State::Runnable
                | crate::parser::threaddump::State::Terminated => (None, None, None, None),
                crate::parser::threaddump::State::TimedWaiting { waiting_on } => {
                    (waiting_on.map(|s| s.0), None, None, None)
                }
                crate::parser::threaddump::State::Waiting {
                    waiting_on,
                    lock,
                    lock_owner_tid,
                    lock_owner_name,
                } => (
                    Some(waiting_on.0),
                    lock.map(|l| l.0),
                    lock_owner_tid,
                    lock_owner_name.map(|l| l.0),
                ),
                crate::parser::threaddump::State::Blocked {
                    blocked_on,
                    lock,
                    lock_owner_tid,
                    lock_owner_name,
                } => (
                    Some(blocked_on.0),
                    Some(lock.0),
                    Some(lock_owner_tid),
                    Some(lock_owner_name.0),
                ),
            };
            threads.append_row((
                dump.timestamp,
                thread.tid,
                thread.name,
                state,
                object,
                lock,
                owner_id,
                owner_name,
            ))?;

            if let Some(trace) = thread.trace {
                for (idx, frame) in (0..).zip(trace.0) {
                    let (method, source, object) = match frame {
                        Element::Lock { object } => (None, None, Some(object.0)),
                        Element::Frame { method, source } => (Some(method), Some(source), None),
                    };
                    traces.append_row((dump.timestamp, thread.tid, idx, method, source, object))?;
                }
            }
        }
    }

    Ok(())
}

pub fn append_accesslogs<'a>(
    appender: &mut Appender<'_>,
    logs: impl Iterator<Item = AccessLog<'a>>,
) -> Result<(), store::error::Error> {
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
    }))?;
    Ok(())
}
