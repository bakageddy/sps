//! Fetching one trace: the header, then the parts it says exist, then the
//! query texts those parts refer to.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::client::GlowrootClient;
use super::error::Result;
use super::trace::{
    EntriesReply, Existence, FetchedTrace, HeaderReply, Profile, QueriesReply, QueryText,
    SharedQueryText,
};
use super::types::{IngestConfig, IngestMode, TracePoint};

/// Which parts besides the header a run fetches.
#[derive(Debug, Clone, Copy)]
pub struct Parts {
    pub entries: bool,
    pub queries: bool,
    pub profiles: bool,
}

impl Parts {
    /// Everything a trace has: what a single-trace fetch asks for.
    pub const ALL: Self = Self {
        entries: true,
        queries: true,
        profiles: true,
    };
}

impl From<&IngestConfig> for Parts {
    /// Headers mode asks for no parts at all, whatever the part options say.
    fn from(config: &IngestConfig) -> Self {
        let full = config.mode == IngestMode::Full;
        Self {
            entries: full && config.entries,
            queries: full && config.queries,
            profiles: full && config.profiles,
        }
    }
}

pub enum Fetched {
    Trace(Box<FetchedTrace>),
    /// retention removed the whole trace after it was listed
    Expired,
}

/// Query texts already fetched in this run. Texts repeat heavily across
/// traces, so each hash is fetched once. Never held across an `.await`.
#[derive(Debug, Default)]
pub struct TextCache(Mutex<HashMap<String, QueryText>>);

impl TextCache {
    fn get(&self, key: &str) -> Option<QueryText> {
        let cache = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        cache.get(key).cloned()
    }

    fn insert(&self, text: QueryText) {
        let mut cache = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        cache.insert(text.key.clone(), text);
    }
}

#[derive(Serialize)]
#[serde(rename_all = "kebab-case")]
struct TraceQuery<'a> {
    agent_id: &'a str,
    trace_id: &'a str,
    #[serde(skip_serializing_if = "is_false")]
    check_live_traces: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Serialize)]
#[serde(rename_all = "kebab-case")]
struct FullTextQuery<'a> {
    agent_rollup_id: &'a str,
    full_text_sha1: &'a str,
}

/// `{"fullText": "…"}`, or `{"expired": true}` once retention removed it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FullTextReply {
    full_text: Option<String>,
}

/// One trace, part after part: concurrency is the caller's, so a run's
/// `workers` is exactly the number of requests in flight.
pub async fn fetch_trace(
    client: &GlowrootClient,
    point: &TracePoint,
    parts: Parts,
    texts: &TextCache,
    cancel: &CancellationToken,
) -> Result<Fetched> {
    let query = TraceQuery {
        agent_id: point.get_agent_id(),
        trace_id: point.get_trace_id(),
        check_live_traces: point.check_live_traces(),
    };

    let reply: HeaderReply = client
        .get_json("backend/trace/header", &query, cancel)
        .await?;
    let Some(header) = reply.into_header() else {
        return Ok(Fetched::Expired);
    };

    let entries = if parts.entries && header.entries_existence == Existence::Yes {
        part::<EntriesReply>(client, "backend/trace/entries", &query, cancel).await?
    } else {
        None
    };
    let queries = if parts.queries && header.queries_existence == Existence::Yes {
        part::<QueriesReply>(client, "backend/trace/queries", &query, cancel).await?
    } else {
        None
    };
    let wants_profile = parts.profiles && header.profile_existence == Existence::Yes;
    let main_profile = if wants_profile && header.main_thread_profile_sample_count > 0 {
        profile(client, "backend/trace/main-thread-profile", &query, cancel).await?
    } else {
        None
    };
    let aux_profile = if wants_profile && header.aux_thread_profile_sample_count > 0 {
        profile(client, "backend/trace/aux-thread-profile", &query, cancel).await?
    } else {
        None
    };

    let entries = entries.unwrap_or(EntriesReply {
        entries: Vec::new(),
        shared_query_texts: Vec::new(),
    });
    let queries = queries.unwrap_or(QueriesReply {
        queries: Vec::new(),
        shared_query_texts: Vec::new(),
    });

    let mut resolved = Vec::new();
    let mut seen = HashSet::new();
    let entry_text_keys = resolve_all(
        client,
        point.get_agent_id(),
        &entries.shared_query_texts,
        (&mut resolved, &mut seen),
        texts,
        cancel,
    )
    .await?;
    let query_text_keys = resolve_all(
        client,
        point.get_agent_id(),
        &queries.shared_query_texts,
        (&mut resolved, &mut seen),
        texts,
        cancel,
    )
    .await?;

    Ok(Fetched::Trace(Box::new(FetchedTrace {
        agent_id: point.get_agent_id().to_owned(),
        trace_id: point.get_trace_id().to_owned(),
        header,
        entries: entries.entries,
        queries: queries.queries,
        entry_text_keys,
        query_text_keys,
        main_profile,
        aux_profile,
        texts: resolved,
        details_fetched: parts.entries || parts.queries || parts.profiles,
    })))
}

