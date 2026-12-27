//! Comparing imports before and after.

use super::*;

pub(super) fn compute_inner(
    main_root: &Path,
    base_ref: &str,
    head: &str,
    policy: &BoundaryPolicy,
    root_override: Option<PathBuf>,
    deadline: Instant,
    context: &mut (Option<String>, Option<u64>),
) -> Result<ImportBoundaryFinding, Stop> {
    let locator = timed("review_boundary_imports_resolve", deadline, || {
        main_graph::locate_in(main_root, root_override)
    })?;
    let loaded = timed("review_boundary_imports_load", deadline, || {
        main_graph::load_for(locator)
    })?
    .ok_or_else(|| {
        "no main import map has been built yet (`aethyme broker advanced main-graph build`)"
            .to_string()
    })?;
    let graph_commit = loaded.graph.meta.commit.clone();
    context.0 = Some(graph_commit.clone());
    context.1 = loaded.commits_behind;
    let base = merge_base(main_root, base_ref, head)
        .ok_or_else(|| format!("no merge base between {base_ref} and the pushed head"))?;
    let changed = timed("review_boundary_imports_diff", deadline, || {
        diff_name_status(main_root, &base, head)
    })?;

    // What the change itself prevents. The author controls every one of
    // these, so none may pass as "unavailable".
    if changed.len() > MAX_CHANGED_EXAMINED {
        return Err(Stop::Unknown(format!(
            "the change touches {} files, more than the {MAX_CHANGED_EXAMINED} this check examines",
            changed.len()
        )));
    }
    if changed.len() > OVERLAY_CAP {
        return Err(Stop::Unknown(format!(
            "the change touches {} files, more than the {OVERLAY_CAP} the import map can be \
             patched for",
            changed.len()
        )));
    }
    let touched_paths = || {
        changed.iter().flat_map(|(path, change)| {
            let source = match change {
                Change::Renamed { from } => Some(from.as_str()),
                _ => None,
            };
            std::iter::once(path.as_str()).chain(source)
        })
    };
    let touched: Vec<&str> = touched_paths().collect();
    if let Some(config) =
        crate::resolution_change::changed_resolution(main_root, &base, head, &touched)
    {
        return Err(Stop::Unknown(format!(
            "the change touches `{}`, a tsconfig, package.json, Cargo.toml, composer.json or Python root marker that \
             changes how every file resolves",
            printable(&config)
        )));
    }

    // Candidates: added, modified and renamed files whose group starts a
    // forbidden direction. Everything else cannot add a forbidden import.
    // Each carries the path whose imports at the merge base are its baseline:
    // itself, or a rename's source.
    let candidates: Vec<(&str, &str)> = changed
        .iter()
        .filter_map(|(path, change)| match change {
            Change::Deleted => None,
            Change::Renamed { from } => Some((path.as_str(), from.as_str())),
            Change::Added | Change::Modified => Some((path.as_str(), path.as_str())),
        })
        .filter(|(path, _)| starts_a_forbidden_direction(policy, path))
        .collect();
    let unreadable = timed("review_boundary_imports_readable", deadline, || {
        let paths: Vec<&str> = candidates.iter().map(|(path, _)| *path).collect();
        unreadable_candidates(main_root, head, &paths)
    })?;
    if !unreadable.is_empty() {
        let shown: Vec<String> = unreadable
            .iter()
            .take(3)
            .map(|path| format!("`{}`", printable(path)))
            .collect();
        return Err(Stop::Unknown(format!(
            "{} file(s) at the pushed head cannot be read in full (over {} bytes, a specifier \
             over the length limit, an include or class name computed at run time, or nested too deeply), e.g. {}",
            unreadable.len(),
            MAX_PARSE_BYTES,
            shown.join(", ")
        )));
    }

    // What the cache must cover: the map to the merge base, then the merge
    // base to the head.
    let (to_base, to_head) = timed("review_boundary_imports_raw", deadline, || {
        let to_base = if graph_commit == base {
            Vec::new()
        } else {
            diff_raw(main_root, &graph_commit, &base)?
        };
        let to_head = if base == head {
            Vec::new()
        } else {
            diff_raw(main_root, &base, head)?
        };
        Ok((to_base, to_head))
    })?;
    if to_head.len() > OVERLAY_CAP {
        return Err(Stop::Unknown(format!(
            "the change touches {} paths, more than the {OVERLAY_CAP} the import map can be \
             patched for",
            to_head.len()
        )));
    }
    let head_paths: Vec<&str> = to_head.iter().map(|entry| entry.path.as_str()).collect();
    if crate::resolution_change::changed_resolution(main_root, &base, head, &head_paths).is_some() {
        return Err(Stop::Unknown(
            "the change touches a tsconfig, package.json, Cargo.toml, composer.json or Python root marker that changes how \
             every file resolves"
                .into(),
        ));
    }
    if to_base.len() > OVERLAY_CAP {
        return Err(Stop::Unavailable(format!(
            "the map is {} files behind the merge base (limit {OVERLAY_CAP})",
            to_base.len()
        )));
    }
    let base_paths: Vec<&str> = to_base.iter().map(|entry| entry.path.as_str()).collect();
    if crate::resolution_change::changed_resolution(main_root, &graph_commit, &base, &base_paths)
        .is_some()
    {
        return Err(Stop::Unavailable(
            "a tsconfig, package.json, Cargo.toml, composer.json or Python root marker changed on the default branch since \
             the map was built"
                .into(),
        ));
    }

    // The map at the merge base: what the change started from.
    let base_map = if to_base.is_empty() {
        loaded.map
    } else {
        timed("review_boundary_imports_baseline", deadline, || {
            overlay_to_head(main_root, loaded.map, &to_base)
        })?
        .0
    };
    // What each candidate's old path already imported across a forbidden
    // direction, under the old path's groups.
    let baseline: BTreeMap<&str, BTreeSet<(String, String, String)>> = candidates
        .iter()
        .map(|(_, before)| (*before, forbidden_edges_of(policy, &base_map, before)))
        .collect();

    // The map at the pushed head.
    let head_map = if to_head.is_empty() {
        base_map
    } else {
        timed("review_boundary_imports_overlay", deadline, || {
            overlay_to_head(main_root, base_map, &to_head)
        })?
        .0
    };

    let mut new_imports: BTreeSet<ForbiddenImport> = BTreeSet::new();
    timed("review_boundary_imports_query", deadline, || {
        for (path, before) in &candidates {
            let known = &baseline[before];
            for (target, kind, spec) in imports_of(&head_map, path) {
                for (from_group, to_group) in forbidden_pairs(policy, path, &target) {
                    if known.contains(&(target.clone(), from_group.clone(), to_group.clone())) {
                        continue;
                    }
                    new_imports.insert(ForbiddenImport {
                        from: (*path).to_string(),
                        to: target.clone(),
                        from_group,
                        to_group,
                        kind: kind_name(kind).to_string(),
                        spec: spec.clone(),
                    });
                }
            }
        }
        Ok(())
    })?;

    let count = new_imports.len();
    let coverage = scan_languages(&head_map, candidates.iter().map(|(path, _)| *path));
    // A reference that should name a file of this repository and finds none
    // might be the import the rule forbids; the check cannot call it clean.
    let unresolved: usize = coverage.iter().map(|scan| scan.unresolved_local).sum();
    if count == 0 && unresolved > 0 {
        return Err(Stop::Unknown(format!(
            "{unresolved} import(s) in the changed files name something of this repository that \
             the import map cannot find (a missing module or include, a path outside the package, \
             or a root no manifest declares)"
        )));
    }
    Ok(ImportBoundaryFinding {
        status: if count == 0 {
            ImportCheckStatus::Clean
        } else {
            ImportCheckStatus::Violations
        },
        level: policy.level,
        forbid: policy.forbid_imports.clone(),
        new_imports: new_imports.into_iter().take(MAX_LISTED).collect(),
        new_import_count: count,
        exemptions: Vec::new(),
        unavailable_reason: None,
        unknown_reason: None,
        map_commit: Some(graph_commit),
        commits_behind: loaded.commits_behind,
        files_examined: candidates.len(),
        coverage,
        warnings: unsupported_warnings(policy, &head_map),
    })
}
