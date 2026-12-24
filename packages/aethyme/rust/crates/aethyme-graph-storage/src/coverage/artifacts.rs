//! Writing both artifacts atomically and reading the coverage record back.

use std::path::{Path, PathBuf};

use super::{
    CoverageArtifactError, GRAPH_COVERAGE_RELPATH, GRAPH_UNITS_RELPATH, GraphCoverage, GraphUnit,
    sort_units,
};

/// Write both artifacts atomically.  The units are sorted here even when the
/// caller already sorted them, making byte determinism a storage guarantee.
pub fn write_coverage_artifacts(
    repo_root: &Path,
    coverage: &GraphCoverage,
    units: &[GraphUnit],
) -> Result<(PathBuf, PathBuf), CoverageArtifactError> {
    coverage.validate()?;
    let coverage_path = repo_root.join(GRAPH_COVERAGE_RELPATH);
    let units_path = repo_root.join(GRAPH_UNITS_RELPATH);

    let mut coverage_bytes = serde_json::to_vec_pretty(coverage)
        .map_err(|error| CoverageArtifactError::Encode(error.to_string()))?;
    coverage_bytes.push(b'\n');

    let mut canonical_units = units.to_vec();
    sort_units(&mut canonical_units);
    let mut units_bytes = Vec::new();
    for unit in canonical_units {
        let line = serde_json::to_vec(&unit)
            .map_err(|error| CoverageArtifactError::Encode(error.to_string()))?;
        units_bytes.extend_from_slice(&line);
        units_bytes.push(b'\n');
    }

    crate::disk::atomic_write(repo_root, &coverage_path, &coverage_bytes).map_err(|source| {
        CoverageArtifactError::Io {
            path: coverage_path.clone(),
            source,
        }
    })?;
    crate::disk::atomic_write(repo_root, &units_path, &units_bytes).map_err(|source| {
        CoverageArtifactError::Io {
            path: units_path.clone(),
            source,
        }
    })?;
    Ok((coverage_path, units_path))
}

pub fn read_coverage(repo_root: &Path) -> Result<GraphCoverage, CoverageArtifactError> {
    let path = repo_root.join(GRAPH_COVERAGE_RELPATH);
    let bytes = std::fs::read(&path).map_err(|source| CoverageArtifactError::Io {
        path: path.clone(),
        source,
    })?;
    let coverage: GraphCoverage = serde_json::from_slice(&bytes)
        .map_err(|error| CoverageArtifactError::Decode(error.to_string()))?;
    coverage.validate()?;
    Ok(coverage)
}
