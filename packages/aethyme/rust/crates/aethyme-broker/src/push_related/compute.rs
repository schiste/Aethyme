//! Computing the related block in steps.

use super::*;

fn step<T>(
    timings: &Mutex<Timings>,
    name: &'static str,
    deadline: Instant,
    work: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    if Instant::now() >= deadline {
        return Err(format!("deadline passed before {name}"));
    }
    let started = Instant::now();
    let result = work();
    let elapsed = started.elapsed();
    phase_telemetry::add(name, elapsed);
    if let Ok(mut timings) = timings.lock() {
        timings.steps.push((name, elapsed));
    }
    result
}

pub(super) fn compute(
    main_root: &Path,
    head: &str,
    root_override: Option<PathBuf>,
    deadline: Instant,
    timings: &Mutex<Timings>,
) -> Result<Computed, String> {
    let started = Instant::now();
    let locator = step(timings, "push_related_resolve", deadline, || {
        main_graph::locate_in(main_root, root_override)
    })?;
    // The map and the Git reads that do not depend on it, side by side.
    let Gathered {
        mut loaded,
        changed,
        raw,
        readers,
    } = step(timings, "push_related_load", deadline, || {
        gather(locator, main_root, head)
    })?;
    let overlay_paths: Vec<&str> = raw.iter().map(|entry| entry.path()).collect();

    let mut partial: Option<String> = None;
    if overlay_paths.len() > OVERLAY_CAP {
        partial = Some(format!(
            "the map is {} files behind your HEAD (limit {OVERLAY_CAP})",
            overlay_paths.len()
        ));
    } else if crate::resolution_change::changed_resolution(
        main_root,
        &loaded.graph.meta.commit,
        head,
        &overlay_paths,
    )
    .is_some()
    {
        partial =
            Some(
            "a tsconfig, package.json, Cargo.toml, composer.json or Python root marker differs from \
             the map"
                .to_string(),
        );
    }

    // Importers of files the change deletes are read from the map they were
    // in, before the overlay replaces it.
    let old_importers = deleted_importers(&loaded.map, &changed);
    let overlay_count = overlay_paths.len();
    let mut overlaid = 0;
    if partial.is_none() && !raw.is_empty() {
        let map = std::mem::replace(&mut loaded.map, ImportMap::empty());
        let patched = step(timings, "push_related_overlay_parse", deadline, || {
            overlay_to_head_with(main_root, map, &raw, readers)
        })?;
        loaded.map = patched.0;
        overlaid = patched.1;
    }
    let current: &ImportMap = &loaded.map;

    let queried = step(timings, "push_related_query", deadline, || {
        Ok(query(current, &changed, &old_importers, partial.is_none()))
    })?;

    let block = step(timings, "push_related_render", deadline, || {
        Ok(render(
            &loaded,
            &queried,
            changed.len(),
            !queried.examined_all,
            overlaid,
            partial.as_deref(),
            started.elapsed(),
        ))
    })?;

    let attachment = json!({
        "status": if partial.is_some() { "partial" } else { "complete" },
        "changed_files": changed.len(),
        "overlay_files": overlay_count,
        "tests": queried.tests_union.len(),
        "tests_total": queried.tests_union_total,
        "scope_wide_files": queried.scope_wide.len(),
        "commits_behind": loaded.commits_behind,
        "reason": partial,
        "elapsed_ms": started.elapsed().as_millis() as u64,
    });
    Ok(Computed { block, attachment })
}
