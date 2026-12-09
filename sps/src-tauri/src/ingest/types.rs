use std::collections::HashMap;

use reqwest::Url;
use serde::Deserialize;
use serde::Serialize;

/// `GET /backend/layout`, only the fields sps reads.
#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct GlobalLayout {
    pub central: bool,
    pub glowroot_version: String,
    #[serde(default)]
    pub login_enabled: bool,
    #[serde(default)]
    pub logged_in: bool,
    #[serde(default)]
    pub redirect_to_login: bool,
    pub default_time_zone_id: String,
    /// an embedded collector carries its one agent's layout inline; Central has none
    #[serde(default)]
    pub embedded_agent_rollup: Option<Layout>,
}

/// What `glowroot_connect` answers (`Collector` in `src/lib/api/glowroot.ts`).
#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Collector {
    pub url: String,
    pub version: String,
    pub central: bool,
    pub login_enabled: bool,
    pub logged_in: bool,
    pub needs_login: bool,
    pub default_time_zone_id: String,
}

impl Collector {
    pub fn new(layout: GlobalLayout, base: &Url) -> Self {
        Self {
            url: base.as_str().trim_end_matches('/').to_owned(),
            version: layout.glowroot_version,
            central: layout.central,
            login_enabled: layout.login_enabled,
            logged_in: layout.logged_in,
            needs_login: layout.redirect_to_login,
            default_time_zone_id: layout.default_time_zone_id,
        }
    }
}

/// One entry of the agent lists, as the server sends it.
#[derive(Deserialize, Debug)]
pub struct RawAgent {
    pub id: String,
    pub display: String,
    #[serde(default)]
    pub disabled: bool,
}

/// One selectable agent or rollup (`Agent` in `src/lib/api/glowroot.ts`).
#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Agent {
    pub id: String,
    pub display: String,
    pub rollup: bool,
    pub has_children: bool,
}

impl From<RawAgent> for Agent {
    /// The server sends no rollup flag, but a rollup id ends in `::`. Whether a
    /// rollup has children is not sent either; a rollup is assumed to.
    fn from(raw: RawAgent) -> Self {
        let rollup = raw.id.ends_with("::");
        Self {
            id: raw.id,
            display: raw.display,
            rollup,
            has_children: rollup,
        }
    }
}

/// An agent rollup's layout, as the server sends it.
#[derive(Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Layout {
    pub transaction_types: Vec<String>,
    #[serde(default)]
    pub trace_attribute_names: HashMap<String, Vec<String>>,
    pub permissions: Permission,
}

/// What `glowroot_agent_layout` answers (`AgentLayout` in `src/lib/api/glowroot.ts`).
#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AgentLayout {
    pub transaction_types: Vec<String>,
    pub trace_attribute_names: HashMap<String, Vec<String>>,
    pub permissions: TracePermissions,
}

#[derive(Serialize, Debug, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub struct TracePermissions {
    pub traces: bool,
    pub error_traces: bool,
    pub trace: bool,
    pub queries: bool,
    pub thread_profile: bool,
}

