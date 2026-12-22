//! Storage of Glowroot ingest runs and the traces they fetch. See the comments
//! in `schema.sql` for the layout and why the trace tables carry no keys.

use std::collections::HashSet;

use duckdb::{Appender, Connection, ToSql, appender_params_from_iter, params, params_from_iter};
use serde::Serialize;
use serde_json::Value;

use crate::ingest::trace::{FetchedTrace, Timer, flatten};
use crate::ingest::types::{IngestRun, ListedPoint, RunOutcome};
use crate::store::{error::Error, tables::Tables};

/// Register a run as running and return its id.
pub fn begin_run(
    cnx: &Connection,
    collector_url: &str,
    agent_rollup_id: &str,
    started_at: u64,
    options: &str,
) -> Result<u64, Error> {
    let sql = format!(
        "INSERT INTO {} (collector_url, agent_rollup_id, started_at, outcome, total, stored, failed, options) \
         VALUES (?, ?, ?, 'running', 0, 0, 0, ?) RETURNING id",
        Tables::GlowrootRuns
    );
    Ok(cnx.query_row(
        &sql,
        params![collector_url, agent_rollup_id, started_at, options],
        |row| row.get(0),
    )?)
}

/// Record how many traces the plan holds, once the listing is done.
pub fn set_total(cnx: &Connection, run_id: u64, total: u64) -> Result<(), Error> {
    let sql = format!("UPDATE {} SET total = ? WHERE id = ?", Tables::GlowrootRuns);
    cnx.execute(&sql, params![total, run_id])?;
    Ok(())
}

pub fn finish_run(
    cnx: &Connection,
    run_id: u64,
    finished_at: u64,
    outcome: RunOutcome,
    stored: u64,
    failed: u64,
    message: Option<&str>,
) -> Result<(), Error> {
    let sql = format!(
        "UPDATE {} SET finished_at = ?, outcome = CAST(? AS main.glowroot_run_outcome), stored = ?, failed = ?, message = ? WHERE id = ?",
        Tables::GlowrootRuns
    );
    cnx.execute(
        &sql,
        params![
            finished_at,
            outcome.as_str(),
            stored,
            failed,
            message,
            run_id
        ],
    )?;
    Ok(())
}

/// Mark runs still running as failed. Only an app that died mid-run leaves one
/// behind, so call this when no run of this process is active.
pub fn fail_interrupted(cnx: &Connection) -> Result<usize, Error> {
    let sql = format!(
        "UPDATE {} SET outcome = 'failed', finished_at = started_at, message = 'interrupted' WHERE outcome = 'running'",
        Tables::GlowrootRuns
    );
    Ok(cnx.execute(&sql, [])?)
}

/// Run history, newest first.
///
/// Sorted here and not by an `ORDER BY`: this table is updated while it is read
/// (the history is fetched the moment a run starts, as the run updates its
/// row), and a SQL sort over it aborted DuckDB in a stress test with
/// "Assertion `min_val <= input` failed" in its integer compression. The table
/// holds one row per run, so sorting in Rust costs nothing.
pub fn runs(cnx: &Connection) -> Result<Vec<IngestRun>, Error> {
    let sql = format!(
        "SELECT id, collector_url, agent_rollup_id, started_at, finished_at, outcome::VARCHAR, \
                total, stored, failed, message, options \
         FROM {}",
        Tables::GlowrootRuns
    );
    let mut stmt = cnx.prepare_cached(&sql)?;
    let mut runs = stmt
        .query_and_then([], |row| {
            let outcome: String = row.get(5)?;
            let options: String = row.get(10)?;
            Ok(IngestRun {
                id: row.get(0)?,
                collector_url: row.get(1)?,
                agent_rollup_id: row.get(2)?,
                started_at: row.get(3)?,
                finished_at: row.get(4)?,
                outcome: RunOutcome::parse(&outcome).unwrap_or(RunOutcome::Failed),
                total: row.get(6)?,
                stored: row.get(7)?,
                failed: row.get(8)?,
                message: row.get(9)?,
                options: serde_json::from_str(&options).unwrap_or(Value::Null),
            })
        })?
        .collect::<Result<Vec<_>, Error>>()?;
    runs.sort_unstable_by_key(|run| std::cmp::Reverse(run.id));
    Ok(runs)
}

