//! Reads for the Glowroot trace view: what the database holds, the
//! transaction list, the scatter and one trace's detail.
//!
//! A trace can be stored more than once (a run without skipping, or a run and
//! a single fetch); every read here takes the copy with the highest
//! `trace_key`, the newest. A point and a stored trace with the same agent and
//! trace id are the same trace, shown once.

use std::collections::HashMap;

use duckdb::{Connection, ToSql, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ingest::types::{Comparator, TextFilter};
use crate::store::{error::Error, tables::Tables};

/// One agent and transaction type the database has traces or points for.
#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Facet {
    pub agent_id: String,
    pub agent_display: Option<String>,
    pub transaction_type: String,
    pub first: u64,
    pub last: u64,
    pub count: u64,
}

/// Which traces to read: one agent (or all), one transaction type, captured
/// in `[from, to]`.
#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Scope {
    pub agent_id: Option<String>,
    pub transaction_type: String,
    pub from: u64,
    pub to: u64,
}

/// One transaction name's stored traces in the scope.
#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NameSummary {
    pub name: String,
    pub count: u64,
    pub total_nanos: u64,
    pub max_nanos: u64,
    pub error_count: u64,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Transactions {
    pub names: Vec<NameSummary>,
    /// points in the scope with no stored trace: their name is not known yet
    pub unnamed: u64,
}

/// Narrows the scatter within a scope.
#[derive(Deserialize, Debug, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct ScatterFilter {
    /// only traces stored with this name
    pub name: Option<String>,
    /// only points with no stored trace
    #[serde(default)]
    pub unnamed: bool,
    pub min_nanos: Option<u64>,
    pub max_nanos: Option<u64>,
    /// include traces without an error
    pub slow: bool,
    /// include traces with an error
    pub error: bool,
    /// on the stored headline / user, case-insensitive; a point with no
    /// stored trace has neither, so it never matches a set one
    #[serde(default)]
    pub headline: Option<TextFilter>,
    #[serde(default)]
    pub user: Option<TextFilter>,
    /// keep only the slowest this many; None = every one
    #[serde(default)]
    pub limit: Option<u32>,
}

/// A text comparison on `column` with one bind, or TRUE (no bind) when unset.
/// The comparator picks fixed SQL; only the text is bound.
fn text_clause(column: &str, filter: Option<&TextFilter>) -> String {
    let Some(f) = filter else {
        return "TRUE".to_owned();
    };
    match f.comparator {
        Comparator::Begins => format!("starts_with(lower({column}), lower(?))"),
        Comparator::Equals => format!("lower({column}) = lower(?)"),
        Comparator::Ends => format!("ends_with(lower({column}), lower(?))"),
        Comparator::Contains => format!("contains(lower({column}), lower(?))"),
        Comparator::NotContains => format!("NOT contains(lower({column}), lower(?))"),
    }
}

/// How much of a trace the database holds.
#[derive(Serialize, Debug, PartialEq, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub enum Stored {
    /// only its point
    Point,
    /// its header (a headers-mode run)
    Header,
    /// everything it had
    Full,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ScatterPoint {
    pub agent_id: String,
    pub trace_id: String,
    pub capture_time: u64,
    pub duration_nanos: u64,
    pub error: bool,
    pub stored: Stored,
}

/// The newest stored copy of each trace in the scope, as a CTE named `t`.
/// Binds: agent, agent, type, from, to.
fn latest_traces() -> String {
    format!(
        "t AS (SELECT * FROM {} \
               WHERE (? IS NULL OR agent_id = ?) AND transaction_type = ? AND capture_time BETWEEN ? AND ? \
               QUALIFY row_number() OVER (PARTITION BY agent_id, trace_id ORDER BY trace_key DESC) = 1)",
        Tables::GlowrootTraces
    )
}

/// The scope's points, as a CTE named `p`. Binds: agent, agent, type, from, to.
fn scope_points() -> String {
    format!(
        "p AS (SELECT * FROM {} \
               WHERE (? IS NULL OR agent_id = ?) AND transaction_type = ? AND capture_time BETWEEN ? AND ?)",
        Tables::GlowrootPoints
    )
}

