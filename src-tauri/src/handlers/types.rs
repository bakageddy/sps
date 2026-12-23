use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize)]
pub struct DatabaseInfo {
    pub path: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum IngestEvent {
    Start {
        path: PathBuf,
    },
    File {
        kind: &'static str,
        file: PathBuf,
    },
    Error {
        file: Option<PathBuf>,
        message: String,
    },
    Finished,
}

impl IngestEvent {
    /// The event's name on the frontend (src/lib/api/ingest-events.ts).
    pub fn name(&self) -> &'static str {
        match self {
            IngestEvent::Start { .. } => "ingest:started",
            IngestEvent::File { .. } => "ingest:file",
            IngestEvent::Error { .. } => "ingest:error",
            IngestEvent::Finished => "ingest:finished",
        }
    }
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DumpSummary {
    pub timestamp: u64,
    pub threads: u64,
    pub max_cpu: f32,
    pub total_cpu: f32,
}

#[derive(Debug, Serialize)]
pub struct CPUPoint {
    pub cpu: f32,
    pub timestamp: u64,
}

#[derive(Debug, Serialize)]
pub struct CPUThread {
    pub tid: u64,
    pub name: Option<String>,
    pub state: String,
    pub cpu: f32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CPUMemoryDumpSummary {
    pub timestamp: u64,
    pub total_cpu: f32,
    pub total_memory: f32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessUsage {
    pub pid: u64,
    pub name: String,
    pub user: Option<String>,
    pub value: f32,
    pub path: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ProcessSeries {
    pub cpu: Vec<CPUMemoryPoint>,
    pub memory: Vec<CPUMemoryPoint>,
}

#[derive(Debug, Serialize)]
pub struct CPUMemoryPoint {
    pub timestamp: u64,
    pub value: f32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AggregatedStuckthread {
    pub tid: u64,
    // NOTE: an begin: None means that the end stuckthread event only occurred without any begin
    pub begin: Option<u64>,
    pub end: Option<u64>,
    pub name: String,
    pub duration: u64,
    pub request: Option<String>,
    pub active_start: Option<u64>,
    pub active_end: Option<u64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MSSQLSnapshot {
    pub timestamp: u64,
    pub queries: u64,
    pub blocked: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockingSnapshot {
    pub timestamp: u64,
    pub chains: u64,
    pub sessions: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PGSQLSnapshot {
    pub timestamp: u64,
    pub queries: u64,
    pub waiting: u64,
    pub idle_in_txn: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SPWho2Snapshot {
    pub timestamp: u64,
    pub sessions: u64,
    pub active: u64,
    pub blocked: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MSSQLLongRunningQuery {
    pub session_id: u64,
    pub txn_id: u64,
    pub statement: String,
    pub login: String,
    pub snapshots: u64,
    pub first_seen: u64,
    pub last_seen: u64,
    pub max_elapsed: u64,
    pub max_cpu_time_ms: u64,
    pub blocked_in: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PGSQLLongRunningQuery {
    pub pid: u64,
    pub query: String,
    pub db_name: String,
    pub snapshots: u64,
    pub first_seen: u64,
    pub last_seen: u64,
    pub max_query_time_ms: Option<u64>,
    pub idle_in_txn_in: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MSSQLLongRunningTxn {
    pub session_id: u64,
    pub txn_id: u64,
    pub login: String,
    pub snapshots: u64,
    pub first_seen: u64,
    pub last_seen: u64,
    pub queries: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionDumpSnapshot {
    pub timestamp: u64,
    pub trace_count: u64,
    pub max_duration: u64,
    pub used: u64,
    pub total: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionDumpHolder {
    pub id: u64,
    pub start_time: u64,
    pub duration: u64,
    pub dump_count: u64,
    pub stack_trace: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadDumpSummary {
    pub timestamp: u64,
    pub threads: u64,
    pub runnable: u64,
    pub blocked: u64,
    pub waiting: u64,
    pub timed_waiting: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadDumpThread {
    pub tid: u64,
    pub name: String,
    pub state: String,
    pub waiting_on: Option<String>,
    pub lock: Option<String>,
    pub lock_owner_tid: Option<u64>,
    pub lock_owner_name: Option<String>,
    pub has_trace: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadDumpPoint {
    pub timestamp: u64,
    pub state: String,
    pub waiting_on: Option<String>,
    pub lock_owner_tid: Option<u64>,
    pub lock_owner_name: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    pub created_at: u64,
    pub updated_at: u64,
    pub text: String,
    pub route: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SQLTable {
    pub name: String,
    pub rows: u64,
    pub columns: Vec<SQLColumn>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SQLColumn {
    pub name: String,
    pub r#type: String,
    pub nullable: bool,
    pub default_value: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SQLResult {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Option<String>>>,
    pub elapsed_ms: u128,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FragSnapshot {
    pub timestamp: u64,
    pub indices: u64,
    pub max_ratio: f32,
    pub total_pages: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FragPoint {
    pub timestamp: u64,
    pub ratio: u64,
    pub page_count: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FragFlag {
    pub schema: String,
    pub table: String,
    pub index: String,
    pub captures: u64,
    pub flagged_captures: u64,
    pub first_flagged: u64,
    pub last_flagged: u64,
    pub latest_ratio: f32,
    pub latest_pages: u64,
    pub max_ratio: f32,
}
