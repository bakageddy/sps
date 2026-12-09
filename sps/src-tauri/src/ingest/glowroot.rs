//! One function per Glowroot endpoint: build the query, call the client, shape
//! the answer into what the frontend contract (`src/lib/api/glowroot.ts`)
//! expects. Every function takes the cancellation token; none of them spawns
//! anything or keeps state, so they compose freely.

use futures_util::future::try_join_all;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use super::client::{GlowrootClient, NO_QUERY};
use super::error::{Error, Result};
use super::types::{
    Agent, AgentLayout, AgentLayoutQuery, AgentQuery, Collector, CountQuery, Family, GlobalLayout,
    IngestConfig, Layout, PointQuery, RawAgent, TraceCount, TraceSummary,
};

pub async fn connect(client: &GlowrootClient, cancel: &CancellationToken) -> Result<Collector> {
    let layout: GlobalLayout = client.get_json("backend/layout", &NO_QUERY, cancel).await?;
    Ok(Collector::new(layout, client.base_url()))
}

#[derive(Serialize)]
struct Credentials<'a> {
    username: &'a str,
    password: &'a str,
}

/// Glowroot answers a failed login with HTTP 200 and `{"incorrectLogin": true}`;
/// a successful one carries the new layout, which is ignored here.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginReply {
    #[serde(default)]
    incorrect_login: bool,
}

/// Log in, then read the layout again: what the user may see just changed.
pub async fn login(
    client: &GlowrootClient,
    username: &str,
    password: &str,
    cancel: &CancellationToken,
) -> Result<Collector> {
    let reply: LoginReply = client
        .post_json("backend/login", &Credentials { username, password }, cancel)
        .await?;
    if reply.incorrect_login {
        return Err(Error::IncorrectLogin);
    }
    connect(client, cancel).await
}

pub async fn logout(client: &GlowrootClient, cancel: &CancellationToken) -> Result<()> {
    let _: serde_json::Value = client
        .post_json("backend/sign-out", &serde_json::json!({}), cancel)
        .await?;
    Ok(())
}

/// Top-level agents and rollups, or one rollup's children, by display name.
pub async fn agents(
    client: &GlowrootClient,
    from: u64,
    to: u64,
    top_level_id: Option<&str>,
    cancel: &CancellationToken,
) -> Result<Vec<Agent>> {
    let path = if top_level_id.is_some() {
        "backend/child-agent-rollups"
    } else {
        "backend/top-level-agent-rollups"
    };
    let query = AgentQuery {
        from,
        to,
        top_level_id,
    };
    let raw: Vec<RawAgent> = client.get_json(path, &query, cancel).await?;
    let mut agents: Vec<Agent> = raw.into_iter().map(Agent::from).collect();
    agents.sort_by_cached_key(|agent| agent.display.to_lowercase());
    Ok(agents)
}

/// An empty id means the embedded agent, whose layout is part of the global
/// one; on Central an id is never empty. Read fresh every time, because a
/// login changes the permissions in it.
pub async fn agent_layout(
    client: &GlowrootClient,
    agent_rollup_id: &str,
    cancel: &CancellationToken,
) -> Result<AgentLayout> {
    let layout: Layout = if agent_rollup_id.is_empty() {
        let global: GlobalLayout = client.get_json("backend/layout", &NO_QUERY, cancel).await?;
        global.embedded_agent_rollup.ok_or(Error::Unexpected(
            "the collector has no embedded agent, pick an agent",
        ))?
    } else {
        let query = AgentLayoutQuery { agent_rollup_id };
        client
            .get_json("backend/agent-rollup-layout", &query, cancel)
            .await?
    };
    Ok(layout.into())
}

/// Traces in the window per transaction type, in the order of the options.
/// The count endpoint takes only window, agent, type and name, so this is an
/// upper bound for a run that also has a duration band or text filters.
pub async fn count(
    client: &GlowrootClient,
    config: &IngestConfig,
    cancel: &CancellationToken,
) -> Result<Vec<TraceCount>> {
    try_join_all(
        config
            .transaction_types
            .iter()
            .map(|transaction_type| count_type(client, config, transaction_type, cancel)),
    )
    .await
}

async fn count_type(
    client: &GlowrootClient,
    config: &IngestConfig,
    transaction_type: &str,
    cancel: &CancellationToken,
) -> Result<TraceCount> {
    let query = CountQuery {
        agent_rollup_id: &config.agent_rollup_id,
        transaction_type,
        transaction_name: config.transaction_name.as_deref(),
        from: config.from,
        to: config.to,
    };
    let (slow, error) = tokio::try_join!(
        count_family(client, Family::Slow, config.slow, &query, cancel),
        count_family(client, Family::Error, config.error, &query, cancel),
    )?;
    Ok(TraceCount {
        transaction_type: transaction_type.to_owned(),
        slow,
        error,
    })
}

/// A family the options switched off reports 0 without asking.
async fn count_family(
    client: &GlowrootClient,
    family: Family,
    enabled: bool,
    query: &CountQuery<'_>,
    cancel: &CancellationToken,
) -> Result<u64> {
    if !enabled {
        return Ok(0);
    }
    client.get_json(family.count_path(), query, cancel).await
}

/// One page of trace points for a window. When `limitExceeded` is set the
/// page holds the slowest traces, so the caller must split the window.
pub async fn points(
    client: &GlowrootClient,
    family: Family,
    query: &PointQuery<'_>,
    cancel: &CancellationToken,
) -> Result<TraceSummary> {
    client.get_json(family.points_path(), query, cancel).await
}