/// `(agent id, trace id)` of everything in `table` (traces or points)
/// captured in the window.
pub fn existing_ids(
    cnx: &Connection,
    table: Tables,
    from: u64,
    to: u64,
) -> Result<HashSet<(String, String)>, Error> {
    let sql = format!("SELECT agent_id, trace_id FROM {table} WHERE capture_time BETWEEN ? AND ?");
    let mut stmt = cnx.prepare_cached(&sql)?;
    stmt.query_and_then(params![from, to], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect()
}

/// Store a points-mode run's points in one transaction.
pub fn write_points(cnx: &Connection, run_id: u64, points: &[ListedPoint]) -> Result<(), Error> {
    if points.is_empty() {
        return Ok(());
    }
    let tx = cnx.unchecked_transaction()?;
    {
        let mut appender = cnx.appender_to_db(Tables::GlowrootPoints.as_str(), "main")?;
        for listed in points {
            let point = &listed.point;
            let duration_nanos = (point.get_duration_millis() * 1_000_000.0).round() as u64;
            appender.append_row((
                run_id,
                point.get_agent_id(),
                point.get_trace_id(),
                &listed.transaction_type,
                point.get_capture_time(),
                duration_nanos,
                listed.slow,
                listed.error,
                point.check_live_traces(),
            ))?;
        }
        appender.flush()?;
    }
    tx.commit()?;
    Ok(())
}

/// What the points table knows of a trace: its agent (when not given) and
/// whether the detail calls need `check-live-traces`. None when not listed.
pub fn find_point(
    cnx: &Connection,
    trace_id: &str,
    agent_id: Option<&str>,
) -> Result<Option<(String, bool)>, Error> {
    let sql = format!(
        "SELECT agent_id, check_live_traces FROM {} \
         WHERE trace_id = ? AND (? IS NULL OR agent_id = ?) LIMIT 1",
        Tables::GlowrootPoints
    );
    let mut stmt = cnx.prepare_cached(&sql)?;
    let mut rows = stmt.query(params![trace_id, agent_id, agent_id])?;
    match rows.next()? {
        Some(row) => Ok(Some((row.get(0)?, row.get(1)?))),
        None => Ok(None),
    }
}

/// The `trace_key` for the next stored trace.
pub fn next_trace_key(cnx: &Connection) -> Result<u64, Error> {
    let sql = format!(
        "SELECT coalesce(max(trace_key), 0) + 1 FROM {}",
        Tables::GlowrootTraces
    );
    Ok(cnx.query_row(&sql, [], |row| row.get(0))?)
}

/// The keys of every stored query text, so a run only appends new ones.
pub fn known_text_keys(cnx: &Connection) -> Result<HashSet<String>, Error> {
    let sql = format!("SELECT text_key FROM {}", Tables::GlowrootQueryTexts);
    let mut stmt = cnx.prepare_cached(&sql)?;
    stmt.query_and_then([], |row| Ok(row.get(0)?))?.collect()
}

/// Store `batch` in one transaction: all of it or none. Trace `i` gets
/// `first_key + i`. With `replace`, traces already stored are removed first,
/// so fetching one again leaves a single copy. `known_texts` learns the new
/// query texts only once the batch is committed.
pub fn write_batch(
    cnx: &Connection,
    run_id: u64,
    first_key: u64,
    batch: &[FetchedTrace],
    replace: bool,
    known_texts: &mut HashSet<String>,
) -> Result<(), Error> {
    if batch.is_empty() {
        return Ok(());
    }
    let tx = cnx.unchecked_transaction()?;
    if replace {
        delete_existing(cnx, batch)?;
    }

    let mut new_texts = HashSet::new();
    {
        let appender = |table: Tables| cnx.appender_to_db(table.as_str(), "main");
        let mut traces = appender(Tables::GlowrootTraces)?;
        let mut attributes = appender(Tables::GlowrootTraceAttributes)?;
        let mut timers = appender(Tables::GlowrootTraceTimers)?;
        let mut entries = appender(Tables::GlowrootTraceEntries)?;
        let mut queries = appender(Tables::GlowrootTraceQueries)?;
        let mut texts = appender(Tables::GlowrootQueryTexts)?;
        let mut profiles = appender(Tables::GlowrootTraceProfiles)?;

        for (offset, trace) in batch.iter().enumerate() {
            let key = first_key + offset as u64;
            append_trace(&mut traces, run_id, key, trace)?;
            append_attributes(&mut attributes, key, trace)?;
            append_timers(&mut timers, key, trace)?;
            append_entries(&mut entries, key, trace)?;
            append_queries(&mut queries, key, trace)?;
            append_profiles(&mut profiles, key, trace)?;
            for text in &trace.texts {
                if !known_texts.contains(&text.key) && new_texts.insert(text.key.clone()) {
                    texts.append_row((&text.key, &text.text, text.truncated))?;
                }
            }
        }

        traces.flush()?;
        attributes.flush()?;
        timers.flush()?;
        entries.flush()?;
        queries.flush()?;
        texts.flush()?;
        profiles.flush()?;
    }
    tx.commit()?;
    known_texts.extend(new_texts);
    Ok(())
}

/// Remove every stored copy of the batch's traces, children first because
/// finding them goes through the traces table.
fn delete_existing(cnx: &Connection, batch: &[FetchedTrace]) -> Result<(), Error> {
    let marks = vec!["?"; batch.len()].join(", ");
    let keys = format!(
        "SELECT trace_key FROM {} WHERE agent_id || chr(31) || trace_id IN ({marks})",
        Tables::GlowrootTraces
    );
    let ids: Vec<String> = batch
        .iter()
        .map(|t| format!("{}\u{1f}{}", t.agent_id, t.trace_id))
        .collect();
    for table in [
        Tables::GlowrootTraceAttributes,
        Tables::GlowrootTraceTimers,
        Tables::GlowrootTraceEntries,
        Tables::GlowrootTraceQueries,
        Tables::GlowrootTraceProfiles,
        Tables::GlowrootTraces,
    ] {
        let sql = format!("DELETE FROM {table} WHERE trace_key IN ({keys})");
        cnx.execute(&sql, params_from_iter(ids.iter()))?;
    }
    Ok(())
}

fn json<T: Serialize + ?Sized>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

/// A list as JSON text, NULL when empty.
fn list_json(items: &[String]) -> Option<String> {
    (!items.is_empty()).then(|| json(items))
}

fn append_trace(
    appender: &mut Appender<'_>,
    run_id: u64,
    key: u64,
    trace: &FetchedTrace,
) -> Result<(), Error> {
    let header = &trace.header;
    let main = header.main_thread_stats.as_ref();
    let aux = header.aux_thread_stats.as_ref();
    let (main_cpu, main_blocked, main_waited, main_allocated) = (
        main.and_then(|s| s.total_cpu_nanos),
        main.and_then(|s| s.total_blocked_nanos),
        main.and_then(|s| s.total_waited_nanos),
        main.and_then(|s| s.total_allocated_bytes),
    );
    let (aux_cpu, aux_blocked, aux_waited, aux_allocated) = (
        aux.and_then(|s| s.total_cpu_nanos),
        aux.and_then(|s| s.total_blocked_nanos),
        aux.and_then(|s| s.total_waited_nanos),
        aux.and_then(|s| s.total_allocated_bytes),
    );
    let error_message = header.error.as_ref().map(|e| e.message.as_str());
    let error_exception = header
        .error
        .as_ref()
        .and_then(|e| e.exception.as_ref())
        .map(json);
    let (entries, queries, profile) = (
        header.entries_existence.as_str(),
        header.queries_existence.as_str(),
        header.profile_existence.as_str(),
    );
    let location = list_json(&header.location_stack_trace_elements);
    let detail = header.detail.as_ref().map(json);

    let row: Vec<&dyn ToSql> = vec![
        &key,
        &run_id,
        &trace.agent_id,
        &trace.trace_id,
        &header.agent,
        &header.transaction_type,
        &header.transaction_name,
        &header.headline,
        &header.user,
        &header.start_time,
        &header.capture_time,
        &header.duration_nanos,
        &header.partial,
        &header.is_async,
        &error_message,
        &error_exception,
        &main_cpu,
        &main_blocked,
        &main_waited,
        &main_allocated,
        &aux_cpu,
        &aux_blocked,
        &aux_waited,
        &aux_allocated,
        &header.entry_count,
        &header.entry_limit_exceeded,
        &header.query_count,
        &header.query_limit_exceeded,
        &header.main_thread_profile_sample_count,
        &header.main_thread_profile_sample_limit_exceeded,
        &header.aux_thread_profile_sample_count,
        &header.aux_thread_profile_sample_limit_exceeded,
        &entries,
        &queries,
        &profile,
        &location,
        &detail,
        &trace.details_fetched,
    ];
    appender.append_row(appender_params_from_iter(row))?;
    Ok(())
}

fn append_attributes(
    appender: &mut Appender<'_>,
    key: u64,
    trace: &FetchedTrace,
) -> Result<(), Error> {
    for (name, values) in &trace.header.attributes {
        for value in values {
            appender.append_row((key, name, value))?;
        }
    }
    Ok(())
}

fn append_timers(appender: &mut Appender<'_>, key: u64, trace: &FetchedTrace) -> Result<(), Error> {
    let header = &trace.header;
    let main = header.main_thread_root_timer.as_ref();
    let aux = header.aux_thread_root_timer.as_ref();
    let forests: [(&str, &[Timer]); 3] = [
        ("main", main.map(std::slice::from_ref).unwrap_or_default()),
        ("aux", aux.map(std::slice::from_ref).unwrap_or_default()),
        ("async", &header.async_timers),
    ];
    for (kind, roots) in forests {
        for node in flatten(roots) {
            let timer = node.item;
            appender.append_row((
                key,
                node.idx,
                node.parent,
                node.depth,
                kind,
                &timer.name,
                timer.total_nanos,
                timer.count,
                timer.extended,
            ))?;
        }
    }
    Ok(())
}

fn append_entries(
    appender: &mut Appender<'_>,
    key: u64,
    trace: &FetchedTrace,
) -> Result<(), Error> {
    for node in flatten(&trace.entries) {
        let entry = node.item;
        let (text_key, prefix, suffix) = match &entry.query_message {
            Some(query) => (
                trace
                    .entry_text_keys
                    .get(query.shared_query_text_index)
                    .and_then(|k| k.as_deref()),
                Some(query.prefix.as_str()),
                Some(query.suffix.as_str()),
            ),
            None => (None, None, None),
        };
        let error_message = entry.error.as_ref().map(|e| e.message.as_str());
        let error_exception = entry
            .error
            .as_ref()
            .and_then(|e| e.exception.as_ref())
            .map(json);
        let location = list_json(&entry.location_stack_trace_elements);
        let detail = entry.detail.as_ref().map(json);

        let row: Vec<&dyn ToSql> = vec![
            &key,
            &node.idx,
            &node.parent,
            &node.depth,
            &entry.start_offset_nanos,
            &entry.duration_nanos,
            &entry.message,
            &text_key,
            &prefix,
            &suffix,
            &error_message,
            &error_exception,
            &location,
            &detail,
        ];
        appender.append_row(appender_params_from_iter(row))?;
    }
    Ok(())
}

fn append_queries(
    appender: &mut Appender<'_>,
    key: u64,
    trace: &FetchedTrace,
) -> Result<(), Error> {
    for query in &trace.queries {
        let text_key = trace
            .query_text_keys
            .get(query.shared_query_text_index)
            .and_then(|k| k.as_deref());
        appender.append_row((
            key,
            &query.query_type,
            text_key,
            query.total_duration_nanos.round() as u64,
            query.execution_count,
            query.total_rows,
        ))?;
    }
    Ok(())
}

fn append_profiles(
    appender: &mut Appender<'_>,
    key: u64,
    trace: &FetchedTrace,
) -> Result<(), Error> {
    let header = &trace.header;
    for (kind, profile, samples) in [
        (
            "main",
            &trace.main_profile,
            header.main_thread_profile_sample_count,
        ),
        (
            "aux",
            &trace.aux_profile,
            header.aux_thread_profile_sample_count,
        ),
    ] {
        if let Some(profile) = profile {
            appender.append_row((key, kind, samples, &profile.tree))?;
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::ingest::trace::{
        EntriesReply, HeaderReply, Profile, QueriesReply, QueryText, text_key,
    };
    use crate::store::Store;
    use std::path::Path;

    const HEADER: &str = r#"{"agent":"sdp-loadt-4","startTime":1000,"captureTime":CAPTURE,"durationNanos":30148589000,"transactionType":"Web","transactionName":"/servlet/X","headline":"/servlet/X","user":"u1","attributes":{"Request http method":["GET","POST"]},"detail":{"Response code":200},"error":{"message":"boom","exception":{"className":"java.sql.SQLException","message":"x"}},"mainThreadRootTimer":{"name":"http request","totalNanos":30148589000,"count":1,"childTimers":[{"name":"jdbc query","totalNanos":111387200,"count":14}]},"mainThreadStats":{"totalCpuNanos":250000000,"totalBlockedNanos":-1,"totalWaitedNanos":26736000000,"totalAllocatedBytes":81548448},"asyncTimers":[],"entryCount":3,"queryCount":1,"mainThreadProfileSampleCount":21,"auxThreadProfileSampleCount":0,"entriesExistence":"yes","queriesExistence":"yes","profileExistence":"yes"}"#;
    const ENTRIES: &str = r#"{"entries":[{"startOffsetNanos":0,"durationNanos":9,"message":"a","childEntries":[{"startOffsetNanos":1,"durationNanos":2,"message":"b"}]},{"startOffsetNanos":10,"durationNanos":1,"queryMessage":{"sharedQueryTextIndex":0,"prefix":"jdbc query: ","suffix":""}}],"sharedQueryTexts":[{"fullText":"select 1"}]}"#;
    const QUERIES: &str = r#"{"queries":[{"type":"SQL","sharedQueryTextIndex":0,"totalDurationNanos":111387200.0,"executionCount":14}],"sharedQueryTexts":[{"fullText":"select 1"}]}"#;
    const PROFILE: &str = r#"{"unfilteredSampleCount":21,"rootNodes":[{"stackTraceElement":"java.lang.Thread.run()","sampleCount":21}]}"#;

    pub(crate) fn store() -> Store {
        Store::init(None::<&Path>).unwrap()
    }

    pub(crate) fn trace(agent: &str, id: &str, capture: u64) -> FetchedTrace {
        let header =
            serde_json::from_str::<HeaderReply>(&HEADER.replace("CAPTURE", &capture.to_string()))
                .unwrap()
                .into_header()
                .unwrap();
        let entries: EntriesReply = serde_json::from_str(ENTRIES).unwrap();
        let queries: QueriesReply = serde_json::from_str(QUERIES).unwrap();
        let key = text_key("select 1");
        FetchedTrace {
            agent_id: agent.into(),
            trace_id: id.into(),
            header,
            entries: entries.entries,
            queries: queries.queries,
            entry_text_keys: vec![Some(key.clone())],
            query_text_keys: vec![Some(key.clone())],
            main_profile: Some(Profile {
                tree: PROFILE.to_owned(),
            }),
            aux_profile: None,
            texts: vec![QueryText {
                key,
                text: "select 1".into(),
                truncated: false,
            }],
            details_fetched: true,
        }
    }

    fn count(cnx: &Connection, table: Tables) -> u64 {
        cnx.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn runs_are_listed_newest_first_and_an_interrupted_one_fails() {
        let store = store();
        let cnx = store.get().unwrap();
        let first = begin_run(&cnx, "http://c", "agent", 100, r#"{"slow":true}"#).unwrap();
        let second = begin_run(&cnx, "http://c", "agent", 200, "{}").unwrap();
        finish_run(&cnx, first, 150, RunOutcome::Completed, 10, 1, None).unwrap();
        set_total(&cnx, second, 5).unwrap();
        assert_eq!(fail_interrupted(&cnx).unwrap(), 1);

        let runs = runs(&cnx).unwrap();
        assert_eq!(
            runs.iter().map(|r| r.id).collect::<Vec<_>>(),
            [second, first]
        );
        assert_eq!(runs[0].outcome, RunOutcome::Failed);
        assert_eq!(runs[0].message.as_deref(), Some("interrupted"));
        assert_eq!(runs[0].total, 5);
        assert_eq!(runs[1].outcome, RunOutcome::Completed);
        assert_eq!(
            (runs[1].stored, runs[1].failed, runs[1].finished_at),
            (10, 1, Some(150))
        );
        assert_eq!(runs[1].options["slow"], true);
    }

    /// The frontend asks for the history the moment a run starts, while the run
    /// is updating its own row on another connection.
    #[test]
    fn reading_the_history_while_a_run_updates_its_row() {
        let store = store();
        let reader = {
            let store = store.clone();
            std::thread::spawn(move || {
                let cnx = store.get().unwrap();
                for _ in 0..400 {
                    runs(&cnx).unwrap();
                }
            })
        };
        let cnx = store.get().unwrap();
        for round in 0..200u64 {
            let id = begin_run(&cnx, "http://c", "a", round, "{}").unwrap();
            set_total(&cnx, id, round % 40).unwrap();
            finish_run(
                &cnx,
                id,
                round + 1,
                RunOutcome::Completed,
                round % 30,
                round % 7,
                None,
            )
            .unwrap();
        }
        reader.join().unwrap();
        assert_eq!(runs(&cnx).unwrap().len(), 200);
    }

    #[test]
    fn a_batch_lands_in_every_table_and_joins_by_key() {
        let store = store();
        let cnx = store.get().unwrap();
        let batch = [trace("a", "t1", 5_000), trace("a", "t2", 6_000)];
        write_batch(&cnx, 1, 1, &batch, false, &mut HashSet::new()).unwrap();

        assert_eq!(count(&cnx, Tables::GlowrootTraces), 2);
        assert_eq!(count(&cnx, Tables::GlowrootTraceAttributes), 4);
        assert_eq!(count(&cnx, Tables::GlowrootTraceTimers), 4);
        assert_eq!(count(&cnx, Tables::GlowrootTraceEntries), 6);
        assert_eq!(count(&cnx, Tables::GlowrootTraceQueries), 2);
        assert_eq!(count(&cnx, Tables::GlowrootTraceProfiles), 2);
        assert_eq!(count(&cnx, Tables::GlowrootQueryTexts), 1);

        let joined: u64 = cnx
            .query_row(
                "SELECT count(*) FROM glowroot_trace_entries e \
                 JOIN glowroot_query_texts t ON e.text_key = t.text_key WHERE e.trace_key = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(joined, 1);

        let (parent, depth): (Option<u32>, u32) = cnx
            .query_row(
                "SELECT parent_idx, depth FROM glowroot_trace_entries WHERE trace_key = 1 AND idx = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((parent, depth), (Some(0), 1));

        let (blocked, exception): (i64, String) = cnx
            .query_row(
                "SELECT main_blocked_nanos, error_exception FROM glowroot_traces WHERE trace_key = 2",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(blocked, -1);
        assert!(exception.contains("java.sql.SQLException"));
    }

    #[test]
    fn a_query_text_is_stored_once_however_many_traces_use_it() {
        let store = store();
        let cnx = store.get().unwrap();
        let mut known = HashSet::new();
        write_batch(&cnx, 1, 1, &[trace("a", "t1", 5_000)], false, &mut known).unwrap();
        write_batch(&cnx, 1, 2, &[trace("a", "t2", 6_000)], false, &mut known).unwrap();
        assert_eq!(count(&cnx, Tables::GlowrootQueryTexts), 1);
        assert_eq!(known, known_text_keys(&cnx).unwrap());
    }

    #[test]
    fn storing_a_trace_again_with_replace_leaves_one_copy() {
        let store = store();
        let cnx = store.get().unwrap();
        let mut known = HashSet::new();
        write_batch(&cnx, 1, 1, &[trace("a", "t1", 5_000)], false, &mut known).unwrap();
        write_batch(&cnx, 2, 2, &[trace("a", "t1", 5_000)], true, &mut known).unwrap();

        assert_eq!(count(&cnx, Tables::GlowrootTraces), 1);
        assert_eq!(count(&cnx, Tables::GlowrootTraceEntries), 3);
        let (key, run): (u64, u64) = cnx
            .query_row("SELECT trace_key, run_id FROM glowroot_traces", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!((key, run), (2, 2));
    }

    #[test]
    fn existing_ids_cover_only_the_window_and_keys_keep_growing() {
        let store = store();
        let cnx = store.get().unwrap();
        assert_eq!(next_trace_key(&cnx).unwrap(), 1);
        let batch = [trace("a", "early", 1_000), trace("b", "late", 5_000)];
        write_batch(&cnx, 1, 1, &batch, false, &mut HashSet::new()).unwrap();

        let ids = existing_ids(&cnx, Tables::GlowrootTraces, 0, 2_000).unwrap();
        assert_eq!(ids, HashSet::from([("a".to_owned(), "early".to_owned())]));
        assert_eq!(next_trace_key(&cnx).unwrap(), 3);
    }
}
