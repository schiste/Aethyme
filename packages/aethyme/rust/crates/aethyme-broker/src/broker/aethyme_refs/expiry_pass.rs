//! One expiry pass, its cursor and its gate on deleting.

use super::*;

impl crate::Broker {
    /// One pass of the `aethyme_refs` rule with the production limits.
    pub(crate) fn expire_aethyme_refs(&self) -> (AethymeRefsReport, i64) {
        self.expire_aethyme_refs_with(Limits::PRODUCTION, Instant::now() + PASS_BUDGET)
    }

    /// [`Self::expire_aethyme_refs`] with explicit limits and deadline.
    pub(crate) fn expire_aethyme_refs_with(
        &self,
        limits: Limits,
        deadline: Instant,
    ) -> (AethymeRefsReport, i64) {
        let _span = crate::phase_telemetry::span("ref_backlog_aethyme_pass");
        let mut report = AethymeRefsReport::default();
        report.rule.ran = true;
        let root = self.main_root().to_path_buf();
        let mut cursor = self.aethyme_cursor();
        let now = limits.now_ms.unwrap_or_else(crate::clock::epoch_ms);
        let mut sessions = Sessions::new(self);

        let listed = {
            let _span = crate::phase_telemetry::span("ref_backlog_aethyme_list");
            list_refs(&root)
        };
        let Ok(mut refs) = listed else {
            report.rule.skip("listing_failed");
            report.cursor = cursor;
            return (report, RETRY_GAP_MS);
        };
        let snapshot_sessions = refs
            .iter()
            .filter(|entry| entry.kind == Kind::Snapshot)
            .filter_map(|entry| session_of(&entry.name, SNAPSHOT_PREFIX))
            .collect::<BTreeSet<_>>();

        // Tombstones first: they also say which archives a young one holds.
        self.expire_tombstones(
            &snapshot_sessions,
            &mut cursor,
            limits,
            now,
            deadline,
            &mut report,
        );
        let young = self.young_tombstone_archives(now);

        let archives_removed = self.expire_archives(
            young.as_ref(),
            &mut cursor,
            limits,
            now,
            deadline,
            &mut sessions,
            &mut report,
        );
        let mut refs_usable = true;
        if archives_removed > 0 {
            // The release of their prerequisite refs changed the namespace.
            match list_refs(&root) {
                Ok(again) => refs = again,
                Err(_) => {
                    report.rule.skip("relisting_failed");
                    refs_usable = false;
                }
            }
        }

        if refs_usable {
            let archive_sessions = self.archive_directory_sessions();
            self.judge_and_delete_refs(
                &refs,
                archive_sessions.as_ref(),
                &mut cursor,
                limits,
                now,
                deadline,
                &mut sessions,
                &mut report,
            );
        }

        let removed_refs = report
            .removed_by_kind
            .iter()
            .filter(|(kind, _)| {
                kind.as_str() != Kind::Archive.name() && kind.as_str() != Kind::Tombstone.name()
            })
            .map(|(_, count)| *count)
            .sum::<u64>();
        if removed_refs > 0 || archives_removed > 0 {
            let _span = crate::phase_telemetry::span("ref_backlog_aethyme_pack_refs");
            let packed = run_git(&root, &["pack-refs", "--all"], None, PACK_REFS_BUDGET).is_ok();
            report.pack_refs = Some(packed);
            if !packed {
                report.rule.skip("pack_refs_failed");
            }
        }

        crate::warn_unrecorded(
            "record the aethyme_refs cursor",
            serde_json::to_string(&cursor)
                .map_err(|error| error.to_string())
                .and_then(|text| {
                    self.store_ref()
                        .meta_set(CURSOR_KEY, &text)
                        .map_err(|error| error.to_string())
                }),
        );
        report.migrating = cursor.migrating();
        let busy = report.migrating || report.rule.removed > 0 || report.rule.skipped.is_some();
        report.cursor = cursor;
        (report, if busy { BUSY_GAP_MS } else { IDLE_GAP_MS })
    }

    fn aethyme_cursor(&self) -> Cursor {
        self.store_ref()
            .meta_get(CURSOR_KEY)
            .ok()
            .flatten()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Wait for memory pressure and take the host deleter slot for one
    /// batch; `Err` names why the pass must stop.
    pub(super) fn deletion_gate(
        &self,
        deadline: Instant,
    ) -> Result<crate::gc::unattended_pacing::HostDeleterPin, &'static str> {
        if matches!(
            crate::gc::unattended_pacing::unattended_pressure_check(Some(deadline)),
            crate::gc::unattended_pacing::PressureVerdict::MemoryBackoff
        ) {
            return Err("memory_pressure");
        }
        crate::gc::unattended_pacing::pin_host_deleter_slot_briefly().ok_or("host_deleter_busy")
    }
}