/// A part Glowroot answers 404 for is a part the trace does not have, not a
/// failure.
async fn part<T: serde::de::DeserializeOwned>(
    client: &GlowrootClient,
    path: &str,
    query: &TraceQuery<'_>,
    cancel: &CancellationToken,
) -> Result<Option<T>> {
    match client.get_json(path, query, cancel).await {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.is_not_found() => Ok(None),
        Err(error) => Err(error),
    }
}

/// The profile as text. An expired one is `{"expired":true}` and, like a 404,
/// is left out.
async fn profile(
    client: &GlowrootClient,
    path: &str,
    query: &TraceQuery<'_>,
    cancel: &CancellationToken,
) -> Result<Option<Profile>> {
    match client.get_text(path, query, cancel).await {
        Ok(body) if body.trim_start().starts_with(r#"{"expired""#) => Ok(None),
        Ok(body) => Ok(Some(Profile { tree: body })),
        Err(error) if error.is_not_found() => Ok(None),
        Err(error) => Err(error),
    }
}

/// The key of every shared text, by index. Texts not seen yet in this trace
/// are added to `resolved`; whole texts need no request, hashed ones come from
/// the cache or from `full-query-text`.
async fn resolve_all(
    client: &GlowrootClient,
    agent_id: &str,
    shared: &[SharedQueryText],
    (resolved, seen): (&mut Vec<QueryText>, &mut HashSet<String>),
    texts: &TextCache,
    cancel: &CancellationToken,
) -> Result<Vec<Option<String>>> {
    let mut keys = Vec::with_capacity(shared.len());
    for text in shared {
        let Some(key) = text.key() else {
            keys.push(None);
            continue;
        };
        if seen.insert(key.clone()) {
            resolved.push(resolve(client, agent_id, text, &key, texts, cancel).await?);
        }
        keys.push(Some(key));
    }
    Ok(keys)
}

async fn resolve(
    client: &GlowrootClient,
    agent_id: &str,
    text: &SharedQueryText,
    key: &str,
    texts: &TextCache,
    cancel: &CancellationToken,
) -> Result<QueryText> {
    if let Some(full) = &text.full_text {
        return Ok(QueryText {
            key: key.to_owned(),
            text: full.clone(),
            truncated: false,
        });
    }
    if let Some(hit) = texts.get(key) {
        return Ok(hit);
    }
    let query = FullTextQuery {
        agent_rollup_id: agent_id,
        full_text_sha1: key,
    };
    let reply: FullTextReply = client
        .get_json("backend/transaction/full-query-text", &query, cancel)
        .await?;
    let resolved = match reply.full_text {
        Some(full) => QueryText {
            key: key.to_owned(),
            text: full,
            truncated: false,
        },
        None => QueryText {
            key: key.to_owned(),
            text: text.preview(),
            truncated: true,
        },
    };
    texts.insert(resolved.clone());
    Ok(resolved)
}
