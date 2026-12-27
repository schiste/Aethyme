//! One prebuild run.

use super::{
    Decision, GateInputs, OutcomeReporter, PrebuildReport, PrebuildRun, PrebuildState, RUNS_KEPT,
    Status, artifact_of, checkout_at, cut, decide, gate, home, host_last_activity,
    host_memory_used_pct, local_minutes, memory_gate, recover, short, unapproved,
};
use crate::environments::cache::{
    BuildJob, EnsuredTemplate, TemplateJob, build_digest, template_digest,
};
use crate::environments::compile::{CompileContext, EnvironmentOwner, compile};
use crate::environments::lifecycle::Lifecycle;
use crate::environments::spec::{
    EnvironmentsFile, HostEnvironmentsFile, PrebuildArtifact, PrebuildSpec,
};
use crate::environments::{ENVIRONMENTS_FILE, parse_loaded};
use std::path::Path;
use std::time::{Duration, Instant};

#[allow(clippy::too_many_arguments)]
pub(super) fn run_one(
    lifecycle: &mut Lifecycle,
    main_root: &Path,
    repository: &str,
    host: &HostEnvironmentsFile,
    spec: &PrebuildSpec,
    state: &mut PrebuildState,
    force: bool,
    reporter: &mut dyn OutcomeReporter,
) -> Result<PrebuildReport, String> {
    let tip = super::super::shared::resolve_ref(main_root, &spec.reference)?;
    let mut report = PrebuildReport {
        name: spec.name.clone(),
        reference: spec.reference.clone(),
        result: "unchanged",
        detail: None,
        commit: Some(tip.clone()),
        digest: state.digest.clone(),
        run: None,
        pruned: Vec::new(),
        outcome: None,
    };
    // A tip already looked at needs nothing unless it is still waiting for
    // its window: no checkout, no digest, one rev-parse.
    if !force && state.commit.as_deref() == Some(tip.as_str()) && !state.pending() {
        return Ok(report);
    }
    let checkout = checkout_at(&lifecycle.root, repository, &spec.name, main_root, &tip)?;
    let text = std::fs::read_to_string(checkout.join(ENVIRONMENTS_FILE))
        .map_err(|error| format!("{ENVIRONMENTS_FILE} at {}: {error}", short(&tip)))?;
    let file: EnvironmentsFile =
        parse_loaded(checkout.join(ENVIRONMENTS_FILE), ENVIRONMENTS_FILE, &text)
            .value
            .map_err(|diagnostic| diagnostic.render())?;
    let compiled = compile(
        &file,
        host,
        &spec.profile,
        ENVIRONMENTS_FILE,
        &CompileContext {
            repository: repository.to_string(),
            owner: EnvironmentOwner::Ref {
                name: format!("prebuild:{}", spec.name),
            },
            worktree_fingerprint: crate::console::worktree_fingerprint(&checkout),
            source_commit: Some(tip.clone()),
            source_dirty: false,
            source_digest: String::new(),
        },
    )
    .map_err(|error| format!("compile {} at {}: {error}", spec.profile, short(&tip)))?;
    let component = compiled
        .components
        .iter()
        .find(|c| c.name == spec.component)
        .ok_or_else(|| {
            format!(
                "{} has no component {:?} at {}",
                spec.profile,
                spec.component,
                short(&tip)
            )
        })?;
    let components = std::slice::from_ref(component);
    if let Err(refusal) = lifecycle.require_approval(None, Some(main_root), main_root, components) {
        return Ok(unapproved(report, state, &refusal, force));
    }
    let artifact = artifact_of(spec, component)?;
    let digest = match artifact {
        PrebuildArtifact::Template => template_digest(&checkout, component)?,
        PrebuildArtifact::Build => build_digest(&checkout, component)?,
    }
    .ok_or_else(|| {
        format!(
            "{} declares nothing to prebuild at {}",
            spec.component,
            short(&tip)
        )
    })?;
    state.commit = Some(tip.clone());
    state.digest = Some(digest.clone());
    report.digest = Some(digest.clone());
    if state
        .failed_digest
        .as_deref()
        .is_some_and(|failed| failed != digest)
    {
        state.failed_digest = None;
    }

    let now = super::super::activity::now_ms();
    let inputs = GateInputs {
        local_minutes: local_minutes(now),
        last_activity_ms: host_last_activity(lifecycle),
        now_ms: now,
    };
    let exists = match artifact {
        PrebuildArtifact::Template => {
            lifecycle.template_exists(repository, &component.name, &digest)
        }
        PrebuildArtifact::Build => lifecycle.build_exists(repository, &component.name, &digest),
    };
    let window = gate(spec, &inputs).and_then(|()| memory_gate(spec, host_memory_used_pct()));
    match decide(state, &digest, exists, window, force) {
        Decision::Published => {
            state.status = Status::Ready;
            state.reason = None;
            state.last_ok_commit = Some(tip.clone());
            report.result = "published";
            if state.failure_reported {
                report.outcome = Some(recover(state, spec, &tip, &digest, reporter));
            }
        }
        Decision::Held => {
            state.status = Status::Failed;
            state.reason = Some(
                "the build for this digest failed; it is retried when the digest changes or with `env prebuild --run`".into(),
            );
            report.result = "held";
            report.detail = state.reason.clone();
        }
        Decision::Wait(reason) => {
            state.status = Status::Waiting;
            state.reason = Some(reason.clone());
            report.result = "waiting";
            report.detail = Some(reason);
        }
        Decision::Build => {
            let previous = (spec.derive_from_previous && artifact == PrebuildArtifact::Template)
                .then(|| lifecycle.newest_template(repository, &component.name, Some(&digest)))
                .flatten();
            let mut vars = component.env.clone();
            vars.insert("AETHYME_PREBUILD_NAME".into(), spec.name.clone());
            vars.insert("AETHYME_PREBUILD_REF".into(), spec.reference.clone());
            vars.insert("AETHYME_PREBUILD_COMMIT".into(), tip.clone());
            vars.insert("AETHYME_PREBUILD_DIGEST".into(), digest.clone());
            if let Some((marker, previous_digest)) = &previous {
                vars.insert(
                    "AETHYME_PREBUILD_PREVIOUS_ID".into(),
                    marker.template_id.clone(),
                );
                vars.insert(
                    "AETHYME_PREBUILD_PREVIOUS_DIGEST".into(),
                    previous_digest.clone(),
                );
            }
            let log = home(&lifecycle.root, repository, &spec.name).join("prebuild.log");
            let started_at = now;
            let clock = Instant::now();
            // A preemptible build yields to foreground work: an environment
            // active since it started (when it waited for host_idle), or
            // memory past max_memory_pct. Not under --run.
            let watcher = (spec.preemptible && !force)
                .then(|| lifecycle.store.reopen().ok())
                .flatten();
            let idle_gated = spec.when.iter().any(|w| w == "host_idle");
            let mut stop = move || -> Option<String> {
                if let Some(store) = &watcher
                    && idle_gated
                    && let Some(last) = store
                        .list(None)
                        .ok()
                        .and_then(|records| records.iter().filter_map(|r| r.last_activity_at).max())
                    && last > started_at
                {
                    return Some("an environment became active".into());
                }
                if watcher.is_some()
                    && let (Some(max), Some(used)) = (spec.max_memory_pct, host_memory_used_pct())
                    && used > max
                {
                    return Some(format!("host memory in use reached {used}% (max {max}%)"));
                }
                None
            };
            let keep = Some(
                component
                    .template_keep
                    .map_or(spec.keep, |k| k.max(spec.keep)),
            );
            let timeout = Duration::from_secs(spec.timeout_seconds);
            let result = match artifact {
                PrebuildArtifact::Template => lifecycle.ensure_template_job(
                    TemplateJob {
                        repository,
                        component,
                        worktree: &checkout,
                        vars,
                        log: log.clone(),
                        timeout,
                        env_id: None,
                        keep,
                        stop: Some(&mut stop),
                    },
                    &digest,
                ),
                PrebuildArtifact::Build => lifecycle
                    .ensure_build_job(
                        BuildJob {
                            repository,
                            component,
                            worktree: &checkout,
                            log: log.clone(),
                            timeout,
                            stop: Some(&mut stop),
                        },
                        &digest,
                    )
                    .map(|built| EnsuredTemplate {
                        id: digest[..16].to_string(),
                        digest: digest.clone(),
                        built,
                        pruned: Vec::new(),
                    }),
            };
            if let Err(super::super::exec::DriverError::Preempted { reason, .. }) = &result {
                state.status = Status::Waiting;
                state.reason = Some(format!(
                    "stopped to yield: {reason}; builds again in the next window"
                ));
                report.result = "preempted";
                report.detail = state.reason.clone();
                return Ok(report);
            }
            let seconds = clock.elapsed().as_secs_f64();
            let derived_from = previous
                .as_ref()
                .map(|(marker, _)| marker.template_id.clone());
            let (ok, error, template_id) = match &result {
                Ok(EnsuredTemplate { id, pruned, .. }) => {
                    report.pruned = pruned.clone();
                    (true, None, id.clone())
                }
                Err(error) => (false, Some(error.to_string()), digest[..16].to_string()),
            };
            let run = PrebuildRun {
                commit: tip.clone(),
                digest: digest.clone(),
                template_id,
                derived_from,
                started_at,
                seconds,
                ok,
                error: error.clone(),
            };
            state.runs.push(run.clone());
            let excess = state.runs.len().saturating_sub(RUNS_KEPT);
            state.runs.drain(..excess);
            crate::warn_unrecorded(
                "record a prebuild timing",
                lifecycle.store.record_timing(
                    repository,
                    &format!("prebuild.{}", spec.name),
                    &format!("prebuild:{}", spec.name),
                    seconds,
                    ok,
                ),
            );
            report.run = Some(run);
            if ok {
                state.status = Status::Ready;
                state.reason = None;
                state.failed_digest = None;
                state.last_ok_commit = Some(tip.clone());
                report.result = "built";
                if state.failure_reported {
                    report.outcome = Some(recover(state, spec, &tip, &digest, reporter));
                }
            } else {
                let error = error.unwrap_or_default();
                state.status = Status::Failed;
                state.failed_digest = Some(digest.clone());
                state.reason = Some(error.clone());
                report.result = "failed";
                report.detail = Some(format!("{error}; log: {}", log.display()));
                let request = crate::OutcomeReportRequest {
                    source: format!("prebuild:{}", spec.name),
                    failed: true,
                    key: None,
                    commits: state
                        .last_ok_commit
                        .as_ref()
                        .filter(|ok| **ok != tip)
                        .map(|ok| format!("{ok}..{tip}")),
                    title: Some(format!(
                        "Prebuild {} failed at {} ({})",
                        spec.name,
                        short(&tip),
                        spec.reference
                    )),
                    body: Some(format!(
                        "The `{}` template for `{}` at `{tip}` (digest `{digest}`) failed to build after {seconds:.0}s; the previous template stays in use.\n\n```\n{}\n```\n\nLog on the host: `{}`. Retry with `aethyme env prebuild --run --name {}`.",
                        spec.component,
                        spec.reference,
                        cut(&error, 2000),
                        log.display(),
                        spec.name
                    )),
                };
                let outcome = reporter.report(&request);
                if outcome["status"] != "no_outcome_rule" && outcome["status"] != "failed" {
                    state.failure_reported = true;
                }
                report.outcome = Some(outcome);
            }
        }
    }
    Ok(report)
}
