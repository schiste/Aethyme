//! Admitting queued verifications into one batch.

use super::*;

impl Broker {
    #[allow(clippy::too_many_arguments)]
    pub(in super::super) fn admit_queued_verification(
        &mut self,
        main: &Path,
        root_plan: &crate::WorktreeRootPlan,
        entry: &MergeQueueEntry,
        base: &str,
        paths: &[String],
        coordinator: Option<i64>,
        cache: crate::gates::CachePolicy,
        progress: Option<&crate::submit_progress::SubmitProgress>,
    ) -> Result<QueuedAdmission, BrokerOpError> {
        let report_wait = |waited| {
            if let Some(progress) = progress {
                progress.report_slot_wait(main, waited);
            }
        };
        let acquire_single = || {
            let mut report = report_wait;
            crate::verification::ExactTreeVerificationSlot::acquire_pooled_reporting_with_worktree_root_plan(
                main,
                MERGE_VERIFICATION_NAMESPACE,
                MERGE_VERIFICATION_SLOTS,
                root_plan,
                crate::gates::heartbeat_interval(),
                &mut report,
            ).map(QueuedAdmission::Single)
        };
        let Some(coordinator) = coordinator else {
            return acquire_single();
        };
        let mut ticket = None;
        let mut attempted = false;
        let mut slot = crate::verification::ExactTreeVerificationSlot::acquire_pooled_until(
            main,
            MERGE_VERIFICATION_NAMESPACE,
            MERGE_VERIFICATION_SLOTS,
            root_plan,
            crate::gates::heartbeat_interval(),
            &mut |waited, report| {
                if report {
                    report_wait(waited);
                }
                if !std::mem::replace(&mut attempted, true) {
                    let _phase = crate::phase_telemetry::span("submit_queued_batch_register");
                    let member = BatchMember {
                        session_id: entry.session_id,
                        head: entry.head_commit.clone(),
                    };
                    // This probe runs only after every slot is observed busy.
                    if GitRepo::discover(main).is_ok_and(|repo| {
                        self.batch_is_current(&repo, base, std::slice::from_ref(&member))
                            .unwrap_or(false)
                    }) {
                        ticket = queue::Ticket::enqueue(
                            main,
                            coordinator,
                            member,
                            base,
                            paths,
                            matches!(cache, crate::gates::CachePolicy::Bypass),
                        );
                    }
                }
                match ticket.as_ref().map(queue::Ticket::has_claim).transpose() {
                    Ok(claimed) => claimed.unwrap_or(false),
                    Err(_) => {
                        drop(ticket.take());
                        false
                    }
                }
            },
        )?;
        let ready_cutoff = crate::file_lock::host_monotonic_ns();
        let Some(ticket) = ticket else {
            return Ok(QueuedAdmission::Single(
                slot.expect("no ticket can redirect"),
            ));
        };
        let admission = if slot.is_some() {
            let _phase = crate::phase_telemetry::span("submit_queued_batch_claim");
            ticket.admit(ready_cutoff)
        } else {
            Ok(queue::Admission::Follower)
        };
        match admission {
            Ok(queue::Admission::Leader(request)) if ticket.claim_is_live() => {
                let members = request.members.len();
                if let Some(progress) = progress {
                    progress.phase(crate::submit_progress::PHASE_VERIFYING);
                }
                let verified = self.verify_batch_in_slot(
                    coordinator,
                    request,
                    cache,
                    Some(QueuedBatchExecution {
                        slot: &mut slot,
                        verifier: entry.session_id,
                        progress,
                    }),
                );
                if verified.is_err()
                    && let Some(slot) = slot.as_mut()
                {
                    slot.cleanup();
                }
                let receipt = match verified {
                    Ok(result) => {
                        crate::phase_telemetry::attach(
                            "batch_verification",
                            result.metric_details(),
                        );
                        match (result.state, result.candidate, result.tree) {
                            ("verified", Some(candidate), Some(tree)) => Some(QueuedBatchReceipt {
                                coordinator,
                                verifier: entry.session_id,
                                base: result.base,
                                members: result.members,
                                candidate,
                                tree,
                                gates: serde_json::to_value(result.gates)
                                    .expect("a gate outcome serializes to JSON"),
                            }),
                            _ => None,
                        }
                    }
                    Err(_) => None,
                };
                let _phase = crate::phase_telemetry::span("submit_queued_batch_handoff");
                let receipt = receipt
                    .filter(|receipt| self.queued_receipt_is_current(coordinator, entry, receipt));
                let receipt = ticket.complete(receipt).ok().flatten();
                record_queued_batch(
                    "leader",
                    if receipt.is_some() {
                        "verified"
                    } else {
                        "fallback"
                    },
                    Some(members),
                );
                if let Some(receipt) = receipt {
                    return Ok(QueuedAdmission::Verified(receipt));
                }
            }
            Ok(queue::Admission::Follower) => {
                drop(slot);
                if let Some(progress) = progress {
                    progress.phase("waiting for shared verification");
                }
                // The leader verifies against the base's gate policy; follow
                // it for as long as that policy lets one verification take.
                let gates = GitRepo::discover(main)
                    .ok()
                    .and_then(|repo| crate::gates::load_gates_at_commit(&repo, base).ok())
                    .map(|(_, gates)| gates);
                let deadline = queue::follow_deadline(gates.as_deref());
                let phase = crate::phase_telemetry::span("submit_queued_batch_follow");
                if let Some(receipt) = ticket.follow(deadline)
                    && self.queued_receipt_is_current(coordinator, entry, &receipt)
                {
                    record_queued_batch("follower", "verified", Some(receipt.members.len()));
                    return Ok(QueuedAdmission::Verified(receipt));
                }
                record_queued_batch("follower", "fallback", None);
                drop(phase);
                drop(ticket);
                if let Some(progress) = progress {
                    progress.phase(crate::submit_progress::PHASE_WAITING_FOR_SLOT);
                }
                return acquire_single();
            }
            Ok(queue::Admission::Single) => record_queued_batch("single", "no_cohort", None),
            _ => record_queued_batch("single", "fallback", None),
        }
        match slot {
            Some(slot) => Ok(QueuedAdmission::Single(slot)),
            // The leader's gates gave the slot back and did not get one again.
            None => {
                if let Some(progress) = progress {
                    progress.phase(crate::submit_progress::PHASE_WAITING_FOR_SLOT);
                }
                acquire_single()
            }
        }
    }

