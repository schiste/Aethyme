//! Building a GC plan: its candidates and the entry points.

use super::*;

mod archive_candidates;
mod artifact_candidates;
mod entry_points;
mod last_report;
mod legacy_state;
mod meta_access;
mod namespace;
mod orphan_candidates;
mod report_records;
mod scan;
mod scan_entry_points;
mod sweep_meta;

pub(super) use sweep_meta::scoped_artifact_sweep_key;
use sweep_meta::{bounded_legacy_artifact_sweep_meta_get, bounded_text_meta_get};
