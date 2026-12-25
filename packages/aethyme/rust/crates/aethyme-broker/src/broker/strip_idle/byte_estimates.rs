//! Estimating the bytes open checkouts hold.

use super::*;

/// The estimate for `open` sessions from `samples` (session id to measured
/// bytes, `0` for a stripped one). A session without a measurement counts
/// as the mean of the measured sessions that still hold bytes: the sessions
/// examined first are the oldest, so a stripped one is no sign of what the
/// rest hold.
pub(crate) fn estimate_open_checkout_bytes(
    open: &[i64],
    samples: &BTreeMap<i64, u64>,
) -> CheckoutByteEstimate {
    let measured: Vec<u64> = open
        .iter()
        .filter_map(|id| samples.get(id))
        .copied()
        .collect();
    let holding: Vec<u64> = measured
        .iter()
        .copied()
        .filter(|bytes| *bytes > 0)
        .collect();
    let measured_bytes = measured
        .iter()
        .fold(0_u64, |sum, bytes| sum.saturating_add(*bytes));
    let mean = if holding.is_empty() {
        0
    } else {
        holding
            .iter()
            .fold(0_u64, |sum, bytes| sum.saturating_add(*bytes))
            / u64::try_from(holding.len()).unwrap_or(u64::MAX).max(1)
    };
    let unsampled = u64::try_from(open.len().saturating_sub(measured.len())).unwrap_or(u64::MAX);
    CheckoutByteEstimate {
        worktree_root: String::new(),
        open_checkouts: open.len(),
        sampled: measured.len(),
        measured_bytes,
        estimated_bytes: (!measured.is_empty())
            .then(|| measured_bytes.saturating_add(mean.saturating_mul(unsampled))),
        observed_at_ms: 0,
    }
}

/// Whether the Python environment at `relative` was created by the
/// preparation that ran in `window` (epoch ms, start and completion): its
/// `pyvenv.cfg`, which only creating the environment writes, is dated inside
/// it. A step that declares files inside the environment but not its
/// interpreter may only install into an environment made elsewhere; one that
/// created it can create it again.
pub(crate) fn environment_created_in(worktree: &Path, relative: &str, window: (i64, i64)) -> bool {
    const SLACK_MS: i64 = 2_000;
    std::fs::metadata(worktree.join(relative).join("pyvenv.cfg"))
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|since| i64::try_from(since.as_millis()).ok())
        .is_some_and(|modified| {
            modified >= window.0.saturating_sub(SLACK_MS)
                && modified <= window.1.saturating_add(SLACK_MS)
        })
}

impl Broker {
    /// Fold this pass's measurements into the remembered ones and write the
    /// estimate `storage status` shows for this repository's worktree root.
    pub(super) fn record_checkout_byte_estimate(
        &self,
        open: &[Session],
        measured: &BTreeMap<i64, u64>,
        now_ms: i64,
    ) {
        let _span = crate::phase_telemetry::span("checkout_idle_strip_estimate");
        let mut samples: BTreeMap<i64, u64> = self.meta_json(IDLE_STRIP_SAMPLES_KEY);
        if !measured.is_empty() {
            samples.extend(measured.iter().map(|(id, bytes)| (*id, *bytes)));
            while samples.len() > IDLE_STRIP_SAMPLES_MAX {
                samples.pop_first();
            }
            crate::warn_unrecorded(
                "remember measured checkout bytes",
                self.update_meta_json(IDLE_STRIP_SAMPLES_KEY, |stored: &mut BTreeMap<i64, u64>| {
                    stored.extend(measured.iter().map(|(id, bytes)| (*id, *bytes)));
                    while stored.len() > IDLE_STRIP_SAMPLES_MAX {
                        stored.pop_first();
                    }
                }),
            );
        }
        let ids: Vec<i64> = open.iter().map(|session| session.id).collect();
        let mut estimate = estimate_open_checkout_bytes(&ids, &samples);
        estimate.worktree_root = open
            .first()
            .and_then(|session| Path::new(&session.worktree_path).parent())
            .map(|root| root.to_string_lossy().into_owned())
            .unwrap_or_default();
        estimate.observed_at_ms = now_ms;
        crate::phase_telemetry::attach(
            "checkout_idle_strip_estimate",
            serde_json::json!({
                "open_checkouts": estimate.open_checkouts,
                "sampled": estimate.sampled,
                "measured_bytes": estimate.measured_bytes,
                "estimated_bytes": estimate.estimated_bytes,
            }),
        );
        crate::warn_unrecorded(
            "record the open checkouts' byte estimate",
            self.store_ref().meta_set(
                IDLE_STRIP_ESTIMATE_KEY,
                &serde_json::to_string(&estimate).unwrap_or_default(),
            ),
        );
    }
}
