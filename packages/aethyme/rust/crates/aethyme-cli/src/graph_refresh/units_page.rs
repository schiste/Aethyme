//! Paged listing of committed graph units.

use super::*;

pub(super) fn read_units_page(
    repo_hint: &Path,
    requested_revision: Option<&str>,
    requested_cursor: Option<&str>,
    limit: usize,
) -> Result<GraphUnitsPage, String> {
    if limit > UNITS_PAGE_MAX {
        return Err(format!("--limit must not exceed {UNITS_PAGE_MAX}"));
    }
    let repository = GitRepo::discover(repo_hint).map_err(|error| error.to_string())?;
    let root = repository.root();
    let head = repository
        .head_commit()
        .map_err(|error| error.to_string())?;
    let revision = match requested_revision {
        Some(requested) => git(
            root,
            &["rev-parse", "--verify", &format!("{requested}^{{commit}}")],
        )?,
        None => head.clone(),
    };
    if revision != head {
        return Err(format!(
            "requested revision {revision} does not match committed graph HEAD {head}"
        ));
    }

    let coverage_bytes = committed_artifact(root, GRAPH_COVERAGE_RELPATH)?;
    let coverage = serde_json::from_slice::<GraphCoverage>(&coverage_bytes)
        .map_err(|error| format!("decode committed graph coverage: {error}"))?;
    coverage
        .validate()
        .map_err(|error| format!("validate committed graph coverage: {error}"))?;
    if !coverage.available {
        return Err(format!(
            "committed graph coverage is unavailable: {}",
            coverage.gaps.join(", ")
        ));
    }
    if coverage.source_revision.is_none()
        || coverage.indexed_revision.is_none()
        || coverage.source_revision != coverage.indexed_revision
    {
        return Err("committed graph coverage has mismatched source revisions".into());
    }
    let indexed_revision = coverage
        .indexed_revision
        .clone()
        .ok_or_else(|| "committed graph coverage has no indexed revision".to_string())?;
    // A graph-output commit changes Git's HEAD after refresh execution, while
    // the artifact correctly remains bound to the source commit that was
    // indexed.  The source-tree check below is the freshness authority for
    // that normal lifecycle transition.
    let source_tree_digest = committed_source_tree_digest(root, &head)
        .map_err(|error| format!("resolve committed source tree: {error}"))?;
    if coverage.source_tree_sha256.as_deref() != Some(source_tree_digest.as_str())
        || coverage.indexed_tree_sha256.as_deref() != Some(source_tree_digest.as_str())
    {
        return Err("committed graph coverage does not match the current source tree".into());
    }
    if coverage.engine_version != env!("CARGO_PKG_VERSION") {
        return Err("committed graph coverage was produced by another engine version".into());
    }

    let units_bytes = committed_artifact(root, GRAPH_UNITS_RELPATH)?;
    let mut units = decode_units(&units_bytes)
        .map_err(|error| format!("decode committed graph units: {error}"))?;
    aethyme_graph_storage::sort_units(&mut units);
    if coverage.unit_count != units.len() as u64 {
        return Err(format!(
            "committed graph coverage reports {} units, but the units artifact contains {}",
            coverage.unit_count,
            units.len()
        ));
    }

    let cursor = requested_cursor.map(decode_unit_cursor).transpose()?;
    if let Some(cursor) = &cursor {
        if cursor.schema_version != PLAN_SCHEMA_VERSION {
            return Err("unit cursor schema is unsupported".into());
        }
        if cursor.source_revision != revision {
            return Err("unit cursor revision does not match committed graph HEAD".into());
        }
    }
    let units = units
        .into_iter()
        .filter(|unit| {
            let Some(cursor) = &cursor else {
                return true;
            };
            unit.path.as_str() > cursor.path.as_str()
                || unit.path == cursor.path && unit.start.byte_offset > cursor.start_offset
        })
        .collect::<Vec<_>>();
    let mut end = limit.min(units.len());
    if end < units.len() && end > 0 {
        let last_path = &units[end - 1].path;
        let last_offset = units[end - 1].start.byte_offset;
        while end < units.len()
            && units[end].path == *last_path
            && units[end].start.byte_offset == last_offset
        {
            end += 1;
        }
    }
    let items = units[..end].to_vec();
    let next_cursor = if end < units.len() {
        items.last().map(|unit| {
            encode_unit_cursor(&UnitCursor {
                schema_version: PLAN_SCHEMA_VERSION,
                source_revision: revision.clone(),
                path: unit.path.clone(),
                start_offset: unit.start.byte_offset,
            })
        })
    } else {
        None
    };

    Ok(GraphUnitsPage {
        schema_version: PLAN_SCHEMA_VERSION,
        source_revision: revision.clone(),
        indexed_revision,
        coverage_mode: coverage.coverage_mode,
        safe_to_use: coverage.safe_to_use,
        gaps: coverage.gaps,
        items,
        next_cursor: next_cursor.transpose()?,
    })
}

fn encode_unit_cursor(cursor: &UnitCursor) -> Result<String, String> {
    let bytes = serde_json::to_vec(cursor).map_err(|error| error.to_string())?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn decode_unit_cursor(encoded: &str) -> Result<UnitCursor, String> {
    if encoded.is_empty() || encoded.len() > 16_384 || !encoded.len().is_multiple_of(2) {
        return Err("unit cursor is malformed".into());
    }
    let mut bytes = Vec::with_capacity(encoded.len() / 2);
    for pair in encoded.as_bytes().as_chunks::<2>().0 {
        let text = std::str::from_utf8(pair).map_err(|_| "unit cursor is not hexadecimal")?;
        let byte = u8::from_str_radix(text, 16).map_err(|_| "unit cursor is not hexadecimal")?;
        bytes.push(byte);
    }
    serde_json::from_slice(&bytes).map_err(|error| format!("decode unit cursor: {error}"))
}
