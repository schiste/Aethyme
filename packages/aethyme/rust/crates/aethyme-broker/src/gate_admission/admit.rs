//! Waiting for load before admitting.

use super::*;

/// Whether [`admit_gate_with`] would wait for this gate right now: the gate is
/// load-admitted, has a wait budget, and one reading is above its threshold.
/// Unreadable load never waits, as in [`admit`]. A submit verification uses
/// this single reading to decide whether to give its slot back before waiting.
pub(crate) fn load_would_wait(gate: &Gate, host: &dyn AdmissionHost) -> bool {
    let Some(max) = effective_max_load_per_cpu(gate.cost, gate.max_load_per_cpu) else {
        return false;
    };
    !load_wait_bound(gate).is_zero() && host.sample().is_some_and(|sample| sample.per_cpu() > max)
}

pub(crate) fn admit(
    gate_name: &str,
    max_load_per_cpu: Option<f64>,
    bound: Duration,
    host: &dyn AdmissionHost,
    progress: &dyn GateProgressSink,
) -> Admission {
    let Some(max) = max_load_per_cpu else {
        return Admission::NotApplicable;
    };
    if bound.is_zero() {
        return Admission::NotApplicable;
    }
    let mut waited = Duration::ZERO;
    let mut next_report = Duration::ZERO;
    loop {
        let Some(sample) = host.sample() else {
            if !waited.is_zero() {
                progress.report(&format!(
                    "gate {gate_name} host load became unreadable after {}s; running now",
                    waited.as_secs()
                ));
            }
            return Admission::Unmeasured;
        };
        if sample.per_cpu() <= max {
            if !waited.is_zero() {
                progress.report(&format!(
                    "gate {gate_name} admitted after {}s waiting for host load: {}",
                    waited.as_secs(),
                    describe(sample, max)
                ));
            }
            return Admission::Admitted { waited };
        }
        if progress.early_verification_cancelled().is_some() || waited >= bound {
            progress.report(&format!(
                "gate {gate_name} host load wait bound of {}s reached ({}); deferring without starting the gate",
                bound.as_secs(),
                describe(sample, max)
            ));
            return Admission::BoundReached {
                waited,
                last: sample,
                threshold: max,
            };
        }
        if waited >= next_report {
            progress.report(&format!(
                "gate {gate_name} waiting for host load: {} (waited {}s of {}s)",
                describe(sample, max),
                waited.as_secs(),
                bound.as_secs()
            ));
            next_report = waited + REPORT_INTERVAL;
        }
        let step = POLL_INTERVAL.min(bound - waited);
        host.sleep(step);
        waited += step;
    }
}

pub(crate) fn describe(sample: LoadSample, max: f64) -> String {
    format!("{}, max {:.2}", describe_load(sample), max)
}

pub(crate) fn describe_load(sample: LoadSample) -> String {
    format!(
        "load 1m {:.1}/{} cpus = {:.2} per cpu",
        sample.load_1m,
        sample.cpus,
        sample.per_cpu()
    )
}
