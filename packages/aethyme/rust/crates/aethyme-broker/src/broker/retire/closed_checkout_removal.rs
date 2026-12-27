//! Retiring one closed checkout, and warning about MCP references to it.

use super::*;

impl Broker {
    /// Retire the checkout of the closed session `session_id`, judged with
    /// the evidence of `run`. See the module documentation for the rules.
    pub(crate) fn retire_closed_checkout(
        &mut self,
        session_id: i64,
        run: &mut RetireRun,
    ) -> Result<RetireOutcome, BrokerOpError> {
        let _span = crate::phase_telemetry::span("checkout_retirement_judge");
        let _lane = RetirementLaneScope::enter();
        run.keep_detail = None;
        let keep = |code: &'static str| {
            let kept = RetireOutcome::Kept(code);
            crate::phase_telemetry::add(kept.counter(), std::time::Duration::ZERO);
            Ok(kept)
        };
        // One judgement at a time on this volume, host-wide, when the run
        // asks for it: waited for until the run's deadline.
        let volume_turn = match run.volume_turn.clone() {
            Some(path) => {
                let wait = crate::phase_telemetry::span("checkout_retirement_volume_turn_wait");
                let turn = lane::take_volume_turn(&path, run.deadline);
                drop(wait);
                match turn {
                    Ok(Some(turn)) => Some(turn),
                    Ok(None) => {
                        crate::phase_telemetry::add(
                            "checkout_retirement_volume_turn_unavailable",
                            std::time::Duration::ZERO,
                        );
                        return keep("volume_turn_unavailable");
                    }
                    Err(_) => return keep("volume_turn_error"),
                }
            }
            None => None,
        };
        let _turn_held = volume_turn
            .as_ref()
            .map(|_| crate::phase_telemetry::span("checkout_retirement_volume_turn_held"));
        let outcome = self.retire_closed_checkout_inner(session_id, run)?;
        crate::phase_telemetry::add(outcome.counter(), std::time::Duration::ZERO);
        // Why `finish` left this checkout, when it said: carried into the
        // remembered keep's detail, so a keep is never judged blind of it.
        let finish_keep = self.finish_keep(session_id);
        if finish_keep.is_some() {
            crate::phase_telemetry::add(
                "checkout_retirement_judged_after_finish_keep",
                std::time::Duration::ZERO,
            );
        }
        match outcome {
            RetireOutcome::Kept(code) if remembered_keep(code) => {
                if let Ok(session) = self.store_ref().session(session_id) {
                    let detail = match (run.keep_detail.take(), finish_keep) {
                        (detail, None) => detail,
                        (Some(detail), Some(keep)) => {
                            Some(format!("{detail} (finish kept it: {})", keep.reason))
                        }
                        (None, Some(keep)) => Some(format!("finish kept it: {}", keep.reason)),
                    };
                    self.remember_keep(&session, code, detail);
                }
            }
            RetireOutcome::Kept(_) => {}
            RetireOutcome::RetiredClean | RetireOutcome::RetiredForced => {
                self.warn_mcp_config_references(session_id);
                self.forget_keep(session_id);
                if finish_keep.is_some() {
                    crate::warn_unrecorded(
                        "forget why finish kept a retired checkout",
                        self.update_meta_json(
                            FINISH_KEEPS_KEY,
                            |stored: &mut std::collections::BTreeMap<i64, FinishKeep>| {
                                stored.remove(&session_id);
                            },
                        ),
                    );
                }
                self.mark_session_in_set(CHECKOUT_RETIREMENT_TOO_LARGE_KEY, session_id, false);
                self.mark_session_in_set(CHECKOUT_RETIREMENT_IN_PROGRESS_KEY, session_id, false);
            }
        }
        Ok(outcome)
    }

    /// Warn, once per retired checkout, about every MCP config entry that
    /// pointed into it. Retirement already happened and is never blocked by
    /// this: the entry is what the user must repair, and agents that loaded
    /// it must be restarted (Codex has no MCP reload).
    fn warn_mcp_config_references(&self, session_id: i64) {
        let Ok(session) = self.store_ref().session(session_id) else {
            return;
        };
        let worktree = PathBuf::from(&session.worktree_path);
        let references = self
            .mcp_config_findings()
            .into_iter()
            .filter(|finding| Path::new(&finding.path).starts_with(&worktree));
        for finding in references {
            crate::phase_telemetry::add(
                "checkout_retirement_mcp_config_reference",
                std::time::Duration::ZERO,
            );
            eprintln!(
                "warning: retired session {session_id}'s checkout, which MCP server {} in {} still references ({} {}); repair that entry and restart the agents that loaded it",
                finding.server, finding.config_file, finding.field, finding.path
            );
        }
    }
}
