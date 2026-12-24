use super::*;

impl Hub {
    pub(super) fn audit(&self, upstream: &Upstream, outcome: &str, reason: Option<&str>) {
        let Some(directory) = &self.config.events_dir else {
            return;
        };
        crate::warn_unrecorded(
            "record an MCP hub event",
            telemetry::append(
                directory,
                &Event {
                    at_ms: telemetry::now_ms(),
                    command: "hub".into(),
                    name: upstream.spec.name.clone(),
                    outcome: outcome.into(),
                    reason: reason.map(str::to_string),
                    copy: None,
                    key: Some(upstream.key_short.clone()),
                    phases_ms: BTreeMap::new(),
                    shadowed: false,
                    fallback: false,
                    warnings: Vec::new(),
                },
            ),
        );
    }

    /// Refuse an attach before any upstream is involved: tell the client,
    /// count the reason (`status` shows `refusals`) and leave one audit event
    /// in `events.jsonl`. The name is the client's claim, kept short.
    pub(super) fn refuse_attach(&self, stream: &mut UnixStream, name: &str, reason: &str) {
        crate::warn_unrecorded(
            "refuse an MCP hub attach",
            stream.write_all(&hello_reply(false, Some(reason))),
        );
        *lock(&self.state)
            .refusals
            .entry(reason.to_string())
            .or_default() += 1;
        let Some(directory) = &self.config.events_dir else {
            return;
        };
        crate::warn_unrecorded(
            "record an MCP hub refusal",
            telemetry::append(
                directory,
                &Event {
                    at_ms: telemetry::now_ms(),
                    command: "hub".into(),
                    name: name.chars().filter(|c| !c.is_control()).take(64).collect(),
                    outcome: "refused".into(),
                    reason: Some(reason.to_string()),
                    copy: None,
                    key: None,
                    phases_ms: BTreeMap::new(),
                    shadowed: false,
                    fallback: false,
                    warnings: Vec::new(),
                },
            ),
        );
    }

    pub(super) fn count(&self, key: &str, update: impl FnOnce(&mut KeyCounters)) {
        let mut state = lock(&self.state);
        update(state.counters.entry(key.to_string()).or_default());
    }

    pub(super) fn fallback(&self, key: &str, name: &str, reason: &str) {
        self.count(key, |counters| {
            counters.name = name.to_string();
            *counters.fallbacks.entry(reason.to_string()).or_default() += 1;
        });
    }
}
