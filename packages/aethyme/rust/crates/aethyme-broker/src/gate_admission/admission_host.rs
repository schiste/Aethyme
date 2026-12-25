//! The host admission reads load from.

use super::*;

/// Where admission reads the load and how it waits. Production reads the
/// kernel and sleeps; tests inject a scripted load and a virtual clock, so no
/// test depends on the real host's load.
pub(crate) trait AdmissionHost {
    fn sample(&self) -> Option<LoadSample>;
    fn sleep(&self, duration: Duration);
}

pub(crate) struct SystemAdmissionHost;

impl AdmissionHost for SystemAdmissionHost {
    fn sample(&self) -> Option<LoadSample> {
        Some(LoadSample {
            load_1m: crate::gates::load_average_1m()?,
            cpus: crate::gates::logical_cpu_count()?,
        })
    }

    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}