impl From<Layout> for AgentLayout {
    /// The layout has no flag for reading one trace's detail (`agent:trace`),
    /// so it is taken as allowed when either kind of trace list is.
    fn from(layout: Layout) -> Self {
        let transaction = &layout.permissions.transaction;
        let error = &layout.permissions.error;
        let permissions = TracePermissions {
            traces: transaction.traces,
            error_traces: error.traces,
            trace: transaction.traces || error.traces,
            queries: transaction.queries,
            thread_profile: transaction.thread_profile,
        };
        Self {
            transaction_types: layout.transaction_types,
            trace_attribute_names: layout.trace_attribute_names,
            permissions,
        }
    }
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Permission {
    pub transaction: TransactionPermission,
    pub error: ErrorPermission,
    // TODO: If you need to manually invoke a threaddump/heapdump in the hostname
    // implement this feature
    // pub jvm: JVMPermission,
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TransactionPermission {
    pub overview: bool,
    pub traces: bool,
    pub queries: bool,
    pub thread_profile: bool,
    pub service_calls: bool,
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ErrorPermission {
    pub overview: bool,
    pub traces: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct IngestConfig {
    pub agent_rollup_id: String,
    pub transaction_types: Vec<String>,
    pub transaction_name: Option<String>,
    pub slow: bool,
    pub error: bool,
    pub from: u64,
    pub to: u64,
    pub duration_millis_low: u64,
    pub duration_millis_high: Option<u64>,
    pub max_traces: u64,
    pub workers: u64,
    /// the most requests a run starts per second; None = no cap
    #[serde(default)]
    pub requests_per_second: Option<u32>,
    pub entries: bool,
    pub queries: bool,
    pub profiles: bool,
    pub skip_existing: bool,
    pub headline: Option<TextFilter>,
    pub user: Option<TextFilter>,
    pub error_message: Option<TextFilter>,
    pub attribute: Option<Attribute>,
    /// how much of each listed trace to fetch; absent = everything
    #[serde(default)]
    pub mode: IngestMode,
}

/// How much a run fetches for each trace it lists.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum IngestMode {
    /// only the points: id, time, duration, type and family; no request per
    /// trace, so a whole day lists in seconds
    Points,
    /// one request per trace: headline, name, user, error, thread statistics
    Headers,
    /// the header plus entries, queries, query texts and profiles
    #[default]
    Full,
}

impl IngestMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Points => "points",
            Self::Headers => "headers",
            Self::Full => "full",
        }
    }
}

/// A point as a run keeps it: which type it was listed under and in which
/// families (a trace that is slow and errored is in both).
#[derive(Debug)]
pub struct ListedPoint {
    pub point: TracePoint,
    pub transaction_type: String,
    pub slow: bool,
    pub error: bool,
}

impl<'a> PointQuery<'a> {
    /// The points request for one window of one family. The error-message
    /// filter only exists on the error family: the slow family is listed
    /// without it.
    pub fn new(
        config: &'a IngestConfig,
        family: Family,
        transaction_type: &'a str,
        from: u64,
        to: u64,
        limit: u64,
    ) -> Self {
        let (headline, headline_comparator) = split(config.headline.as_ref());
        let (user, user_comparator) = split(config.user.as_ref());
        let (error_message, error_message_comparator) = match family {
            Family::Error => split(config.error_message.as_ref()),
            Family::Slow => (None, None),
        };
        let attribute = config.attribute.as_ref();
        let (attribute_value, attribute_value_comparator) = split(attribute.map(|a| &a.value));

        Self {
            agent_rollup_id: &config.agent_rollup_id,
            transaction_type,
            transaction_name: config.transaction_name.as_deref(),
            from,
            to,
            duration_millis_low: config.duration_millis_low,
            duration_millis_high: config.duration_millis_high,
            headline,
            headline_comparator,
            user,
            user_comparator,
            error_message,
            error_message_comparator,
            attribute_name: attribute.map(|a| a.name.as_str()),
            attribute_value,
            attribute_value_comparator,
            limit,
        }
    }
}

/// A text filter as the two query parameters it becomes.
fn split(filter: Option<&TextFilter>) -> (Option<&str>, Option<Comparator>) {
    filter.map_or((None, None), |f| {
        (Some(f.text.as_str()), Some(f.comparator))
    })
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Attribute {
    pub name: String,
    pub value: TextFilter,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TextFilter {
    pub text: String,
    pub comparator: Comparator,
}

#[derive(Serialize, Deserialize, Debug, Copy, Clone)]
#[serde(rename_all = "kebab-case")]
pub enum Comparator {
    Begins,
    Equals,
    Ends,
    Contains,
    NotContains,
}

#[derive(Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct CountQuery<'a> {
    pub agent_rollup_id: &'a str,
    pub transaction_type: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transaction_name: Option<&'a str>,
    pub from: u64,
    pub to: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct AgentQuery<'a> {
    pub from: u64,
    pub to: u64,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_level_id: Option<&'a str>,
}

#[derive(Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct AgentLayoutQuery<'a> {
    pub agent_rollup_id: &'a str,
}

