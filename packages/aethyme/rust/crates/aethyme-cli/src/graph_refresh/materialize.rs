//! Derived graph store materialization.

use super::*;

pub(super) fn materialize(repo_hint: &Path) -> Result<GraphMaterializationReport, String> {
    let started = std::time::Instant::now();
    let mut plan = GraphMaterializationPlan::build(repo_hint)?;
    if plan.fragment_status != GraphIntegrityStatus::Passed {
        return Err("committed graph fragments do not match committed HEAD; run `aethyme graph refresh plan --repo . --diff`".into());
    }
    let repository = GitRepo::discover(repo_hint).map_err(|error| error.to_string())?;
    let _lock = (plan.action != DerivedStoreAction::None)
        .then(|| acquire_refresh_lock(&repository))
        .transpose()?;
    let current_head = repository
        .head_commit()
        .map_err(|error| error.to_string())?;
    if current_head != plan.source_head {
        return Err("repository HEAD moved during graph validation; retry materialization".into());
    }
    let mut file_count = 0;
    let action = plan.action;
    let mut cache = GraphMaterializationCache::default();
    if action != DerivedStoreAction::None {
        let current_head = repository
            .head_commit()
            .map_err(|error| error.to_string())?;
        if current_head != plan.source_head {
            return Err(
                "repository HEAD moved during graph validation; retry materialization".into(),
            );
        }
        let observation = materialize_verified_store(
            repository.root(),
            &plan.source_head,
            &plan.committed_files,
        )?;
        file_count = observation.counts.files.unwrap_or(0);
        plan.performance.counts = observation.counts;
        plan.performance.redb_materialization = observation.phase;
        cache = observation.cache;
    } else if let Ok(store) = GraphStore::open_read_only(repository.root())
        && let Ok(Some(metadata)) = store.repo_metadata()
    {
        file_count = metadata.file_count as usize;
        plan.performance.counts.files = Some(file_count);
    }
    plan.performance.finish(started.elapsed().as_micros());
    Ok(GraphMaterializationReport {
        schema_version: PLAN_SCHEMA_VERSION,
        canonical_repository: plan.canonical_repository,
        source_head: plan.source_head,
        fragment_status: plan.fragment_status,
        action,
        file_count,
        elapsed_ms: started.elapsed().as_millis(),
        work: plan.work,
        performance: plan.performance,
        cache,
        coverage: plan.coverage,
    })
}

fn graph_counts(map: &aethyme_engine::map::RepositoryMap) -> GraphEntityCounts {
    GraphEntityCounts {
        files: Some(map.files.len()),
        nodes: Some(
            1 + map.areas.len()
                + map.directories.len()
                + map.files.len()
                + map.classes.len()
                + map.functions.len()
                + map.surfaces.len()
                + map.docs.len()
                + map.configs.len()
                + map.unresolved.len()
                + map.risk_flags.len(),
        ),
        edges: Some(map.edges.len()),
    }
}

pub(super) fn materialize_exact_store(
    repo: &Path,
    head: &str,
) -> Result<GraphStoreMaterialization, String> {
    let files = filesystem_graph_files(repo)?;
    materialize_verified_store(repo, head, &files)
}

fn materialize_verified_store(
    repo: &Path,
    head: &str,
    files: &BTreeMap<String, GraphFileBytes>,
) -> Result<GraphStoreMaterialization, String> {
    let started = std::time::Instant::now();
    let bytes_read = graph_files_bytes(files);
    let manifest_bytes = files
        .get(GRAPH_MANIFEST_RELPATH)
        .ok_or_else(|| "graph authority manifest is missing during materialization".to_string())?;
    let manifest = GraphAuthorityManifest::decode(&manifest_bytes.bytes)
        .map_err(|error| format!("decode graph authority manifest for caching: {error}"))?;
    let key = GraphStoreCacheKey {
        source_tree_sha256: manifest.source_tree_sha256,
        fragment_manifest_sha256: sha256(&manifest_bytes.bytes),
        engine_version: manifest.engine_version,
        engine_protocol_version: aethyme_engine::daemon::ENGINE_PROTOCOL_VERSION,
        storage_schema_version:
            aethyme_engine::store::redb::graph_store::GRAPH_STORE_SCHEMA_VERSION,
    };
    let key_sha256 = key.digest()?;
    let cache = GraphStoreArtifactCache::for_environment(repo);
    let entry = cache.as_ref().and_then(|cache| cache.acquire(key).ok());
    if let Some(entry) = &entry
        && let Ok(Some(artifact)) = entry.lookup()
        && let Ok(metadata) = GraphStore::install_cached_artifact(repo, &artifact.path, head)
    {
        return Ok(GraphStoreMaterialization {
            phase: aethyme_graph_storage::GraphPhaseObservation {
                elapsed_us: started.elapsed().as_micros(),
                bytes_read: artifact.bytes,
                bytes_written: file_len(&GraphStore::final_path(repo)),
            },
            counts: GraphEntityCounts {
                files: Some(metadata.file_count as usize),
                nodes: None,
                edges: None,
            },
            cache: GraphMaterializationCache {
                status: GraphMaterializationCacheStatus::Hit,
                key_sha256: Some(key_sha256),
                artifact_bytes: artifact.bytes,
            },
        });
    }

    let exact = ExactFragmentRepository::from_committed_files(files)?;
    let (mut map, _) = aethyme_engine::map::RepositoryMap::build_from_fragments(&exact.root)?;
    let counts = graph_counts(&map);
    map.snapshot.root = repo
        .canonicalize()
        .map_err(|error| format!("resolve graph store target: {error}"))?
        .to_string_lossy()
        .into_owned();
    aethyme_engine::index_store::materialize_graph_store(repo, &map, head)?;
    let store_path = GraphStore::final_path(repo);
    let artifact_bytes = file_len(&store_path);
    let cache_status = match &entry {
        Some(entry) if entry.store(&store_path).is_ok() => {
            GraphMaterializationCacheStatus::MissStored
        }
        Some(_) => GraphMaterializationCacheStatus::MissUnstored,
        None if cache.is_some() => GraphMaterializationCacheStatus::MissUnstored,
        None => GraphMaterializationCacheStatus::Unavailable,
    };
    Ok(GraphStoreMaterialization {
        phase: aethyme_graph_storage::GraphPhaseObservation {
            elapsed_us: started.elapsed().as_micros(),
            bytes_read,
            bytes_written: artifact_bytes,
        },
        counts,
        cache: GraphMaterializationCache {
            status: cache_status,
            key_sha256: Some(key_sha256),
            artifact_bytes,
        },
    })
}
