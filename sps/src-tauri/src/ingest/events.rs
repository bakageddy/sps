//! The events a run emits (`glowroot-events.ts`). Payloads carry cumulative
//! totals, so a late or repeated event can only be stale, never wrong. The
//! orchestrator talks to an [`EventSink`] and never to Tauri directly, which
//! keeps it testable.

use serde::Serialize;

use super::types::RunOutcome;

pub trait EventSink: Send + Sync {
    fn emit(&self, event: Event);
}

#[derive(Debug, Clone)]
pub enum Event {
    Started(Started),
    Listing(Listing),
    Listed(Listed),
    Progress(Progress),
    Problem(Problem),
    Finished(Finished),
}

impl Event {
    /// The name the frontend listens for.
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Started(_) => "glowroot:started",
            Self::Listing(_) => "glowroot:listing",
            Self::Listed(_) => "glowroot:listed",
            Self::Progress(_) => "glowroot:progress",
            Self::Problem(_) => "glowroot:problem",
            Self::Finished(_) => "glowroot:finished",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Started {
    pub run_id: u64,
}

/// Points found so far while sub-windows are still being listed.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listing {
    pub run_id: u64,
    pub found: u64,
}

/// The plan is fixed: `total` traces will be fetched.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    pub run_id: u64,
    pub total: u64,
    pub skipped_existing: u64,
    pub capped: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub run_id: u64,
    pub fetched: u64,
    pub stored: u64,
    pub failed: u64,
    pub in_flight: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Problem {
    pub run_id: u64,
    pub agent_id: String,
    pub trace_id: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Finished {
    pub run_id: u64,
    pub outcome: RunOutcome,
    pub total: u64,
    pub stored: u64,
    pub failed: u64,
    pub elapsed_ms: u64,
    pub message: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payloads_use_the_contract_field_names() {
        let json = serde_json::to_value(Finished {
            run_id: 7,
            outcome: RunOutcome::Cancelled,
            total: 10,
            stored: 4,
            failed: 1,
            elapsed_ms: 99,
            message: None,
        })
        .unwrap();
        assert_eq!(json["runId"], 7);
        assert_eq!(json["outcome"], "cancelled");
        assert_eq!(json["elapsedMs"], 99);
        assert!(json["message"].is_null());

        let listed = serde_json::to_value(Listed {
            run_id: 1,
            total: 2,
            skipped_existing: 3,
            capped: true,
        })
        .unwrap();
        assert_eq!(listed["skippedExisting"], 3);
    }

    #[test]
    fn event_names_match_the_contract() {
        let names = [
            Event::Started(Started { run_id: 1 }).name(),
            Event::Listing(Listing {
                run_id: 1,
                found: 0,
            })
            .name(),
            Event::Finished(Finished {
                run_id: 1,
                outcome: RunOutcome::Completed,
                total: 0,
                stored: 0,
                failed: 0,
                elapsed_ms: 0,
                message: None,
            })
            .name(),
        ];
        assert_eq!(
            names,
            ["glowroot:started", "glowroot:listing", "glowroot:finished"]
        );
    }
}
