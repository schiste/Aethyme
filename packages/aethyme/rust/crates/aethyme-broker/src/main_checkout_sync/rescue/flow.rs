//! The steps of a rescue.

use super::*;

/// Run the rescue: a plan, or with `request.apply` the whole sequence.
pub(crate) fn rescue(main_root: &Path, request: Request) -> RescueReport {
    rescue_with(main_root, request, &mut |_| {})
}

/// [`rescue`] with the test hook that runs at each [`Stage`].
pub(crate) fn rescue_with(
    main_root: &Path,
    request: Request,
    hook: &mut dyn FnMut(Stage),
) -> RescueReport {
    let mut report = RescueReport::new(main_root, request.apply);
    let checkout = match GitRepo::discover(main_root) {
        Ok(checkout) => checkout,
        Err(error) => {
            return finish(report.refused(Refusal::new(
                "inspection_failed",
                format!("not a git checkout: {}", first_line(&error)),
            )));
        }
    };
    let ctx = match Ctx::new(&checkout, main_root) {
        Ok(ctx) => ctx,
        Err(refusal) => return finish(report.refused(refusal)),
    };
    let mut inspection = match inspect(&checkout, &ctx, main_root, request.fetch, false) {
        Ok(inspection) => inspection,
        Err(refusal) => return finish(report.refused(refusal)),
    };
    fill_plan(&mut report, &inspection);
    if !request.apply {
        report.outcome = "planned";
        return finish(report);
    }

    // Take the sync's own move marker, then look again: what the first
    // inspection saw may have changed before the marker was held.
    let marker = MoveMarker {
        schema_version: 1,
        branch: inspection.branch.clone(),
        from: inspection.head.clone(),
        to: inspection.upstream_commit.clone(),
        started_at: crate::clock::epoch_ms(),
        pid: std::process::id(),
    };
    match write_marker_new(main_root, &marker) {
        Ok(true) => {}
        Ok(false) => {
            return finish(report.refused(Refusal::new(
                "move_in_progress",
                "another main-checkout move holds its marker",
            )));
        }
        Err(error) => {
            return finish(report.refused(Refusal::new(
                "io_failed",
                format!("could not write the move marker: {error}"),
            )));
        }
    }
    let fetched = inspection.fetched;
    inspection = match inspect(&checkout, &ctx, main_root, false, true) {
        Ok(mut again) => {
            again.fetched = fetched;
            again
        }
        Err(refusal) => {
            clear_marker(main_root);
            return finish(report.refused(refusal));
        }
    };
    if inspection.head != marker.from || inspection.upstream_commit != marker.to {
        clear_marker(main_root);
        return finish(report.refused(Refusal::new(
            "changed_during_preflight",
            "the checkout or its upstream moved while the rescue started; run it again",
        )));
    }
    fill_plan(&mut report, &inspection);
    apply(&checkout, &ctx, main_root, &inspection, report, hook)
}

/// The report's observed and planned fields, from one inspection.
fn fill_plan(report: &mut RescueReport, inspection: &Inspection) {
    report.branch = Some(inspection.branch.clone());
    report.upstream_ref = Some(inspection.upstream_ref.clone());
    report.head = Some(inspection.head.clone());
    report.upstream_head = Some(inspection.upstream_commit.clone());
    report.behind = Some(inspection.behind);
    report.ahead = Some(inspection.ahead);
    report.fetched = inspection.fetched;
    report.saves = Saves {
        local_commits: Listed {
            count: inspection.ahead,
            paths: inspection.commits.iter().take(LIST_CAP).cloned().collect(),
            omitted: inspection.ahead.saturating_sub(LIST_CAP as u64),
        },
        staged: Listed::of(&inspection.staged),
        unstaged: Listed::of(&inspection.unstaged),
        untracked: Listed::of(&inspection.saved_untracked),
    };
    report.runtime_state_untouched = inspection.runtime_untracked;
    report.rescue = Rescued {
        branch: Some(inspection.name.clone()),
        reference: Some(format!("refs/heads/{}", inspection.name)),
        ..Rescued::default()
    };
}

/// Count the run in the phase metrics and attach its sizes, never its paths.
pub(super) fn finish(mut report: RescueReport) -> RescueReport {
    let counter = match (report.mode, report.outcome) {
        ("plan", "planned") => "main_checkout_rescue_planned",
        (_, "rescued") => "main_checkout_rescue_applied",
        (_, "interrupted") => "main_checkout_rescue_interrupted",
        _ => "main_checkout_rescue_refused",
    };
    crate::phase_telemetry::add(counter, Duration::ZERO);
    add_count(
        "main_checkout_rescue_saved_commits",
        report.saves.local_commits.count,
    );
    add_count(
        "main_checkout_rescue_saved_staged",
        report.saves.staged.count,
    );
    add_count(
        "main_checkout_rescue_saved_unstaged",
        report.saves.unstaged.count,
    );
    add_count(
        "main_checkout_rescue_saved_untracked",
        report.saves.untracked.count,
    );
    add_count(
        "main_checkout_rescue_removed_untracked",
        report.removed_untracked,
    );
    add_count(
        "main_checkout_rescue_kept_untracked",
        report.kept_untracked.count,
    );
    crate::phase_telemetry::attach(
        "main_checkout_rescue",
        serde_json::json!({
            "mode": report.mode,
            "outcome": report.outcome,
            "refusal": report.refusal.as_ref().map(|refusal| refusal.reason),
            "behind": report.behind,
            "ahead": report.ahead,
            "fetched": report.fetched,
            "saved_commits": report.saves.local_commits.count,
            "saved_staged": report.saves.staged.count,
            "saved_unstaged": report.saves.unstaged.count,
            "saved_untracked": report.saves.untracked.count,
            "removed_untracked": report.removed_untracked,
            "kept_untracked": report.kept_untracked.count,
            "runtime_state_untouched": report.runtime_state_untouched,
        }),
    );
    if report.mode == "plan" || report.outcome == "refused" {
        report.recovery.clear();
    }
    report
}
