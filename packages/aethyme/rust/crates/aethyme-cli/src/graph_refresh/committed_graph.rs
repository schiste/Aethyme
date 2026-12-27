//! Graph files and artifacts read from committed `HEAD`.

use super::*;

pub(super) fn committed_graph_files(
    repo: &Path,
) -> Result<BTreeMap<String, GraphFileBytes>, String> {
    let output = git_bytes(
        repo,
        &["ls-tree", "-r", "-z", "HEAD", "--", ".aethyme/graph"],
    )?;
    let mut entries = Vec::new();
    for row in output
        .split(|byte| *byte == 0)
        .filter(|row| !row.is_empty())
    {
        let row = std::str::from_utf8(row)
            .map_err(|_| "committed graph contains a non-UTF-8 path".to_string())?;
        let (metadata, path) = row
            .split_once('\t')
            .ok_or_else(|| "invalid git ls-tree graph record".to_string())?;
        let mut metadata = metadata.split_whitespace();
        let mode = metadata
            .next()
            .ok_or_else(|| "missing graph file mode".to_string())?
            .to_string();
        let kind = metadata
            .next()
            .ok_or_else(|| "missing graph object kind".to_string())?;
        let oid = metadata
            .next()
            .ok_or_else(|| "missing graph object id".to_string())?
            .to_string();
        if kind != "blob" || oid.len() < 40 || !oid.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(format!("invalid committed graph object for {path}"));
        }
        entries.push((path.to_string(), mode, oid));
    }

    let blobs = git_blob_batch(repo, entries.iter().map(|(_, _, oid)| oid.as_str()))?;
    let mut files = BTreeMap::new();
    for ((path, mode, _), bytes) in entries.into_iter().zip(blobs) {
        files.insert(path, GraphFileBytes { bytes, mode });
    }
    Ok(files)
}

pub(super) fn committed_coverage(
    repo: &Path,
    files: &BTreeMap<String, GraphFileBytes>,
    head: &str,
    running_version: &str,
) -> GraphCoverage {
    let Some(file) = files.get(GRAPH_COVERAGE_RELPATH) else {
        return GraphCoverage::unavailable(running_version);
    };
    let coverage = match serde_json::from_slice::<GraphCoverage>(&file.bytes) {
        Ok(coverage) => coverage,
        Err(_) => {
            return GraphCoverage::unavailable_with_gap(
                running_version,
                "coverage_artifact_invalid",
            );
        }
    };
    if coverage.validate().is_err() {
        return GraphCoverage::unavailable_with_gap(running_version, "coverage_artifact_invalid");
    }
    if !coverage.available {
        return coverage;
    }
    if coverage.source_revision.is_none()
        || coverage.indexed_revision.is_none()
        || coverage.source_revision != coverage.indexed_revision
    {
        return GraphCoverage::unavailable_with_gap(running_version, "coverage_revision_mismatch");
    }
    if coverage.engine_version != running_version {
        return GraphCoverage::unavailable_with_gap(
            running_version,
            "coverage_engine_version_mismatch",
        );
    }
    let source_tree_digest = match committed_source_tree_digest(repo, head) {
        Ok(digest) => digest,
        Err(_) => {
            return GraphCoverage::unavailable_with_gap(
                running_version,
                "coverage_tree_unavailable",
            );
        }
    };
    if coverage.source_tree_sha256.as_deref() != Some(source_tree_digest.as_str())
        || coverage.indexed_tree_sha256.as_deref() != Some(source_tree_digest.as_str())
    {
        return GraphCoverage::unavailable_with_gap(running_version, "coverage_tree_mismatch");
    }
    if !files.contains_key(GRAPH_UNITS_RELPATH) {
        return GraphCoverage::unavailable_with_gap(running_version, "units_artifact_missing");
    }
    coverage
}

pub(super) fn committed_artifact(repo: &Path, path: &str) -> Result<Vec<u8>, String> {
    git_bytes(repo, &["show", &format!("HEAD:{path}")])
}

pub(super) fn git_blob_batch<'a>(
    repo: &Path,
    object_ids: impl IntoIterator<Item = &'a str>,
) -> Result<Vec<Vec<u8>>, String> {
    let object_ids = object_ids
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    if object_ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut child = Command::new("git")
        .args(["cat-file", "--batch"])
        .current_dir(repo)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("git cat-file --batch: {error}"))?;
    let mut input = child
        .stdin
        .take()
        .ok_or_else(|| "git cat-file --batch stdin is unavailable".to_string())?;
    let requested_object_ids = object_ids.clone();
    let writer = std::thread::spawn(move || {
        for object_id in requested_object_ids {
            input
                .write_all(object_id.as_bytes())
                .and_then(|_| input.write_all(b"\n"))
                .map_err(|error| format!("write git cat-file batch request: {error}"))?;
        }
        Ok::<(), String>(())
    });
    let output = child
        .wait_with_output()
        .map_err(|error| format!("wait for git cat-file --batch: {error}"))?;
    writer
        .join()
        .map_err(|_| "git cat-file batch request writer panicked".to_string())??;
    if !output.status.success() {
        return Err(format!(
            "git cat-file --batch: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }

    let mut offset = 0usize;
    let mut blobs = Vec::with_capacity(object_ids.len());
    for expected_oid in object_ids {
        let header_end = output.stdout[offset..]
            .iter()
            .position(|byte| *byte == b'\n')
            .map(|position| offset + position)
            .ok_or_else(|| "git cat-file batch response has no header terminator".to_string())?;
        let header = std::str::from_utf8(&output.stdout[offset..header_end])
            .map_err(|_| "git cat-file batch response header is not UTF-8".to_string())?;
        let mut fields = header.split_whitespace();
        let actual_oid = fields.next().unwrap_or_default();
        let kind = fields.next().unwrap_or_default();
        let size = fields
            .next()
            .ok_or_else(|| format!("git cat-file omitted size for {expected_oid}"))?
            .parse::<usize>()
            .map_err(|_| format!("git cat-file returned invalid size for {expected_oid}"))?;
        if actual_oid != expected_oid || kind != "blob" || fields.next().is_some() {
            return Err(format!(
                "git cat-file returned invalid object for {expected_oid}"
            ));
        }
        let content_start = header_end + 1;
        let content_end = content_start
            .checked_add(size)
            .filter(|end| *end < output.stdout.len())
            .ok_or_else(|| format!("git cat-file truncated object {expected_oid}"))?;
        if output.stdout[content_end] != b'\n' {
            return Err(format!("git cat-file omitted delimiter for {expected_oid}"));
        }
        blobs.push(output.stdout[content_start..content_end].to_vec());
        offset = content_end + 1;
    }
    if offset != output.stdout.len() {
        return Err("git cat-file returned unexpected trailing bytes".into());
    }
    Ok(blobs)
}