#[derive(Serialize, Clone, Copy)]
#[serde(rename_all = "kebab-case")]
pub struct PointQuery<'a> {
    pub agent_rollup_id: &'a str,
    pub transaction_type: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transaction_name: Option<&'a str>,
    pub from: u64,
    pub to: u64,

    pub duration_millis_low: u64,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_millis_high: Option<u64>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub headline: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headline_comparator: Option<Comparator>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub user: Option<&'a str>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_comparator: Option<Comparator>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<&'a str>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message_comparator: Option<Comparator>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub attribute_name: Option<&'a str>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub attribute_value: Option<&'a str>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub attribute_value_comparator: Option<Comparator>,

    pub limit: u64,
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TraceCount {
    pub transaction_type: String,
    pub slow: u64,
    pub error: u64,
}

/// The answer of a points request. Glowroot leaves out `limitExceeded` and
/// `expired` unless they are true, and the lists when nothing matched.
#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TraceSummary {
    #[serde(default)]
    pub normal_points: Vec<TracePoint>,
    #[serde(default)]
    pub error_points: Vec<TracePoint>,
    #[serde(default)]
    pub partial_points: Vec<TracePoint>,
    #[serde(default)]
    pub limit_exceeded: bool,
    #[serde(default)]
    pub expired: bool,
}

/// One point, a positional array: capture time (ms), duration (ms, fractional),
/// agent id (empty on embedded), trace id, and an optional fifth element, true
/// when the detail calls must pass `check-live-traces`.
#[derive(Deserialize, Serialize, Debug)]
pub struct TracePoint(
    pub u64,
    pub f64,
    pub String,
    pub String,
    #[serde(default)] pub bool,
);

impl TracePoint {
    pub fn get_capture_time(&self) -> u64 {
        self.0
    }

    pub fn get_duration_millis(&self) -> f64 {
        self.1
    }

    pub fn get_agent_id(&self) -> &str {
        &self.2
    }

    pub fn get_trace_id(&self) -> &str {
        &self.3
    }

    pub fn check_live_traces(&self) -> bool {
        self.4
    }
}

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum RunOutcome {
    Running,
    Completed,
    Cancelled,
    Failed,
}

impl RunOutcome {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "running" => Some(Self::Running),
            "completed" => Some(Self::Completed),
            "cancelled" => Some(Self::Cancelled),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }
}

/// One row of run history (`IngestRun` in `src/lib/api/glowroot.ts`).
#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct IngestRun {
    pub id: u64,
    pub collector_url: String,
    pub agent_rollup_id: String,
    pub started_at: u64,
    pub finished_at: Option<u64>,
    pub outcome: RunOutcome,
    pub total: u64,
    pub stored: u64,
    pub failed: u64,
    pub message: Option<String>,
    /// the options the run was started with, as sent
    pub options: serde_json::Value,
}

/// The two parallel trace listings: slow traces and error traces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Slow,
    Error,
}

