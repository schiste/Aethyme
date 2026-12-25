//! Finding candidates and checking them again.

use super::*;

pub(super) fn discover(
    inputs: &PassInputs<'_>,
    tier: Tier,
    seams: &mut Seams<'_>,
    deadline: Instant,
) -> (Discovery, Cwds) {
    let _span = crate::phase_telemetry::span("host_janitor_discover");
    let roots = inputs.roots;
    let ages = inputs.policy.ages(tier);
    let now = seams.now_ms;
    let mut out = Discovery::default();
    // No scratch root, nothing to protect: skip the process listing.
    let cwds = if roots.scratch_root_distrust().is_none() {
        (seams.cwds)()
    } else {
        Cwds::Known(Vec::new())
    };
    scratch::discover(
        &roots.agent_temp,
        roots.owner_uid,
        ages.scratch_idle_hours,
        now,
        deadline,
        &cwds,
        &seams.live_scratch,
        &mut out,
    );
    let derived = roots.derived_data();
    rules::whole_entries(
        RuleId::DerivedData,
        &derived,
        std::slice::from_ref(&derived),
        rules::days_ago(now, ages.derived_data_days),
        deadline,
        &mut out,
    );
    let caches = roots.caches();
    rules::old_files_per_child(
        RuleId::UserCaches,
        &caches,
        rules::days_ago(now, ages.cache_days),
        deadline,
        &|name, path| {
            if rules::cache_excluded(name) {
                Some("excluded_cache")
            } else if roots.is_host_cache(path) {
                Some("aethyme_host_cache")
            } else {
                None
            }
        },
        &mut out,
    );
    let cargo = roots.cargo();
    let cargo_cutoff = rules::days_ago(now, ages.cargo_days);
    rules::old_files_per_child(
        RuleId::CargoRegistryCache,
        &cargo.join("registry/cache"),
        cargo_cutoff,
        deadline,
        &|_, _| None,
        &mut out,
    );
    for (rule, root) in [
        (RuleId::CargoRegistrySrc, cargo.join("registry/src")),
        (RuleId::CargoGitCheckouts, cargo.join("git/checkouts")),
    ] {
        rules::whole_entries(
            rule,
            &root,
            &rules::second_level(&root),
            cargo_cutoff,
            deadline,
            &mut out,
        );
    }
    let evidence_deadline = deadline.min(Instant::now() + Duration::from_secs(120));
    toolchains::discover(
        &roots.home,
        rules::days_ago(now, ages.toolchain_days),
        deadline,
        &mut || (seams.toolchain_evidence)(evidence_deadline),
        &mut out,
    );
    rules::task_outputs(
        &roots.agent_temp,
        rules::days_ago(now, ages.task_output_days),
        deadline,
        &scratch::aethyme_owned_name,
        &|path| scratch::untrusted_directory(path, roots.owner_uid),
        &mut out,
    );
    (out, cwds)
}

/// Re-judge a whole entry just before it is renamed aside.
pub(super) fn recheck(
    candidate: &Candidate,
    owner_uid: u32,
    cwds: &Cwds,
    live_scratch: &[PathBuf],
    now_ms: u64,
    deadline: Instant,
) -> Option<String> {
    match candidate.rule {
        RuleId::AgentScratch => {
            let idle_hours = now_ms.saturating_sub(candidate.cutoff_ms) / (60 * 60 * 1000);
            scratch::judge(
                &candidate.root,
                &candidate.path,
                owner_uid,
                idle_hours.max(1),
                now_ms,
                deadline,
                cwds,
                live_scratch,
            )
            .err()
        }
        _ => match rules::shallow_recency(&candidate.path) {
            Some(recency) if recency < candidate.cutoff_ms => None,
            Some(_) => Some("changed since discovery".into()),
            None => Some("gone".into()),
        },
    }
}