pub fn facets(cnx: &Connection) -> Result<Vec<Facet>, Error> {
    let sql = format!(
        "WITH t AS (SELECT agent_id, any_value(agent_display) AS agent_display, transaction_type, \
                           min(capture_time) AS first, max(capture_time) AS last, \
                           count(DISTINCT trace_id) AS n \
                    FROM {traces} GROUP BY agent_id, transaction_type), \
              p AS (SELECT agent_id, transaction_type, min(capture_time) AS first, \
                           max(capture_time) AS last, count(*) AS n \
                    FROM {points} pt \
                    WHERE NOT EXISTS (SELECT 1 FROM {traces} tr \
                                      WHERE tr.agent_id = pt.agent_id AND tr.trace_id = pt.trace_id) \
                    GROUP BY agent_id, transaction_type) \
         SELECT agent_id, any_value(t.agent_display), transaction_type, \
                least(min(t.first), min(p.first)), greatest(max(t.last), max(p.last)), \
                (coalesce(sum(t.n), 0) + coalesce(sum(p.n), 0))::UBIGINT \
         FROM t FULL JOIN p USING (agent_id, transaction_type) \
         GROUP BY agent_id, transaction_type",
        traces = Tables::GlowrootTraces,
        points = Tables::GlowrootPoints,
    );
    let mut stmt = cnx.prepare_cached(&sql)?;
    let mut facets = stmt
        .query_and_then([], |row| {
            Ok(Facet {
                agent_id: row.get(0)?,
                agent_display: row.get(1)?,
                transaction_type: row.get(2)?,
                first: row.get(3)?,
                last: row.get(4)?,
                count: row.get(5)?,
            })
        })?
        .collect::<Result<Vec<_>, Error>>()?;
    facets.sort_by(|a, b| {
        (&a.agent_id, &a.transaction_type).cmp(&(&b.agent_id, &b.transaction_type))
    });
    Ok(facets)
}

pub fn transactions(cnx: &Connection, scope: &Scope) -> Result<Transactions, Error> {
    let Scope {
        agent_id: agent,
        transaction_type: kind,
        from,
        to,
    } = scope;
    let sql = format!(
        "WITH {} SELECT transaction_name, count(*)::UBIGINT, sum(duration_nanos)::UBIGINT, \
                        max(duration_nanos), count(error_message)::UBIGINT \
         FROM t GROUP BY transaction_name",
        latest_traces()
    );
    let mut stmt = cnx.prepare_cached(&sql)?;
    let mut names = stmt
        .query_and_then(params![agent, agent, kind, from, to], |row| {
            Ok(NameSummary {
                name: row.get(0)?,
                count: row.get(1)?,
                total_nanos: row.get(2)?,
                max_nanos: row.get(3)?,
                error_count: row.get(4)?,
            })
        })?
        .collect::<Result<Vec<_>, Error>>()?;
    names.sort_by(|a, b| b.total_nanos.cmp(&a.total_nanos).then(a.name.cmp(&b.name)));

    let sql = format!(
        "WITH {} SELECT count(*)::UBIGINT FROM p \
         WHERE NOT EXISTS (SELECT 1 FROM {} tr WHERE tr.agent_id = p.agent_id AND tr.trace_id = p.trace_id)",
        scope_points(),
        Tables::GlowrootTraces
    );
    let unnamed = cnx.query_row(&sql, params![agent, agent, kind, from, to], |row| {
        row.get(0)
    })?;
    Ok(Transactions { names, unnamed })
}