impl Family {
    pub const fn points_path(self) -> &'static str {
        match self {
            Self::Slow => "backend/transaction/points",
            Self::Error => "backend/error/points",
        }
    }

    pub const fn count_path(self) -> &'static str {
        match self {
            Self::Slow => "backend/transaction/trace-count",
            Self::Error => "backend/error/trace-count",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Trimmed from answers of a live Central 0.14.8-beta.4 (2026-12-07).
    const CENTRAL_LAYOUT: &str = r#"{"central":true,"offlineViewer":false,"glowrootVersion":"0.14.8-beta.4, built 2026-08-02 14:35:44 +0000","loginEnabled":false,"adminView":true,"loggedIn":false,"ldap":false,"redirectToLogin":false,"defaultTimeZoneId":"Etc/UTC","timeZoneIds":["Africa/Abidjan"]}"#;
    const AGENT_LAYOUT: &str = r#"{"id":"sdp-loadt-4","topLevelId":"sdp-loadt-4","permissions":{"transaction":{"overview":true,"traces":true,"queries":true,"serviceCalls":true,"threadProfile":true},"error":{"overview":true,"traces":true},"jvm":{"gauges":true},"syntheticMonitor":true},"transactionTypes":["Executor","Startup","Web"],"traceAttributeNames":{},"defaultTransactionType":"Web","defaultPercentiles":[50.0,95.0,99.0]}"#;
    const POINTS: &str = r#"{"normalPoints":[[1796637781767,30148.589,"sdp-loadt-4","01a24ff479424ec523929215b613ebce"],[1796639024325,27261.9151,"sdp-loadt-4","01a250077a47206834cb188a42fc0ef6"]],"errorPoints":[],"partialPoints":[],"limitExceeded":true}"#;

    #[test]
    fn the_real_layout_becomes_the_contract_collector() {
        let layout: GlobalLayout = serde_json::from_str(CENTRAL_LAYOUT).unwrap();
        let collector = Collector::new(layout, &Url::parse("http://sdp-fed44-1:4000/").unwrap());
        let json = serde_json::to_value(&collector).unwrap();
        assert_eq!(json["url"], "http://sdp-fed44-1:4000");
        assert_eq!(json["central"], true);
        assert_eq!(json["needsLogin"], false);
        assert!(
            json["version"]
                .as_str()
                .unwrap()
                .starts_with("0.14.8-beta.4")
        );
        assert_eq!(json["defaultTimeZoneId"], "Etc/UTC");
    }

    #[test]
    fn the_real_agent_layout_becomes_the_contract_layout() {
        let layout: Layout = serde_json::from_str(AGENT_LAYOUT).unwrap();
        let json = serde_json::to_value(AgentLayout::from(layout)).unwrap();
        assert_eq!(
            json["transactionTypes"],
            serde_json::json!(["Executor", "Startup", "Web"])
        );
        assert_eq!(json["permissions"]["traces"], true);
        assert_eq!(json["permissions"]["errorTraces"], true);
        assert_eq!(json["permissions"]["trace"], true);
        assert_eq!(json["permissions"]["threadProfile"], true);
        assert_eq!(json["traceAttributeNames"], serde_json::json!({}));
    }

    #[test]
    fn a_rollup_is_recognised_by_its_id() {
        let plain: Agent = RawAgent {
            id: "sdp-loadt-4".into(),
            display: "x".into(),
            disabled: false,
        }
        .into();
        let rollup: Agent = RawAgent {
            id: "group::".into(),
            display: "x".into(),
            disabled: false,
        }
        .into();
        assert!(!plain.rollup && !plain.has_children);
        assert!(rollup.rollup && rollup.has_children);
    }

    #[test]
    fn real_points_parse_and_report_the_limit() {
        let summary: TraceSummary = serde_json::from_str(POINTS).unwrap();
        assert_eq!(summary.normal_points.len(), 2);
        assert!(summary.limit_exceeded && !summary.expired);
        let first = &summary.normal_points[0];
        assert_eq!(first.get_capture_time(), 1796637781767);
        assert_eq!(first.get_agent_id(), "sdp-loadt-4");
        assert!(!first.check_live_traces());
    }

    #[test]
    fn a_fifth_element_marks_a_point_that_needs_the_live_check() {
        let summary: TraceSummary =
            serde_json::from_str(r#"{"normalPoints":[[1,2.5,"a","t",true]]}"#).unwrap();
        assert!(summary.normal_points[0].check_live_traces());
    }

    #[test]
    fn an_empty_answer_defaults_everything_it_omits() {
        let summary: TraceSummary =
            serde_json::from_str(r#"{"normalPoints":[],"errorPoints":[],"partialPoints":[]}"#)
                .unwrap();
        assert!(!summary.limit_exceeded && !summary.expired);
        let expired: TraceSummary = serde_json::from_str(r#"{"expired":true}"#).unwrap();
        assert!(expired.expired && expired.normal_points.is_empty());
    }
}
