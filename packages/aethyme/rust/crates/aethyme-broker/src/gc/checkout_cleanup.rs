//! Cleaning up finished checkouts: requests, the compaction cohort and the workers.

use super::*;

mod auto_loop_removal;
mod auto_pass_removal;
mod auto_requests;
mod close_requests;
mod cohort_index;
mod cohort_retry;
mod compact_backfill;
mod compact_due;
mod compact_pass_removal;
mod sweep_requests;
