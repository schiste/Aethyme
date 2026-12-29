//! Admitting work under memory pressure.

use super::*;

/// The host signal a capacity requirement asks admission to follow.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CapacityPressure {
    /// Kernel memory pressure: macOS `kern.memorystatus_vm_pressure_level`,
    /// Linux memory PSI.
    Memory,
}

/// Host memory pressure as capacity admission reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum MemoryAdmission {
    Normal,
    Warning,
    Critical,
    /// Almost no memory is available: even an empty pool admits nothing.
    Exhausted,
}

impl MemoryAdmission {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Warning => "warning",
            Self::Critical => "critical",
            Self::Exhausted => "exhausted",
        }
    }

    pub(crate) fn from_sample(sample: crate::gc::unattended_pacing::PressureSample) -> Self {
        if sample.memory_elevated == Some(true) {
            Self::Critical
        } else if sample.memory_warning == Some(true) {
            Self::Warning
        } else {
            Self::Normal
        }
    }
}

/// The units of a pressure-following pool that admission may fill at this
/// pressure: the declared limit when normal, half of it (rounded up) at
/// warning, one unit at critical. [`plan_allocations`] also admits any request
/// into a pool nobody holds, so pressure slows work down to one holder at a
/// time. Only exhausted memory admits nothing: a waiting request then starts
/// as soon as some memory is back.
pub(crate) fn pressure_adjusted_limit(limit: u32, memory: MemoryAdmission) -> u32 {
    match memory {
        MemoryAdmission::Normal => limit,
        MemoryAdmission::Warning => limit.div_ceil(2).max(1),
        MemoryAdmission::Critical => 1,
        MemoryAdmission::Exhausted => 0,
    }
}

thread_local! {
    /// Test seam: a scripted reading instead of the host's.
    pub(crate) static MEMORY_ADMISSION_OVERRIDE: std::cell::Cell<Option<MemoryAdmission>> =
        const { std::cell::Cell::new(None) };
}

/// Read host memory pressure once, only for a request that asked to follow
/// it: every other request plans without the system call.
pub(crate) fn memory_admission_for(request: &HostResourceRequest) -> MemoryAdmission {
    let follows_memory = request.resources.iter().any(|requirement| {
        matches!(
            requirement.resource,
            HostResourceKind::Capacity {
                pressure: Some(CapacityPressure::Memory),
                ..
            }
        )
    });
    if !follows_memory {
        return MemoryAdmission::Normal;
    }
    if let Some(scripted) = MEMORY_ADMISSION_OVERRIDE.with(std::cell::Cell::get) {
        return scripted;
    }
    use crate::gc::unattended_pacing::PressureSignal as _;
    MemoryAdmission::from_sample(crate::gc::unattended_pacing::SystemPressure::new().sample()).max(
        MemoryAdmission::from_available(crate::memory_guard::available_pct()),
    )
}
