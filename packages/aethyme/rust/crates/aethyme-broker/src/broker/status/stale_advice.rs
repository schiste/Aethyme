//! Advice on stale sessions and the abandonment lane.

use super::*;

impl Broker {
    /// `sessions.stale-backlog`, `sessions.closing-soon` and
    /// `sessions.process-table-denied`, from what the abandonment window's
    /// per-class gate and the retirement passes last recorded. Three meta
    /// reads; nothing is judged here.
    pub(in super::super) fn push_stale_session_advice(&self, view: &mut StatusView, now_ms: i64) {
        use crate::stale_session_policy as stale;
        let open = view
            .agents
            .iter()
            .filter(|agent| {
                !agent.derived_status.is_closed()
                    && agent.session.cleanup_state == crate::SessionCleanupState::Open
            })
            .map(|agent| agent.session.id)
            .collect::<std::collections::BTreeSet<_>>();
        let policy = stale::StaleSessionPolicy::load(self.main_root()).unwrap_or_default();
        let mut by_class = std::collections::BTreeMap::<stale::StaleWorkClass, Vec<i64>>::new();
        let mut closing_soon = Vec::new();
        for (session_id, record) in stale::read_class_records(self.store_ref()) {
            if !open.contains(&session_id) {
                continue;
            }
            by_class.entry(record.class).or_default().push(session_id);
            if record.class.holds_work()
                && policy.notice_ms > 0
                && record.due_at_ms > now_ms
                && record.due_at_ms.saturating_sub(policy.notice_ms) <= now_ms
            {
                closing_soon.push((session_id, record));
            }
        }
        let count = |class: stale::StaleWorkClass| by_class.get(&class).map_or(0, Vec::len);
        let landed = count(stale::StaleWorkClass::Landed);
        let pushed = count(stale::StaleWorkClass::PushedUnmerged);
        let unpushed = count(stale::StaleWorkClass::Unpushed);
        if landed + pushed + unpushed > 0 {
            let mut evidence = Vec::new();
            for (class, sessions) in &by_class {
                let hours = policy.window_ms(*class) / 3_600_000;
                let mut ids = sessions
                    .iter()
                    .take(10)
                    .map(|id| id.to_string())
                    .collect::<Vec<_>>();
                if sessions.len() > ids.len() {
                    ids.push(format!("and {} more", sessions.len() - ids.len()));
                }
                evidence.push(format!(
                    "{}: {} session(s), closed after {hours} h idle once no live or unknown \
                     holder remains (sessions {})",
                    class.code(),
                    sessions.len(),
                    ids.join(", ")
                ));
            }
            view.advice.push(StatusAdvice {
                id: "sessions.stale-backlog",
                severity: StatusAdviceSeverity::Notice,
                reason: "stale sessions past the abandonment window close once their holder is gone and they have been idle for the window of what closing would put at risk ([cleanup] stale_landed_close_after_hours, stale_pushed_close_after_hours, stale_unpushed_close_after_hours); the shared background worker judges them, and closing deletes nothing",
                summary: format!(
                    "{} stale session(s) past the abandonment window: {landed} landed, {pushed} pushed but unmerged, {unpushed} with unpushed or uncommitted work",
                    landed + pushed + unpushed
                ),
                session_id: None,
                queue_entry_id: None,
                evidence,
                commands: vec!["aethyme broker status --full --json".into()],
            });
        }
        if let Some((first, _)) = closing_soon.first() {
            let first = *first;
            view.advice.push(StatusAdvice {
                id: "sessions.closing-soon",
                severity: StatusAdviceSeverity::Notice,
                reason: "these sessions hold pushed or unpushed work and close automatically within the notice period unless they become active; each has a broker note saying so. Any broker command for the session, or a commit in its checkout, resets the idle clock; committed work stays on its branch and anything uncommitted is archived before the checkout is retired",
                summary: format!(
                    "{} session(s) with work close automatically within {} h",
                    closing_soon.len(),
                    policy.notice_ms / 3_600_000
                ),
                session_id: Some(first),
                queue_entry_id: None,
                evidence: closing_soon
                    .iter()
                    .take(20)
                    .map(|(session_id, record)| {
                        format!(
                            "session {session_id}: {}, closes in about {} h",
                            record.class.code(),
                            record.due_at_ms.saturating_sub(now_ms) / 3_600_000
                        )
                    })
                    .collect(),
                commands: vec![format!("aethyme broker status --session {first} --json")],
            });
        }
        if let Some(denied_at) = stale::process_table_denied_since(self.store_ref(), now_ms) {
            view.advice.push(StatusAdvice {
                id: "sessions.process-table-denied",
                severity: StatusAdviceSeverity::Warning,
                reason: "every session-retirement pass since then was refused the process listing (a background worker started from a sandboxed caller inherits its sandbox), so no holder could be judged: those sessions are deferred, not closed and not kept, until a pass that can list processes runs, such as one started by a broker command outside the sandbox or the managed GC sweep",
                summary: "no session-retirement pass could list processes; stale sessions wait for one that can".into(),
                session_id: None,
                queue_entry_id: None,
                evidence: vec![format!(
                    "last refused at (ms since epoch): {denied_at}; no complete listing since"
                )],
                commands: Vec::new(),
            });
        }
        // Sessions past the abandonment window read as abandoned to the
        // agents view, yet they are still open in the store: those are the
        // ones these advices are about.
        let not_closed = view
            .agents
            .iter()
            .filter(|agent| agent.session.cleanup_state == crate::SessionCleanupState::Open)
            .map(|agent| agent.session.id)
            .collect::<std::collections::BTreeSet<_>>();
        self.push_abandonment_lane_advice(view, &not_closed, now_ms);
    }

