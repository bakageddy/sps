//! What Glowroot sends for one trace, as it arrives, and the small helpers that
//! turn it into rows: flattening the entry and timer trees and keying query
//! texts. Nothing here talks to the network or the database.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

/// Whether a part of a trace exists. The header says so before the part is
/// asked for: "no" means the trace never had it, "expired" that retention
/// removed it while the header survived.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Existence {
    Yes,
    #[default]
    No,
    Expired,
}

impl Existence {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Yes => "yes",
            Self::No => "no",
            Self::Expired => "expired",
        }
    }
}

/// The answer of `trace/header`: the header, or `{"expired": true}`.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum HeaderReply {
    Expired { expired: bool },
    Trace(Box<Header>),
}

impl HeaderReply {
    pub fn into_header(self) -> Option<Header> {
        match self {
            Self::Trace(header) => Some(*header),
            Self::Expired { .. } => None,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Header {
    /// the agent's display name; Central only
    pub agent: Option<String>,
    #[serde(default)]
    pub partial: bool,
    #[serde(default, rename = "async")]
    pub is_async: bool,
    pub start_time: u64,
    pub capture_time: u64,
    pub duration_nanos: u64,
    pub transaction_type: String,
    pub transaction_name: String,
    pub headline: String,
    pub user: Option<String>,
    #[serde(default)]
    pub attributes: BTreeMap<String, Vec<String>>,
    /// arbitrary plugin detail: scalars, arrays of scalars, nested maps
    pub detail: Option<Value>,
    #[serde(default)]
    pub location_stack_trace_elements: Vec<String>,
    pub error: Option<ErrorInfo>,
    pub main_thread_root_timer: Option<Timer>,
    pub main_thread_stats: Option<ThreadStats>,
    pub aux_thread_root_timer: Option<Timer>,
    pub aux_thread_stats: Option<ThreadStats>,
    #[serde(default)]
    pub async_timers: Vec<Timer>,
    #[serde(default)]
    pub entry_count: u64,
    #[serde(default)]
    pub entry_limit_exceeded: bool,
    #[serde(default)]
    pub query_count: u64,
    #[serde(default)]
    pub query_limit_exceeded: bool,
    #[serde(default)]
    pub main_thread_profile_sample_count: u64,
    #[serde(default)]
    pub main_thread_profile_sample_limit_exceeded: bool,
    #[serde(default)]
    pub aux_thread_profile_sample_count: u64,
    #[serde(default)]
    pub aux_thread_profile_sample_limit_exceeded: bool,
    #[serde(default)]
    pub entries_existence: Existence,
    #[serde(default)]
    pub queries_existence: Existence,
    #[serde(default)]
    pub profile_existence: Existence,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorInfo {
    #[serde(default)]
    pub message: String,
    /// class name, message, stack and causes, kept as sent
    pub exception: Option<Value>,
}

/// Signed on purpose: Glowroot reports a statistic the JVM cannot measure as -1.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadStats {
    pub total_cpu_nanos: Option<i64>,
    pub total_blocked_nanos: Option<i64>,
    pub total_waited_nanos: Option<i64>,
    pub total_allocated_bytes: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Timer {
    pub name: String,
    #[serde(default)]
    pub extended: bool,
    pub total_nanos: u64,
    pub count: u64,
    #[serde(default)]
    pub child_timers: Vec<Timer>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EntriesReply {
    #[serde(default)]
    pub entries: Vec<Entry>,
    #[serde(default)]
    pub shared_query_texts: Vec<SharedQueryText>,
}

/// One entry. A tree through `childEntries` when the collector nests them;
/// the load-test Central sent them flat.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub start_offset_nanos: u64,
    pub duration_nanos: u64,
    pub message: Option<String>,
    pub query_message: Option<QueryMessage>,
    pub detail: Option<Value>,
    #[serde(default)]
    pub location_stack_trace_elements: Vec<String>,
    pub error: Option<ErrorInfo>,
    #[serde(default)]
    pub child_entries: Vec<Entry>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryMessage {
    pub shared_query_text_index: usize,
    #[serde(default)]
    pub prefix: String,
    #[serde(default)]
    pub suffix: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueriesReply {
    #[serde(default)]
    pub queries: Vec<Query>,
    #[serde(default)]
    pub shared_query_texts: Vec<SharedQueryText>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Query {
    #[serde(rename = "type")]
    pub query_type: String,
    pub shared_query_text_index: usize,
    pub total_duration_nanos: f64,
    pub execution_count: u64,
    pub total_rows: Option<i64>,
}

/// A query text as sent: whole, or cut in the middle with the SHA-1 of the whole
/// to fetch it by.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedQueryText {
    pub full_text: Option<String>,
    pub truncated_text: Option<String>,
    pub truncated_end_text: Option<String>,
    pub full_text_sha1: Option<String>,
}

impl SharedQueryText {
    /// The key the text is stored under: Glowroot's SHA-1 when it sent one, a
    /// local hash for texts it sent whole. None when it sent neither.
    pub fn key(&self) -> Option<String> {
        match (&self.full_text, &self.full_text_sha1) {
            (Some(text), _) => Some(text_key(text)),
            (None, Some(sha1)) => Some(sha1.clone()),
            (None, None) => None,
        }
    }

    /// The two ends joined, for when the whole text cannot be fetched.
    pub fn preview(&self) -> String {
        format!(
            "{} … {}",
            self.truncated_text.as_deref().unwrap_or_default(),
            self.truncated_end_text.as_deref().unwrap_or_default()
        )
    }
}

/// A profile as sent: the whole JSON answer, kept as text. Call trees are as
/// deep as the stacks they were sampled from, deeper than `serde_json` will
/// parse (its limit is 128 levels), and nothing here needs to look inside.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub tree: String,
}

/// A query text resolved to something storable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryText {
    pub key: String,
    pub text: String,
    /// the whole text could not be fetched, `text` is only its two ends
    pub truncated: bool,
}

/// Everything fetched for one trace. A part the trace never had, or that
/// expired, is empty.
#[derive(Debug)]
pub struct FetchedTrace {
    pub agent_id: String,
    pub trace_id: String,
    pub header: Header,
    pub entries: Vec<Entry>,
    pub queries: Vec<Query>,
    /// the key of each shared text of the entries answer, by index
    pub entry_text_keys: Vec<Option<String>>,
    /// the same for the queries answer
    pub query_text_keys: Vec<Option<String>>,
    pub main_profile: Option<Profile>,
    pub aux_profile: Option<Profile>,
    /// every distinct text this trace refers to
    pub texts: Vec<QueryText>,
    /// whether entries, queries and profiles were asked for, or only the header
    pub details_fetched: bool,
}

/// A node of a tree, to flatten.
pub trait Children: Sized {
    fn children(&self) -> &[Self];
}

impl Children for Entry {
    fn children(&self) -> &[Self] {
        &self.child_entries
    }
}

impl Children for Timer {
    fn children(&self) -> &[Self] {
        &self.child_timers
    }
}

/// One node of a flattened tree.
pub struct Flat<'a, T> {
    /// position in pre-order, from 0
    pub idx: u32,
    pub parent: Option<u32>,
    pub depth: u32,
    pub item: &'a T,
}

/// A forest in pre-order, each node knowing its parent's position and depth.
pub fn flatten<T: Children>(roots: &[T]) -> Vec<Flat<'_, T>> {
    let mut flat = Vec::new();
    // reversed, so that popping visits the first root and the first child first
    let mut stack: Vec<(&T, Option<u32>, u32)> =
        roots.iter().rev().map(|root| (root, None, 0)).collect();
    while let Some((item, parent, depth)) = stack.pop() {
        let idx = flat.len() as u32;
        flat.push(Flat {
            idx,
            parent,
            depth,
            item,
        });
        stack.extend(
            item.children()
                .iter()
                .rev()
                .map(|child| (child, Some(idx), depth + 1)),
        );
    }
    flat
}

/// The key of a query text Glowroot sent whole: `~`, a 64-bit FNV-1a of the
/// text, and its length. FNV-1a is fixed by definition, so keys stay the same
/// across Rust releases, which `DefaultHasher` does not promise. A collision
/// needs the same length and hash.
pub fn text_key(text: &str) -> String {
    format!("~{:016x}{:x}", fnv1a64(text.as_bytes()), text.len())
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Trimmed from answers of a live Central 0.14.8-beta.4 (2026-12-07).
    const HEADER: &str = r#"{"agent":"sdp-loadt-4","startTime":1796637751618,"captureTime":1796637781767,"durationNanos":30148589000,"transactionType":"Web","transactionName":"/servlet/CmClientUtilServlet","headline":"/servlet/CmClientUtilServlet","user":"sdptech209","detail":{"Request http method":"GET","Response code":200},"mainThreadRootTimer":{"name":"http request","totalNanos":30148589000,"count":1,"childTimers":[{"name":"jdbc query","totalNanos":111387200,"count":14}]},"mainThreadStats":{"totalCpuNanos":250000000,"totalBlockedNanos":6000000,"totalWaitedNanos":26736000000,"totalAllocatedBytes":81548448},"asyncTimers":[],"entryCount":402,"queryCount":38,"mainThreadProfileSampleCount":21,"auxThreadProfileSampleCount":0,"entriesExistence":"yes","queriesExistence":"yes","profileExistence":"yes"}"#;
    const ENTRIES: &str = r#"{"entries":[{"startOffsetNanos":3998400,"durationNanos":11982000,"message":"jdbc get connection"},{"startOffsetNanos":16091100,"durationNanos":7595800,"queryMessage":{"sharedQueryTextIndex":0,"prefix":"jdbc query: ","suffix":""}}],"sharedQueryTexts":[{"truncatedText":"SELECT a ","truncatedEndText":" WHERE b","fullTextSha1":"444c87ab06e6c789c85ea4f5fb1a76d2fc11a369"}]}"#;
    const QUERIES: &str = r#"{"queries":[{"type":"SQL","sharedQueryTextIndex":0,"totalDurationNanos":111387200.0,"executionCount":14,"active":false}],"sharedQueryTexts":[{"fullText":"select 1"}]}"#;

    #[test]
    fn the_real_header_parses_with_its_nested_timers_and_stats() {
        let header: Header = serde_json::from_str::<HeaderReply>(HEADER)
            .unwrap()
            .into_header()
            .unwrap();
        assert_eq!(header.transaction_type, "Web");
        assert_eq!(header.duration_nanos, 30_148_589_000);
        assert_eq!(header.detail.as_ref().unwrap()["Response code"], 200);
        assert_eq!(header.main_thread_root_timer.unwrap().child_timers.len(), 1);
        assert_eq!(
            header.main_thread_stats.unwrap().total_cpu_nanos,
            Some(250_000_000)
        );
        assert_eq!(header.entries_existence, Existence::Yes);
        assert!(header.error.is_none() && header.aux_thread_stats.is_none());
    }

    #[test]
    fn an_expired_header_is_recognised() {
        let reply: HeaderReply = serde_json::from_str(r#"{"expired":true}"#).unwrap();
        assert!(reply.into_header().is_none());
    }

    #[test]
    fn a_thread_statistic_the_jvm_cannot_measure_stays_negative() {
        let stats: ThreadStats =
            serde_json::from_str(r#"{"totalCpuNanos":-1,"totalAllocatedBytes":-1}"#).unwrap();
        assert_eq!(stats.total_cpu_nanos, Some(-1));
        assert_eq!(stats.total_blocked_nanos, None);
    }

    #[test]
    fn entries_with_a_query_and_a_truncated_text_parse() {
        let reply: EntriesReply = serde_json::from_str(ENTRIES).unwrap();
        let query = reply.entries[1].query_message.as_ref().unwrap();
        assert_eq!(
            (query.shared_query_text_index, query.prefix.as_str()),
            (0, "jdbc query: ")
        );
        let text = &reply.shared_query_texts[0];
        assert_eq!(
            text.key().as_deref(),
            Some("444c87ab06e6c789c85ea4f5fb1a76d2fc11a369")
        );
        assert_eq!(text.preview(), "SELECT a  …  WHERE b");
    }

    #[test]
    fn query_aggregates_and_whole_texts_parse() {
        let reply: QueriesReply = serde_json::from_str(QUERIES).unwrap();
        assert_eq!(reply.queries[0].query_type, "SQL");
        assert_eq!(reply.queries[0].execution_count, 14);
        assert_eq!(reply.queries[0].total_rows, None);
        assert_eq!(
            reply.shared_query_texts[0].key(),
            Some(text_key("select 1"))
        );
    }

    #[test]
    fn a_tree_flattens_in_pre_order_with_parents_and_depths() {
        let entries: Vec<Entry> = serde_json::from_str(
            r#"[{"startOffsetNanos":0,"durationNanos":9,"message":"a","childEntries":[
                  {"startOffsetNanos":1,"durationNanos":2,"message":"b","childEntries":[
                    {"startOffsetNanos":1,"durationNanos":1,"message":"c"}]},
                  {"startOffsetNanos":4,"durationNanos":2,"message":"d"}]},
                {"startOffsetNanos":10,"durationNanos":1,"message":"e"}]"#,
        )
        .unwrap();
        let flat = flatten(&entries);
        let shape: Vec<_> = flat
            .iter()
            .map(|f| (f.item.message.as_deref().unwrap(), f.idx, f.parent, f.depth))
            .collect();
        assert_eq!(
            shape,
            [
                ("a", 0, None, 0),
                ("b", 1, Some(0), 1),
                ("c", 2, Some(1), 2),
                ("d", 3, Some(0), 1),
                ("e", 4, None, 0)
            ]
        );
    }

    #[test]
    fn flat_entries_stay_flat() {
        let reply: EntriesReply = serde_json::from_str(ENTRIES).unwrap();
        assert!(
            flatten(&reply.entries)
                .iter()
                .all(|f| f.parent.is_none() && f.depth == 0)
        );
    }

    #[test]
    fn fnv1a_matches_its_published_test_vectors() {
        assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a64(b"a"), 0xaf63_dc4c_8601_ec8c);
    }

    #[test]
    fn local_text_keys_differ_by_text_and_never_look_like_a_sha1() {
        assert_ne!(text_key("select 1"), text_key("select 2"));
        assert_eq!(text_key("select 1"), text_key("select 1"));
        assert!(text_key("select 1").starts_with('~'));
    }
}
