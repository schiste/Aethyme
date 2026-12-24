use super::*;

impl Shared {
    pub(super) fn event(
        &self,
        name: &str,
        outcome: &str,
        reason: Option<&str>,
        phases: BTreeMap<String, u64>,
        throttled: bool,
    ) {
        let Some(directory) = &self.config.mcp_directory else {
            return;
        };
        if throttled {
            let key = format!("{name}:{outcome}:{}", reason.unwrap_or_default());
            let mut last = lock(&self.throttle);
            let now = Instant::now();
            if last
                .get(&key)
                .is_some_and(|at| now.duration_since(*at) < EVENT_THROTTLE)
            {
                return;
            }
            // Only entries still inside the window can throttle anything.
            last.retain(|_, at| now.duration_since(*at) < EVENT_THROTTLE);
            last.insert(key, now);
        }
        let event = Event {
            at_ms: telemetry::now_ms(),
            command: "front-door".into(),
            name: name.to_string(),
            outcome: outcome.to_string(),
            reason: reason.map(str::to_string),
            copy: None,
            key: None,
            phases_ms: phases,
            shadowed: false,
            fallback: false,
            warnings: Vec::new(),
        };
        crate::warn_unrecorded(
            "record a front-door event",
            telemetry::append(directory, &event),
        );
    }
}
