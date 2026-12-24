use super::*;

pub(super) struct Recorder {
    pub(super) name: String,
    pub(super) phases: std::collections::BTreeMap<String, u64>,
    pub(super) started: Instant,
    pub(super) shadowed: bool,
    pub(super) warnings: Vec<String>,
}

impl Recorder {
    pub(super) fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            phases: Default::default(),
            started: Instant::now(),
            shadowed: false,
            warnings: Vec::new(),
        }
    }

    pub(super) fn record(
        &self,
        outcome: &str,
        reason: Option<&str>,
        plan: Option<&Plan>,
        fallback: bool,
    ) {
        let Some(directory) = super::super::host_directory() else {
            return;
        };
        let mut phases = self.phases.clone();
        phases.insert(
            "connect_total".into(),
            u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX),
        );
        let event = Event {
            at_ms: telemetry::now_ms(),
            command: "connect".into(),
            name: self.name.clone(),
            outcome: outcome.into(),
            reason: reason.map(str::to_string),
            copy: plan.map(|plan| plan.copy.kind.as_str().to_string()),
            key: plan.map(|plan| plan.key_short.clone()),
            phases_ms: phases,
            shadowed: self.shadowed,
            fallback,
            warnings: self.warnings.clone(),
        };
        crate::warn_unrecorded(
            "record the MCP connect event",
            telemetry::append(&directory, &event),
        );
    }
}