    /// Why open sessions past the abandonment window stay open (each one's
    /// last keep reason), whether the lane has judged anything recently while
    /// sessions are due, and a retention policy that cannot be read, which
    /// disables the lane.
    fn push_abandonment_lane_advice(
        &self,
        view: &mut StatusView,
        open: &std::collections::BTreeSet<i64>,
        now_ms: i64,
    ) {
        use crate::stale_session_policy as stale;
        let _span = crate::phase_telemetry::span("status_abandonment_lane_advice");
        if let Err(error) = crate::load_retention_policy(self.main_root()) {
            view.advice.push(StatusAdvice {
                id: "retention.invalid",
                severity: StatusAdviceSeverity::Warning,
                reason: "a retention policy that cannot be read disables every automatic session close, including the abandonment window (`session_abandoned_after_hours` takes whole hours: `1`, never `0.5` or `\"1\"`)",
                summary: format!(
                    ".aethyme/broker.toml [retention] cannot be read, so abandoned sessions are never closed: {error}"
                ),
                session_id: None,
                queue_entry_id: None,
                evidence: vec![error.to_string()],
                commands: Vec::new(),
            });
        }
        let mut held = std::collections::BTreeMap::<String, Vec<i64>>::new();
        for (session_id, keep) in stale::read_keep_records(self.store_ref()) {
            if open.contains(&session_id) {
                held.entry(keep.reason).or_default().push(session_id);
            }
        }
        if !held.is_empty() {
            let mut by_count = held.iter().collect::<Vec<_>>();
            by_count
                .sort_by(|left, right| right.1.len().cmp(&left.1.len()).then(left.0.cmp(right.0)));
            let total: usize = held.values().map(Vec::len).sum();
            view.advice.push(StatusAdvice {
                id: "sessions.abandonment-held",
                severity: StatusAdviceSeverity::Info,
                reason: "each open session's last abandonment judgement kept it for this reason; the lane judges it again on its next pass",
                summary: format!(
                    "{total} session(s) past the abandonment window are held: {}",
                    by_count
                        .iter()
                        .map(|(reason, sessions)| format!("{} by {reason}", sessions.len()))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                session_id: by_count.first().and_then(|(_, sessions)| sessions.first().copied()),
                queue_entry_id: None,
                evidence: by_count
                    .iter()
                    .take(20)
                    .map(|(reason, sessions)| {
                        format!(
                            "{reason}: session(s) {}",
                            sessions
                                .iter()
                                .take(10)
                                .map(i64::to_string)
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    })
                    .collect(),
                commands: Vec::new(),
            });
        }
        // The idle rule's own reading, in place of a waiting period: of the
        // sessions it closed early in the last day, how many were resumed
        // within a day (they were still wanted).
        let recent = |key: &str| {
            stale::read_checkout_times(self.store_ref(), key)
                .into_iter()
                .filter(|(_, at)| now_ms.saturating_sub(*at) < stale::EARLY_RESUME_WINDOW_MS)
                .map(|(checkout, _)| checkout)
                .collect::<Vec<_>>()
        };
        let early_closed = recent(stale::EARLY_CLOSED_META_KEY);
        let early_resumed = recent(stale::EARLY_RESUMED_META_KEY);
        crate::phase_telemetry::attach(
            "session_abandonment_early_close_24h",
            serde_json::json!({
                "closed": early_closed.len(),
                "resumed_within_24h": early_resumed.len(),
            }),
        );
        if !early_resumed.is_empty() {
            view.advice.push(StatusAdvice {
                id: "sessions.early-close-resumed",
                severity: StatusAdviceSeverity::Warning,
                reason: "a session the idle rule closed early (nothing on it could be lost) was resumed within a day: the agent still wanted it, so the abandonment window may be too short for this repository",
                summary: format!(
                    "{} of {} session(s) closed early in the last 24 h were resumed within 24 h of the close",
                    early_resumed.len(),
                    early_closed.len().max(early_resumed.len())
                ),
                session_id: None,
                queue_entry_id: None,
                evidence: early_resumed
                    .iter()
                    .take(20)
                    .map(|checkout| format!("resumed checkout: {checkout}"))
                    .collect(),
                commands: Vec::new(),
            });
        }
        let window_ms = self.abandonment_window_ms();
        let last_judged = stale::abandonment_last_judged_at(self.store_ref());
        let age_ms = last_judged.map(|at| now_ms.saturating_sub(at));
        crate::phase_telemetry::attach(
            "abandonment_lane_last_judged_age_ms",
            age_ms.map_or(serde_json::Value::Null, serde_json::Value::from),
        );
        if window_ms <= 0 {
            return;
        }
        let due = view
            .agents
            .iter()
            .filter(|agent| open.contains(&agent.session.id))
            .filter(|agent| now_ms.saturating_sub(agent.session.last_activity_at) > window_ms)
            .count();
        let stalled = age_ms.is_none_or(|age| age > stale::ABANDONMENT_LANE_IDLE_ADVICE_MS);
        if due > 0 && stalled {
            view.advice.push(StatusAdvice {
                id: "sessions.abandonment-lane-idle",
                severity: StatusAdviceSeverity::Warning,
                reason: "sessions are idle past the abandonment window but the lane has judged none for over an hour: it may be stopped (a refused process listing, a busy lock) or starved of time",
                summary: format!(
                    "{due} session(s) are past the abandonment window and the lane last judged one {}",
                    age_ms.map_or_else(
                        || "never".to_string(),
                        |age| format!("{} min ago", age / 60_000)
                    )
                ),
                session_id: None,
                queue_entry_id: None,
                evidence: vec![format!(
                    "last judged at (ms since epoch): {}",
                    last_judged.map_or_else(|| "never".to_string(), |at| at.to_string())
                )],
                commands: vec!["aethyme broker status --full --json".into()],
            });
        }
    }
}
