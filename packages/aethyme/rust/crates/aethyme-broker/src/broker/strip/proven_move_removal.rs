//! Proving candidates under the claim and moving them to the trash.

use super::*;

impl Broker {
    /// Prove `candidates` of `worktree` (all at once, see
    /// [`prove_strippable_all`]) and rename each proved one into `pool`'s
    /// trash for `session_id`, until `deadline`, counting every refusal in
    /// `report`. The caller holds the lifecycle claim and has checked the
    /// checkout-level preconditions. Returns the relative paths moved.
    pub(in super::super) fn prove_and_move(
        &self,
        target: StripTarget<'_>,
        candidates: &[StripCandidate],
        deadline: Instant,
        venv_markers: &[String],
        report: &mut CheckoutStripReport,
    ) -> Vec<String> {
        let StripTarget {
            session_id,
            worktree,
            pool,
        } = target;
        let prove_started = Instant::now();
        let verdicts = prove_strippable_all(worktree, candidates, deadline, venv_markers);
        report.prove_ms = report.prove_ms.saturating_add(elapsed_ms(prove_started));
        self.move_proven(
            StripTarget {
                session_id,
                worktree,
                pool,
            },
            candidates,
            verdicts,
            deadline,
            venv_markers,
            report,
        )
    }

    /// The moving half of [`Self::prove_and_move`]: note each refused
    /// verdict and move each proved candidate into the trash, in order.
    /// Returns the relative paths moved.
    pub(in super::super) fn move_proven(
        &self,
        target: StripTarget<'_>,
        candidates: &[StripCandidate],
        verdicts: Vec<Result<(), &'static str>>,
        deadline: Instant,
        venv_markers: &[String],
        report: &mut CheckoutStripReport,
    ) -> Vec<String> {
        let StripTarget {
            session_id,
            worktree,
            pool,
        } = target;
        let mut stripped = Vec::new();
        for (candidate, verdict) in candidates.iter().zip(verdicts) {
            if let Err(code) = verdict {
                note_refusal(report, code);
                // Name what kept an environment, so its owner can declare a
                // marker their own tooling writes (names only).
                if code == "unexpected_content" && candidate.kind == StripKind::Venv {
                    for name in
                        venv_unexpected_names(&worktree.join(&candidate.relative), venv_markers)
                            .unwrap_or_default()
                    {
                        if report.venv_unexpected.len() >= VENV_UNEXPECTED_NAMES_MAX {
                            break;
                        }
                        report
                            .venv_unexpected
                            .insert(name.chars().take(REPORTED_NAME_MAX).collect());
                    }
                }
                continue;
            }
            if Instant::now() >= deadline {
                note_refusal(report, "deadline");
                break;
            }
            let _move_span = crate::phase_telemetry::span("checkout_strip_move");
            let move_started = Instant::now();
            #[cfg(test)]
            let injected = FAIL_MOVE_FOR_TEST
                .with(|cell| cell.borrow().as_deref() == Some(candidate.relative.as_str()));
            #[cfg(not(test))]
            let injected = false;
            let moved = if injected {
                Err(crate::checkout_trash::StripMoveRefusal::Failed(
                    crate::checkout_trash::StripMoveFailure {
                        step: crate::checkout_trash::StripMoveStep::Rename,
                        cause: "denied",
                        message: "failure injected by the test".into(),
                    },
                ))
            } else {
                crate::checkout_trash::move_directory_to_trash(
                    pool,
                    worktree,
                    &candidate.relative,
                    session_id,
                    &mut |trash_dir, entry, row| {
                        self.record_checkout_trash_row_cause(trash_dir, entry, row)
                    },
                )
            };
            report.move_ms = report.move_ms.saturating_add(elapsed_ms(move_started));
            match moved {
                Ok(moved) => {
                    crate::warn_unrecorded(
                        "confirm a stripped directory's trash entry",
                        self.record_checkout_trash_row(&moved.trash_dir, &moved.entry, moved.row),
                    );
                    stripped.push(candidate.relative.clone());
                    crate::phase_telemetry::add(
                        "checkout_strip_stripped_directory",
                        Duration::ZERO,
                    );
                    crate::phase_telemetry::add(candidate.kind.stripped_counter(), Duration::ZERO);
                }
                Err(crate::checkout_trash::StripMoveRefusal::NotARealDirectory(_)) => {
                    note_refusal(report, "not_a_real_directory");
                }
                Err(crate::checkout_trash::StripMoveRefusal::CrossesDevice) => {
                    note_refusal(report, "crosses_device");
                }
                Err(crate::checkout_trash::StripMoveRefusal::Failed(failure)) => {
                    note_refusal(report, "move_failed");
                    note_move_failure(report, &failure);
                }
            }
        }
        stripped
    }
}