/// Every trace and point in the scope that passes the filter, oldest first.
/// A stored trace's own values win over its point's.
pub fn scatter(
    cnx: &Connection,
    scope: &Scope,
    filter: &ScatterFilter,
) -> Result<Vec<ScatterPoint>, Error> {
    let Scope {
        agent_id: agent,
        transaction_type: kind,
        from,
        to,
    } = scope;
    let sql = format!(
        "WITH {}, {}, \
              m AS (SELECT coalesce(t.agent_id, p.agent_id) AS agent_id, \
                           coalesce(t.trace_id, p.trace_id) AS trace_id, \
                           coalesce(t.capture_time, p.capture_time) AS capture_time, \
                           coalesce(t.duration_nanos, p.duration_nanos) AS duration_nanos, \
                           CASE WHEN t.trace_key IS NULL THEN p.error \
                                ELSE t.error_message IS NOT NULL END AS error, \
                           CASE WHEN t.trace_key IS NULL THEN 0 WHEN t.details_fetched THEN 2 ELSE 1 END AS stored, \
                           t.transaction_name AS name, t.headline AS headline, t.user_name AS user_name \
                    FROM t FULL JOIN p ON t.agent_id = p.agent_id AND t.trace_id = p.trace_id) \
         SELECT agent_id, trace_id, capture_time, duration_nanos, error, stored FROM m \
         WHERE (?::VARCHAR IS NULL OR name = ?) \
           AND (NOT ? OR stored = 0) \
           AND (?::UBIGINT IS NULL OR duration_nanos >= ?) \
           AND (?::UBIGINT IS NULL OR duration_nanos <= ?) \
           AND ((? AND NOT error) OR (? AND error)) \
           AND {headline} AND {user} \
         ORDER BY duration_nanos DESC, capture_time LIMIT ?",
        latest_traces(),
        scope_points(),
        headline = text_clause("headline", filter.headline.as_ref()),
        user = text_clause("user_name", filter.user.as_ref()),
    );
    let mut stmt = cnx.prepare_cached(&sql)?;
    let name = filter.name.as_deref();
    let limit = filter.limit.map_or(i64::MAX, i64::from);
    let mut binds: Vec<&dyn ToSql> = vec![
        agent,
        agent,
        kind,
        from,
        to,
        agent,
        agent,
        kind,
        from,
        to,
        &name,
        &name,
        &filter.unnamed,
        &filter.min_nanos,
        &filter.min_nanos,
        &filter.max_nanos,
        &filter.max_nanos,
        &filter.slow,
        &filter.error,
    ];
    // in the order the clauses appear
    for f in [&filter.headline, &filter.user].into_iter().flatten() {
        binds.push(&f.text);
    }
    binds.push(&limit);
    let mut points = stmt
        .query_and_then(binds.as_slice(), |row| {
            let stored = match row.get::<_, i32>(5)? {
                0 => Stored::Point,
                1 => Stored::Header,
                _ => Stored::Full,
            };
            Ok(ScatterPoint {
                agent_id: row.get(0)?,
                trace_id: row.get(1)?,
                capture_time: row.get(2)?,
                duration_nanos: row.get(3)?,
                error: row.get(4)?,
                stored,
            })
        })?
        .collect::<Result<Vec<_>, Error>>()?;
    // the limit kept the slowest; the chart wants them in time order
    points.sort_unstable_by_key(|p| p.capture_time);
    Ok(points)
}

