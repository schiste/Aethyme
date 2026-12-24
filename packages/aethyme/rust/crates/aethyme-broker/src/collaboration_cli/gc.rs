//! `collaboration gc` plan, apply and resume.

use super::*;

pub(super) fn gc_plan_command(main_root: &Path) -> Result<Output, Failure> {
    let mut store = open(main_root)?;
    let plan = gc_plan(&mut store, &GcOptions::default())
        .map_err(|error| Failure::domain(error.code(), error.to_string()))?;
    let mut text = format!(
        "plan {}: {} item(s), {} bytes reclaimable; {} bytes protected\n",
        plan.digest,
        plan.reclaimable.len(),
        plan.reclaimable_bytes,
        plan.protected_bytes
    );
    for blocker in &plan.blockers {
        text.push_str(&format!("  blocker {}: {}\n", blocker.kind, blocker.detail));
    }
    if !plan.unknown.is_empty() {
        text.push_str(&format!(
            "  {} unknown file(s) are kept and not judged\n",
            plan.unknown.len()
        ));
    }
    text.push_str(&format!("  next: {}\n", plan.next_action));
    // A plan is recorded, and can be applied, only when nothing blocks it
    // and it names something to reclaim.
    let recorded =
        plan.blockers.is_empty() && !(plan.reclaimable.is_empty() && plan.entities.is_empty());
    let mut value = with_schema(GC_PLAN_SCHEMA, &plan);
    value["recorded"] = json!(recorded);
    Ok((value, text))
}

pub(super) fn gc_apply_command(main_root: &Path, rest: &[&str]) -> Result<Output, Failure> {
    no_extra(rest, &["--confirm"], 0)?;
    let digest = flag_value(rest, "--confirm")?.ok_or_else(|| {
        Failure::usage("--confirm <digest> is required; `aethyme collab gc plan` prints it")
    })?;
    let mut store = open(main_root)?;
    let report = gc_apply(&mut store, digest, &GcOptions::default())
        .map_err(|error| Failure::domain(error.code(), error.to_string()))?;
    let mut text = format!(
        "reclaimed {} item(s), {} bytes; skipped {}\n",
        report.reclaimed.len(),
        report.reclaimed_bytes,
        report.skipped.len()
    );
    for (item, reason) in &report.skipped {
        text.push_str(&format!("  skipped {} ({reason})\n", item.relpath));
    }
    Ok((with_schema(GC_APPLY_SCHEMA, &report), text))
}

pub(super) fn gc_resume_command(main_root: &Path) -> Result<Output, Failure> {
    let mut store = open(main_root)?;
    let resumed = gc_resume(&mut store, &GcOptions::default())
        .map_err(|error| Failure::domain(error.code(), error.to_string()))?;
    let mut text = format!("finished {} interrupted apply(s)\n", resumed.len());
    for generation in &resumed {
        text.push_str(&format!(
            "  generation {}: {} removed, {} restored\n",
            generation.generation, generation.removed, generation.restored
        ));
    }
    Ok((
        json!({ "schema": GC_RESUME_SCHEMA, "resumed": resumed }),
        text,
    ))
}

pub(super) fn number(rest: &[&str], name: &str, default: usize) -> Result<usize, Failure> {
    match flag_value(rest, name)? {
        None => Ok(default),
        Some(text) => text
            .parse()
            .map_err(|_| Failure::usage(format!("{name} needs a whole number, not {text:?}"))),
    }
}
