//! Measuring candidates within a budget.

use super::*;

/// What a whole-root plan measured, reused, and left unmeasured.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct SizingReport {
    /// The sizing budget, or `None` when `--full-scan` lifted it.
    pub budget_ms: Option<u64>,
    /// Candidates this plan walked and sized.
    pub measured: usize,
    /// Candidates sized from another whole-root plan's measurement at most
    /// [`SIZE_REUSE_WINDOW_MS`] old.
    pub reused: usize,
    /// Candidates listed with `bytes: null`.
    pub unmeasured: usize,
    /// The budget ran out before every candidate was sized.
    pub budget_exhausted: bool,
    /// Another whole-root plan was measuring this root, so this one did not
    /// walk the same directories at the same time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deferred_to: Option<InFlightPlan>,
    pub elapsed_ms: u64,
}

/// Size `candidates` in place, reclaimable ones first.
///
/// A candidate with a recent measurement in `recent` takes it. Otherwise it
/// is walked only when `walk` is true and the budget is not spent; a walk the
/// budget interrupts is discarded. Everything not sized is left `None` and
/// counted, never shown as zero. Each fresh measurement goes to
/// `on_measured` as soon as it is taken, so a long measuring run can share
/// sizes before it ends (see [`SizeCheckpoints`]). Returns the report and
/// the fresh measurements.
pub fn measure_within_sharing(
    candidates: &mut [ReclaimCandidate],
    recent: &BTreeMap<PathBuf, u64>,
    walk: bool,
    expired: &mut dyn FnMut() -> bool,
    on_measured: &mut dyn FnMut(&Path, u64),
) -> (SizingReport, Vec<(PathBuf, u64)>) {
    let mut report = SizingReport::default();
    let mut fresh = Vec::new();
    // Reclaimable first: they are what the totals an operator acts on count.
    let mut order: Vec<usize> = (0..candidates.len()).collect();
    order.sort_by_key(|&index| !candidates[index].reclaimable);
    for index in order {
        let candidate = &mut candidates[index];
        if let Some(&bytes) = recent.get(&candidate.path) {
            candidate.bytes = Some(bytes);
            report.reused += 1;
            continue;
        }
        if !walk || report.budget_exhausted {
            candidate.bytes = None;
            report.unmeasured += 1;
            continue;
        }
        match directory_bytes_within(&candidate.path, expired) {
            Some(bytes) => {
                candidate.bytes = Some(bytes);
                report.measured += 1;
                on_measured(&candidate.path, bytes);
                fresh.push((candidate.path.clone(), bytes));
            }
            None => {
                candidate.bytes = None;
                report.unmeasured += 1;
                report.budget_exhausted = true;
            }
        }
    }
    candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.bytes));
    (report, fresh)
}