    fn queued_receipt_is_current(
        &self,
        coordinator: i64,
        entry: &MergeQueueEntry,
        receipt: &QueuedBatchReceipt,
    ) -> bool {
        let Ok(repo) = GitRepo::discover(&self.main_root_path()) else {
            return false;
        };
        receipt.coordinator == coordinator
            && receipt.base == entry.base_commit
            && receipt.members.iter().any(|member| {
                member.session_id == entry.session_id && member.head == entry.head_commit
            })
            && object_id(&receipt.candidate)
            && repo
                .commit_shapes(std::slice::from_ref(&receipt.candidate))
                .is_ok_and(|shapes| {
                    shapes.get(&receipt.candidate).is_some_and(|shape| {
                        shape.tree == receipt.tree
                            && shape.parents.iter().eq(std::iter::once(&receipt.base)
                                .chain(receipt.members.iter().map(|member| &member.head)))
                    })
                })
            && self
                .batch_is_current(&repo, &receipt.base, &receipt.members)
                .unwrap_or(false)
    }
}

fn record_queued_batch(role: &'static str, outcome: &'static str, members: Option<usize>) {
    crate::phase_telemetry::attach(
        "queued_batch",
        serde_json::json!({
            "role": role,
            "outcome": outcome,
            "members": members,
        }),
    );
}
