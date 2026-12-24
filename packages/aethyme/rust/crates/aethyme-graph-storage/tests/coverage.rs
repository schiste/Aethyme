//! Coverage and code-unit artifacts on disk.

use aethyme_graph_storage::{
    CoverageArtifactError, CoverageBucket, CoverageFileStatus, GRAPH_COVERAGE_RELPATH,
    GRAPH_UNITS_RELPATH, GraphCoverage, GraphUnit, UnitCoverageStatus, UnitPosition, decode_units,
    read_coverage, read_units, write_coverage_artifacts,
};

fn safe() -> GraphCoverage {
    let mut coverage = GraphCoverage::unavailable("v1");
    coverage.available = true;
    coverage.safe_to_use = true;
    coverage.gaps.clear();
    coverage.source_revision = Some("r".into());
    coverage.indexed_revision = Some("r".into());
    coverage.source_tree_sha256 = Some("t".into());
    coverage.indexed_tree_sha256 = Some("t".into());
    coverage
}

fn unit(path: &str, offset: u64) -> GraphUnit {
    let position = |byte_offset| UnitPosition {
        line: 1,
        byte_offset,
    };
    GraphUnit {
        path: path.into(),
        symbol_identity: None,
        kind: "function".into(),
        language: "rust".into(),
        parser: None,
        start: position(offset),
        end: position(offset + 1),
        content_digest: "d".into(),
        graph_node_ref: "n".into(),
        coverage_status: UnitCoverageStatus::Parsed,
    }
}

#[test]
fn a_bucket_counts_each_status_and_exclusions_separately() {
    let mut bucket = CoverageBucket::default();
    for (status, bytes) in [
        (CoverageFileStatus::Parsed, 1),
        (CoverageFileStatus::Partial, 2),
        (CoverageFileStatus::Unsupported, 4),
        (CoverageFileStatus::NonCode, 8),
    ] {
        bucket.observe(status, bytes);
    }
    bucket.observe_excluded(16);
    let expected = CoverageBucket {
        files: 4,
        bytes: 31,
        parsed: 1,
        partial: 1,
        unsupported: 1,
        non_code: 1,
        excluded: 1,
    };
    assert_eq!(bucket, expected);
}

#[test]
fn the_contract_refuses_claims_the_artifact_cannot_back() {
    safe().validate().unwrap();
    let gap = GraphCoverage::unavailable_with_gap("v1", "no_index");
    assert_eq!(gap.gaps, ["no_index"]);
    gap.validate().unwrap();

    let refused = |edit: fn(&mut GraphCoverage), message: &str| {
        let mut coverage = safe();
        edit(&mut coverage);
        assert_eq!(coverage.validate().unwrap_err().to_string(), message);
    };
    refused(
        |c| c.schema_version = 2,
        "coverage artifact schema 2 is unsupported (expected 1)",
    );
    let unbound = "invalid coverage artifact: available coverage must carry source_revision \
                   and indexed_revision";
    refused(|c| c.source_revision = None, unbound);
    refused(|c| c.indexed_revision = None, unbound);
    refused(
        |c| c.available = false,
        "invalid coverage artifact: unavailable coverage cannot be safe to use",
    );
    let unsafe_claim =
        "invalid coverage artifact: safe coverage must have matching revisions and no gaps";
    refused(|c| c.indexed_revision = Some("s".into()), unsafe_claim);
    refused(|c| c.source_tree_sha256 = None, unsafe_claim);
    refused(|c| c.indexed_tree_sha256 = None, unsafe_claim);
    refused(|c| c.indexed_tree_sha256 = Some("u".into()), unsafe_claim);
    refused(|c| c.gaps.push("g".into()), unsafe_claim);
}

#[test]
fn artifacts_round_trip_with_units_in_canonical_order() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    let units = [unit("b.rs", 0), unit("a.rs", 9), unit("a.rs", 1)];
    let (coverage_path, units_path) = write_coverage_artifacts(root, &safe(), &units).unwrap();
    assert_eq!(coverage_path, root.join(GRAPH_COVERAGE_RELPATH));
    assert_eq!(units_path, root.join(GRAPH_UNITS_RELPATH));
    assert_eq!(read_coverage(root).unwrap(), safe());
    let read = read_units(root).unwrap();
    assert_eq!(read, [unit("a.rs", 1), unit("a.rs", 9), unit("b.rs", 0)]);
    let text = std::fs::read_to_string(units_path).unwrap();
    let decoded = decode_units(format!("\n{text}  \n").as_bytes()).unwrap();
    assert_eq!(decoded, read);
}

#[test]
fn invalid_coverage_is_never_written() {
    let repo = tempfile::tempdir().unwrap();
    let mut coverage = safe();
    coverage.schema_version = 0;
    assert!(write_coverage_artifacts(repo.path(), &coverage, &[]).is_err());
    assert!(!repo.path().join(".aethyme").exists());
}

#[test]
fn missing_and_damaged_artifacts_are_errors() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    let is_io = |error: CoverageArtifactError| {
        assert!(matches!(error, CoverageArtifactError::Io { .. }), "{error}");
        assert!(error.to_string().starts_with("coverage artifact I/O at"));
    };
    is_io(read_coverage(root).unwrap_err());
    is_io(read_units(root).unwrap_err());

    std::fs::create_dir_all(root.join(".aethyme/graph")).unwrap();
    std::fs::write(root.join(GRAPH_COVERAGE_RELPATH), "{").unwrap();
    let error = read_coverage(root).unwrap_err();
    assert!(matches!(error, CoverageArtifactError::Decode(_)), "{error}");

    let mut invalid = safe();
    invalid.available = false;
    let bytes = serde_json::to_vec(&invalid).unwrap();
    std::fs::write(root.join(GRAPH_COVERAGE_RELPATH), bytes).unwrap();
    assert!(matches!(
        read_coverage(root),
        Err(CoverageArtifactError::Invalid(_))
    ));

    assert!(matches!(
        decode_units(&[0xff]),
        Err(CoverageArtifactError::Decode(_))
    ));
    let error = decode_units(b"\n{}\n").unwrap_err();
    assert!(
        matches!(error, CoverageArtifactError::Unit { line: 2, .. }),
        "{error}"
    );
}

#[test]
fn a_destination_that_is_a_directory_fails_with_its_path() {
    for relative in [GRAPH_COVERAGE_RELPATH, GRAPH_UNITS_RELPATH] {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(repo.path().join(relative)).unwrap();
        let error = write_coverage_artifacts(repo.path(), &safe(), &[]).unwrap_err();
        let CoverageArtifactError::Io { path, .. } = error else {
            panic!("expected an I/O error, got {error}");
        };
        assert_eq!(path, repo.path().join(relative));
    }
}
