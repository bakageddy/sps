use crate::ingest::session::GlowrootState;
use crate::store::Store;
use std::{num::TryFromIntError, path::PathBuf};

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
