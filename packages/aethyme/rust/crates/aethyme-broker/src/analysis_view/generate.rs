//! Building a view.

use super::*;

/// Build and publish a new generation of `snapshot`'s view: an isolated full
/// analysis of the retained snapshot.
pub fn build_view(
    store: &CollaborationStore,
    snapshot: &SourceSnapshotId,
    options: &ViewOptions,
) -> Result<String, ViewError> {
    build_view_with_limits(
        store,
        snapshot,
        options,
        crate::execution_snapshot::RECONSTRUCTION_LIMITS,
    )
}

pub(super) fn build_view_with_limits(
    store: &CollaborationStore,
    snapshot: &SourceSnapshotId,
    options: &ViewOptions,
    limits: crate::collaboration_archive::ReconstructionLimits,
) -> Result<String, ViewError> {
    let _archive = archive_use(store)?;
    let _response = crate::collaboration_sensitive::response_use(store)?;
    let started = Instant::now();
    let profile = &options.profile;
    let name = view_name(snapshot, profile);
    let view_dir = views_root(store).join(&name);
    std::fs::create_dir_all(&view_dir).map_err(io(&view_dir))?;
    let lock_path = view_dir.join(".build.lock");
    let lock = open_lock(&lock_path)?;
    lock.lock().map_err(io(&lock_path))?;

    let generation = generations(&view_dir)?.last().copied().unwrap_or(0) + 1;
    let building = view_dir.join(format!("building-{generation}-{}", std::process::id()));
    if building.exists() {
        std::fs::remove_dir_all(&building).map_err(io(&building))?;
    }
    std::fs::create_dir_all(&building).map_err(io(&building))?;

    // The retained snapshot, materialised privately. Its own `.aethyme/`
    // is not source: the walker skips it and the indexer writes there.
    let source = building.join("source");
    let (_, source_identity) =
        crate::collaboration_archive::reconstruct_bounded_with_source_identity(
            store, snapshot, &source, limits,
        )
        .map_err(|source| ViewError::Source {
            snapshot: snapshot.to_string(),
            source,
        })?;
    let materialize_us = started.elapsed().as_micros();
    let committed_graph = source.join(".aethyme");
    if committed_graph.exists() {
        std::fs::remove_dir_all(&committed_graph).map_err(io(&committed_graph))?;
    }

    let index_started = Instant::now();
    // Bind coverage to the exact archived commit and Git tree. The archive
    // verifies both the retained-snapshot record and every blob before it
    // provides this identity.
    let ctx = IndexerContext::new(&profile.repo_name, &source, &profile.producer_version)
        .and_then(|ctx| ctx.with_source_revision(&source_identity.revision))
        .and_then(|ctx| ctx.with_source_tree_digest(&source_identity.source_tree_sha256))
        .map_err(|error| ViewError::Index(error.to_string()))?;
    let summary = index_repo_to_disk_with(&ctx, &WalkOptions::default(), &default_registry())
        .map_err(|error| ViewError::Index(error.to_string()))?;
    let index_us = index_started.elapsed().as_micros();
    fault!(options, AfterIndex);
    let link_started = Instant::now();
    link_repo(&ctx).map_err(|error| ViewError::Index(error.to_string()))?;
    let link_us = link_started.elapsed().as_micros();
    fault!(options, AfterLink);

    // Keep the linked facts; drop the materialised source.
    let facts = building.join("facts");
    std::fs::create_dir_all(facts.join(".aethyme")).map_err(io(&facts))?;
    let graph = source.join(".aethyme/graph");
    std::fs::rename(&graph, facts.join(".aethyme/graph")).map_err(io(&graph))?;
    std::fs::remove_dir_all(&source).map_err(io(&source))?;

    let mut set = Sha256::new();
    let mut fact_bytes = 0;
    let fact_root = facts.join(".aethyme/graph");
    for (path, len) in files_under(&fact_root)? {
        let relative = path.strip_prefix(&fact_root).unwrap_or(&path);
        let bytes = std::fs::read(&path).map_err(io(&path))?;
        set.update((relative.as_os_str().len() as u64).to_le_bytes());
        set.update(relative.as_os_str().as_encoded_bytes());
        set.update((bytes.len() as u64).to_le_bytes());
        set.update(&bytes);
        fact_bytes += len;
    }

    let report = &summary.coverage.report;
    let manifest = ViewManifest {
        schema: VIEW_SCHEMA.into(),
        view: name.clone(),
        generation,
        snapshot: snapshot.to_string(),
        profile: profile.clone(),
        profile_digest: profile.digest(),
        state: if report.safe_to_use && report.coverage_mode == "complete" {
            ViewState::Ready
        } else {
            ViewState::Partial
        },
        coverage_mode: report.coverage_mode.clone(),
        safe_to_use: report.safe_to_use,
        coverage_gaps: report.gaps.clone(),
        fragment_set_sha256: hex(&set.finalize()),
        costs: ViewCosts {
            build_us: started.elapsed().as_micros(),
            materialize_us,
            index_us,
            link_us,
            fact_bytes,
        },
    };
    write_synced(
        &building.join("manifest.json"),
        &serde_json::to_vec_pretty(&manifest).expect("a manifest serializes"),
    )?;
    // Readers pin through this file; it exists before the generation does.
    write_synced(&building.join(".pin"), b"")?;
    sync_dir(&building)?;
    fault!(options, BeforePublish);

    // Publish: one rename makes the sealed generation visible as a whole.
    let published = view_dir.join(format!("gen-{generation}"));
    std::fs::rename(&building, &published).map_err(io(&published))?;
    sync_dir(&view_dir)?;
    fault!(options, BeforeCurrent);

    // Readers, holders, retirement, and publication share this short lock.
    // The build lock remains held while archive access is reacquired here;
    // GC probes build locks nonblocking under its archive-exclusive lock.
    publish_current(store, &view_dir, generation)?;
    drop(lock);
    Ok(name)
}
