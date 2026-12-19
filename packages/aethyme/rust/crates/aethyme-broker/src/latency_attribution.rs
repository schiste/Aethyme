//! Opt-in, bounded critical-path attribution for local command telemetry.
//!
//! Intervals use monotonic offsets and operation labels from a fixed set of
//! source call sites. They never contain repository paths, arguments, or
//! identities. The caller records them only with `AETHYME_KNOWLEDGE_M0=1`.

#[path = "latency_attribution/bucket.rs"]
mod bucket;
#[path = "latency_attribution/gate.rs"]
mod gate;
#[path = "latency_attribution/report.rs"]
mod report;

#[cfg(test)]
#[path = "latency_attribution/tests/mod.rs"]
mod tests;

pub(crate) use bucket::{Bucket, child_process_bucket};
pub(crate) use gate::enabled;
pub(crate) use report::{Interval, PathInterval, Report, attribute};

pub(crate) const MAX_RECORDED_SPANS: usize = 512;
pub(crate) const MAX_CRITICAL_PATH_INTERVALS: usize = 64;