/// CPU, blocked and waited time and allocated memory of the main or the
/// auxiliary threads. -1 when Glowroot could not measure it.
#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ThreadStats {
    pub cpu_nanos: Option<i64>,
    pub blocked_nanos: Option<i64>,
    pub waited_nanos: Option<i64>,
    pub allocated_bytes: Option<i64>,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TraceHeader {
    pub trace_key: u64,
    pub run_id: u64,
    pub agent_id: String,
    pub trace_id: String,
    pub agent_display: Option<String>,
    pub transaction_type: String,
    pub transaction_name: String,
    pub headline: String,
    pub user: Option<String>,
    pub start_time: u64,
    pub capture_time: u64,
    pub duration_nanos: u64,
    pub partial: bool,
    pub is_async: bool,
    pub error_message: Option<String>,
    pub error_exception: Value,
    pub main_thread: ThreadStats,
    pub aux_thread: ThreadStats,
    pub entry_count: u64,
    pub entry_limit_exceeded: bool,
    pub query_count: u64,
    pub query_limit_exceeded: bool,
    pub main_profile_samples: u64,
    pub main_profile_limit_exceeded: bool,
    pub aux_profile_samples: u64,
    pub aux_profile_limit_exceeded: bool,
    pub entries_existence: String,
    pub queries_existence: String,
    pub profile_existence: String,
    pub location_stack: Value,
    pub detail: Value,
    pub details_fetched: bool,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Attribute {
    pub name: String,
    pub value: String,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TimerRow {
    pub kind: String,
    pub idx: u32,
    pub parent_idx: Option<u32>,
    pub depth: u32,
    pub name: String,
    pub total_nanos: u64,
    pub count: u64,
    pub extended: bool,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EntryRow {
    pub idx: u32,
    pub parent_idx: Option<u32>,
    pub depth: u32,
    pub start_offset_nanos: u64,
    pub duration_nanos: u64,
    pub message: Option<String>,
    pub text_key: Option<String>,
    pub prefix: Option<String>,
    pub suffix: Option<String>,
    pub error_message: Option<String>,
    pub error_exception: Value,
    pub location_stack: Value,
    pub detail: Value,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct QueryRow {
    pub query_type: String,
    pub text_key: Option<String>,
    pub total_nanos: u64,
    pub execution_count: u64,
    pub total_rows: Option<i64>,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct QueryText {
    pub text: String,
    pub truncated: bool,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TraceDetail {
    pub header: TraceHeader,
    pub attributes: Vec<Attribute>,
    pub timers: Vec<TimerRow>,
    pub entries: Vec<EntryRow>,
    pub queries: Vec<QueryRow>,
    /// the text of every query the entries and queries refer to, by key
    pub texts: HashMap<String, QueryText>,
}

/// JSON text from a column, Null when absent or unreadable.
fn parsed(text: Option<String>) -> Value {
    text.and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null)
}

/// The newest stored copy of a trace with everything stored for it, None
/// when it is not stored.
pub fn trace_detail(
    cnx: &Connection,
    agent_id: &str,
    trace_id: &str,
) -> Result<Option<TraceDetail>, Error> {
    let sql = format!(
        "SELECT trace_key, run_id, agent_id, trace_id, agent_display, transaction_type, \
                transaction_name, headline, user_name, start_time, capture_time, duration_nanos, \
                is_partial, is_async, error_message, error_exception, \
                main_cpu_nanos, main_blocked_nanos, main_waited_nanos, main_allocated_bytes, \
                aux_cpu_nanos, aux_blocked_nanos, aux_waited_nanos, aux_allocated_bytes, \
                entry_count, entry_limit_exceeded, query_count, query_limit_exceeded, \
                main_profile_samples, main_profile_limit_exceeded, \
                aux_profile_samples, aux_profile_limit_exceeded, \
                entries_existence, queries_existence, profile_existence, \
                location_stack, detail, details_fetched \
         FROM {} WHERE agent_id = ? AND trace_id = ? ORDER BY trace_key DESC LIMIT 1",
        Tables::GlowrootTraces
    );
    let mut stmt = cnx.prepare_cached(&sql)?;
    let mut rows = stmt.query(params![agent_id, trace_id])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let header = TraceHeader {
        trace_key: row.get(0)?,
        run_id: row.get(1)?,
        agent_id: row.get(2)?,
        trace_id: row.get(3)?,
        agent_display: row.get(4)?,
        transaction_type: row.get(5)?,
        transaction_name: row.get(6)?,
        headline: row.get(7)?,
        user: row.get(8)?,
        start_time: row.get(9)?,
        capture_time: row.get(10)?,
        duration_nanos: row.get(11)?,
        partial: row.get(12)?,
        is_async: row.get(13)?,
        error_message: row.get(14)?,
        error_exception: parsed(row.get(15)?),
        main_thread: ThreadStats {
            cpu_nanos: row.get(16)?,
            blocked_nanos: row.get(17)?,
            waited_nanos: row.get(18)?,
            allocated_bytes: row.get(19)?,
        },
        aux_thread: ThreadStats {
            cpu_nanos: row.get(20)?,
            blocked_nanos: row.get(21)?,
            waited_nanos: row.get(22)?,
            allocated_bytes: row.get(23)?,
        },
        entry_count: row.get(24)?,
        entry_limit_exceeded: row.get(25)?,
        query_count: row.get(26)?,
        query_limit_exceeded: row.get(27)?,
        main_profile_samples: row.get(28)?,
        main_profile_limit_exceeded: row.get(29)?,
        aux_profile_samples: row.get(30)?,
        aux_profile_limit_exceeded: row.get(31)?,
        entries_existence: row.get(32)?,
        queries_existence: row.get(33)?,
        profile_existence: row.get(34)?,
        location_stack: parsed(row.get(35)?),
        detail: parsed(row.get(36)?),
        details_fetched: row.get(37)?,
    };
    drop(rows);
    let key = header.trace_key;

    let sql = format!(
        "SELECT name, value FROM {} WHERE trace_key = ?",
        Tables::GlowrootTraceAttributes
    );
    let mut attributes = cnx
        .prepare_cached(&sql)?
        .query_and_then([key], |row| {
            Ok(Attribute {
                name: row.get(0)?,
                value: row.get(1)?,
            })
        })?
        .collect::<Result<Vec<_>, Error>>()?;
    attributes.sort_by(|a, b| a.name.cmp(&b.name));

    let sql = format!(
        "SELECT kind, idx, parent_idx, depth, name, total_nanos, timer_count, extended \
         FROM {} WHERE trace_key = ?",
        Tables::GlowrootTraceTimers
    );
    let kind_order = |kind: &str| match kind {
        "main" => 0,
        "aux" => 1,
        _ => 2,
    };
    let mut timers = cnx
        .prepare_cached(&sql)?
        .query_and_then([key], |row| {
            Ok(TimerRow {
                kind: row.get(0)?,
                idx: row.get(1)?,
                parent_idx: row.get(2)?,
                depth: row.get(3)?,
                name: row.get(4)?,
                total_nanos: row.get(5)?,
                count: row.get(6)?,
                extended: row.get(7)?,
            })
        })?
        .collect::<Result<Vec<_>, Error>>()?;
    timers.sort_by_key(|t| (kind_order(&t.kind), t.idx));

    let sql = format!(
        "SELECT idx, parent_idx, depth, start_offset_nanos, duration_nanos, message, text_key, \
                prefix, suffix, error_message, error_exception, location_stack, detail \
         FROM {} WHERE trace_key = ?",
        Tables::GlowrootTraceEntries
    );
    let mut entries = cnx
        .prepare_cached(&sql)?
        .query_and_then([key], |row| {
            Ok(EntryRow {
                idx: row.get(0)?,
                parent_idx: row.get(1)?,
                depth: row.get(2)?,
                start_offset_nanos: row.get(3)?,
                duration_nanos: row.get(4)?,
                message: row.get(5)?,
                text_key: row.get(6)?,
                prefix: row.get(7)?,
                suffix: row.get(8)?,
                error_message: row.get(9)?,
                error_exception: parsed(row.get(10)?),
                location_stack: parsed(row.get(11)?),
                detail: parsed(row.get(12)?),
            })
        })?
        .collect::<Result<Vec<_>, Error>>()?;
    entries.sort_by_key(|e| e.idx);

    let sql = format!(
        "SELECT query_type, text_key, total_nanos, execution_count, total_rows \
         FROM {} WHERE trace_key = ?",
        Tables::GlowrootTraceQueries
    );
    let mut queries = cnx
        .prepare_cached(&sql)?
        .query_and_then([key], |row| {
            Ok(QueryRow {
                query_type: row.get(0)?,
                text_key: row.get(1)?,
                total_nanos: row.get(2)?,
                execution_count: row.get(3)?,
                total_rows: row.get(4)?,
            })
        })?
        .collect::<Result<Vec<_>, Error>>()?;
    queries.sort_by_key(|q| std::cmp::Reverse(q.total_nanos));

    let sql = format!(
        "SELECT text_key, any_value(full_text), bool_and(truncated) FROM {} \
         WHERE text_key IN (SELECT text_key FROM {} WHERE trace_key = ? \
                            UNION SELECT text_key FROM {} WHERE trace_key = ?) \
         GROUP BY text_key",
        Tables::GlowrootQueryTexts,
        Tables::GlowrootTraceEntries,
        Tables::GlowrootTraceQueries
    );
    let texts = cnx
        .prepare_cached(&sql)?
        .query_and_then([key, key], |row| {
            Ok((
                row.get::<_, String>(0)?,
                QueryText {
                    text: row.get(1)?,
                    truncated: row.get(2)?,
                },
            ))
        })?
        .collect::<Result<HashMap<_, _>, Error>>()?;

    Ok(Some(TraceDetail {
        header,
        attributes,
        timers,
        entries,
        queries,
        texts,
    }))
}

/// The stored profile text of one kind (main or aux), None when there is none.
pub fn profile_text(cnx: &Connection, trace_key: u64, kind: &str) -> Result<Option<String>, Error> {
    let sql = format!(
        "SELECT tree FROM {} WHERE trace_key = ? AND kind = ? LIMIT 1",
        Tables::GlowrootTraceProfiles
    );
    let mut stmt = cnx.prepare_cached(&sql)?;
    let mut rows = stmt.query(params![trace_key, kind])?;
    match rows.next()? {
        Some(row) => Ok(Some(row.get(0)?)),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::ingest::profile::flatten_profile;
    use crate::ingest::types::{ListedPoint, TracePoint};
    use crate::store::glowroot::tests::{store, trace};
    use crate::store::glowroot::{write_batch, write_points};

    fn named(
        id: &str,
        capture: u64,
        name: &str,
        millis: u64,
        error: bool,
    ) -> crate::ingest::trace::FetchedTrace {
        let mut t = trace("a", id, capture);
        t.header.transaction_name = name.to_owned();
        t.header.duration_nanos = millis * 1_000_000;
        if !error {
            t.header.error = None;
        }
        t
    }

    fn point(id: &str, capture: u64, millis: f64, slow: bool, error: bool) -> ListedPoint {
        ListedPoint {
            point: TracePoint(capture, millis, "a".into(), id.into(), false),
            transaction_type: "Web".into(),
            slow,
            error,
        }
    }

    fn scope() -> Scope {
        Scope {
            agent_id: None,
            transaction_type: "Web".into(),
            from: 0,
            to: 100_000,
        }
    }

    fn every() -> ScatterFilter {
        ScatterFilter {
            slow: true,
            error: true,
            ..ScatterFilter::default()
        }
    }

    /// t1 stored twice (an error), t2 in full, t3 only its header, t1 and two
    /// points p1 (slow) and p2 (error) listed.
    fn seeded() -> r2d2::PooledConnection<duckdb::DuckdbConnectionManager> {
        let store = store();
        let cnx = store.get().unwrap();
        let mut texts = HashSet::new();
        let batch = [
            named("t1", 5_000, "/x", 3_000, true),
            named("t2", 6_000, "/y", 1_000, false),
        ];
        write_batch(&cnx, 1, 1, &batch, false, &mut texts).unwrap();
        let mut header_only = named("t3", 7_000, "/y", 2_000, false);
        header_only.details_fetched = false;
        let again = named("t1", 5_000, "/x", 3_000, true);
        write_batch(&cnx, 2, 3, &[header_only, again], false, &mut texts).unwrap();
        let points = [
            point("t1", 5_000, 3_000.0, true, true),
            point("p1", 8_000, 500.0, true, false),
            point("p2", 9_000, 4_000.0, false, true),
        ];
        write_points(&cnx, 3, &points).unwrap();
        cnx
    }

    #[test]
    fn facets_count_each_trace_once_whether_stored_or_listed() {
        let cnx = seeded();
        let facets = facets(&cnx).unwrap();
        assert_eq!(
            facets,
            vec![Facet {
                agent_id: "a".into(),
                agent_display: Some("sdp-loadt-4".into()),
                transaction_type: "Web".into(),
                first: 5_000,
                last: 9_000,
                count: 5,
            }]
        );
    }

    #[test]
    fn names_aggregate_the_newest_copy_and_unnamed_points_are_counted_apart() {
        let cnx = seeded();
        let tx = transactions(&cnx, &scope()).unwrap();
        assert_eq!(tx.unnamed, 2);
        assert_eq!(
            tx.names,
            // equal totals: by name
            vec![
                NameSummary {
                    name: "/x".into(),
                    count: 1,
                    total_nanos: 3_000_000_000,
                    max_nanos: 3_000_000_000,
                    error_count: 1,
                },
                NameSummary {
                    name: "/y".into(),
                    count: 2,
                    total_nanos: 3_000_000_000,
                    max_nanos: 2_000_000_000,
                    error_count: 0,
                },
            ]
        );
        let narrow = Scope {
            from: 6_500,
            ..scope()
        };
        let tx = transactions(&cnx, &narrow).unwrap();
        assert_eq!(tx.names.len(), 1);
        assert_eq!(tx.unnamed, 2);
        let other = Scope {
            transaction_type: "Background".into(),
            ..scope()
        };
        assert_eq!(
            transactions(&cnx, &other).unwrap(),
            Transactions {
                names: vec![],
                unnamed: 0
            }
        );
    }

    #[test]
    fn the_scatter_merges_points_and_traces_and_filters() {
        let cnx = seeded();
        let ids = |filter: ScatterFilter| -> Vec<(String, Stored, bool)> {
            scatter(&cnx, &scope(), &filter)
                .unwrap()
                .into_iter()
                .map(|p| (p.trace_id, p.stored, p.error))
                .collect()
        };
        let s = |id: &str, stored, error| (id.to_owned(), stored, error);
        assert_eq!(
            ids(every()),
            vec![
                s("t1", Stored::Full, true),
                s("t2", Stored::Full, false),
                s("t3", Stored::Header, false),
                s("p1", Stored::Point, false),
                s("p2", Stored::Point, true),
            ]
        );
        assert_eq!(
            ids(ScatterFilter {
                name: Some("/y".into()),
                ..every()
            }),
            vec![s("t2", Stored::Full, false), s("t3", Stored::Header, false)]
        );
        assert_eq!(
            ids(ScatterFilter {
                unnamed: true,
                ..every()
            }),
            vec![s("p1", Stored::Point, false), s("p2", Stored::Point, true)]
        );
        assert_eq!(
            ids(ScatterFilter {
                slow: false,
                ..every()
            }),
            vec![s("t1", Stored::Full, true), s("p2", Stored::Point, true)]
        );
        assert_eq!(
            ids(ScatterFilter {
                min_nanos: Some(1_500_000_000),
                max_nanos: Some(3_500_000_000),
                ..every()
            }),
            vec![s("t1", Stored::Full, true), s("t3", Stored::Header, false)]
        );
    }

    #[test]
    fn the_scatter_matches_headline_and_user_and_keeps_the_slowest() {
        let cnx = seeded();
        let ids = |filter: ScatterFilter| -> Vec<String> {
            scatter(&cnx, &scope(), &filter)
                .unwrap()
                .into_iter()
                .map(|p| p.trace_id)
                .collect()
        };
        let text = |text: &str, comparator| Some(TextFilter {
            text: text.into(),
            comparator,
        });
        // the fixture's headline is "/servlet/X" and user "u1" on every trace;
        // points have neither, so a set filter drops them
        assert_eq!(
            ids(ScatterFilter {
                headline: text("/SERVLET", Comparator::Begins),
                ..every()
            }),
            vec!["t1", "t2", "t3"]
        );
        assert!(ids(ScatterFilter {
            headline: text("servlet", Comparator::NotContains),
            ..every()
        })
        .is_empty());
        assert_eq!(
            ids(ScatterFilter {
                user: text("U1", Comparator::Equals),
                ..every()
            }),
            vec!["t1", "t2", "t3"]
        );
        // slowest two are p2 (4 s) and t1 (3 s), returned in time order
        assert_eq!(
            ids(ScatterFilter {
                limit: Some(2),
                ..every()
            }),
            vec!["t1", "p2"]
        );
    }

    #[test]
    fn a_trace_detail_reads_the_newest_copy_with_its_parts() {
        let cnx = seeded();
        assert!(trace_detail(&cnx, "a", "nope").unwrap().is_none());

        let detail = trace_detail(&cnx, "a", "t1").unwrap().unwrap();
        assert_eq!(detail.header.trace_key, 4);
        assert_eq!(detail.header.error_message.as_deref(), Some("boom"));
        assert_eq!(
            detail.header.error_exception["className"],
            "java.sql.SQLException"
        );
        assert_eq!(detail.header.main_thread.blocked_nanos, Some(-1));
        assert_eq!(detail.header.detail["Response code"], 200);
        assert_eq!(detail.attributes.len(), 2);
        assert_eq!(
            detail
                .timers
                .iter()
                .map(|t| (t.depth, t.name.as_str()))
                .collect::<Vec<_>>(),
            [(0, "http request"), (1, "jdbc query")]
        );
        assert_eq!(
            detail
                .entries
                .iter()
                .map(|e| (e.depth, e.message.as_deref()))
                .collect::<Vec<_>>(),
            [(0, Some("a")), (1, Some("b")), (0, None)]
        );
        let key = detail.entries[2].text_key.clone().unwrap();
        assert_eq!(detail.texts[&key].text, "select 1");
        assert_eq!(detail.queries[0].text_key.as_deref(), Some(key.as_str()));
        assert_eq!(detail.queries[0].execution_count, 14);

        let tree = profile_text(&cnx, detail.header.trace_key, "main")
            .unwrap()
            .unwrap();
        let tree = flatten_profile(&tree).unwrap();
        assert_eq!(tree.sample_count, 21);
        assert!(
            profile_text(&cnx, detail.header.trace_key, "aux")
                .unwrap()
                .is_none()
        );

        let header_only = trace_detail(&cnx, "a", "t3").unwrap().unwrap();
        assert!(!header_only.header.details_fetched);
    }
}
