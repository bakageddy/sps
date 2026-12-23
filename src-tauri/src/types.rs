#[cfg(not(target_os = "emscripten"))]
use crate::ingest::session::GlowrootState;
#[cfg(not(target_os = "emscripten"))]
use crate::store::Store;
use std::{num::TryFromIntError, path::PathBuf};

/// The desktop app's state, managed by Tauri.
#[cfg(not(target_os = "emscripten"))]
pub struct AppState {
    pub store: Store,
    pub glowroot: GlowrootState,
}

pub struct LogFiles {
    pub healthmeter: Vec<PathBuf>,
    pub cpumonitoring: Vec<PathBuf>,
    pub cpumemstats: Vec<PathBuf>,
    pub stuckthreads: Vec<PathBuf>,
    pub stuckqueries: Vec<PathBuf>,
    pub runningqueries: Vec<PathBuf>,
    pub connectiondump: Vec<PathBuf>,
    pub threaddump: Vec<PathBuf>,
    pub fragmentation_ratio: Vec<PathBuf>,
    pub accesslogs: Vec<PathBuf>,
}

/// A kind of log `sps parse --only` can pick. HealthMeter is not one: it
/// carries the bundle's zone, so it is read unless `--no-healthmeter`.
#[cfg_attr(not(target_os = "emscripten"), derive(clap::ValueEnum))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogKind {
    Cpumemstats,
    Cpumonitoring,
    Connectiondump,
    Threaddump,
    Stuckthreads,
    Stuckqueries,
    Runningqueries,
    Fragmentationratio,
    Access,
}

/// Which logs one parse reads.
#[derive(Debug, Clone)]
pub struct Selection {
    /// empty = every kind
    pub only: Vec<LogKind>,
    pub healthmeter: bool,
}

impl Selection {
    pub const ALL: Self = Self {
        only: Vec::new(),
        healthmeter: true,
    };

    pub fn wants(&self, kind: LogKind) -> bool {
        self.only.is_empty() || self.only.contains(&kind)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum TimestampError {
    #[error("Time/Date Parsing failed: {0}")]
    Parse(#[from] time::error::Parse),
    #[error("Conversion to u64 failed: {0}")]
    Conversion(#[from] TryFromIntError),
    #[error("Normalizing Timestamp with Timezone Info failed")]
    InvalidTime,
}

#[derive(Debug, thiserror::Error)]
pub enum ParseInt {
    #[error("Invalid Digit found during parsing: {0}")]
    InvalidDigit(u8),
}
