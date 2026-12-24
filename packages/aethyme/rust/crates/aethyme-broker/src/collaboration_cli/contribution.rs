//! Public, bounded CLI surface for appending one exact capture-operation revision.

use super::{Failure, Output};
use crate::collaboration_capture::OperationId;
use crate::collaboration_identity_store::{self as identity_store, ContributionRevisionRequest};
use crate::collaboration_state::{CollaborationRoot, CollaborationStore};
use aethyme_contracts::experimental_v0::brief::Brief;
use aethyme_contracts::experimental_v0::canonical_json::{self, Object, Value};
use aethyme_contracts::experimental_v0::{FileOperation, RecordId};
use serde_json::json;
use std::path::Path;

mod arguments;
mod encoding;
mod file_operations;
mod revise;

use arguments::parse_args;
use arguments::read_brief;
use encoding::invalid_file_operations;
use encoding::lower_hex_nibble;
use file_operations::parse_file_operations;
pub(super) use revise::revise;
#[cfg(test)]
use revise::revise_with_root;

const SCHEMA: &str = "aethyme.collab-contribution-revise/experimental-v0";

const FILE_OPERATIONS_SCHEMA: &str = "aethyme.collab-file-operations/experimental-v0";

const MAX_FILE_OPERATIONS_BYTES: u64 = canonical_json::MAX_DOCUMENT_BYTES as u64;

const MAX_DEPENDENCIES: usize = canonical_json::MAX_CONTAINER_ENTRIES;

#[cfg(test)]
fn revise_at_root(
    main_root: &Path,
    rest: &[&str],
    root: &CollaborationRoot,
) -> Result<Output, Failure> {
    revise_with_root(main_root, rest, Some(root))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collaboration_cli::project_test_support::BoundProjectFixture;
    use crate::collaboration_identity_store::{self as identity_store, IdentityStateResolution};
    use crate::collaboration_state::CollaborationRoot;
    use aethyme_contracts::experimental_v0::ContributionId;
    use std::process::Command;

    fn run_at_fixture(
        fixture: &BoundProjectFixture,
        root: &CollaborationRoot,
        args: &[&str],
    ) -> Result<Output, Failure> {
        revise_at_root(fixture.repo_path(), args, root)
    }

    fn current_head(fixture: &BoundProjectFixture, contribution_id: &str) -> String {
        fixture.store().read_connection().query_row(
            "SELECT revision_record_id FROM contribution_revision_heads WHERE contribution_id=?1",
            [contribution_id],
            |row| row.get(0),
        ).expect("contribution revision head")
    }

    fn resolve_output(
        fixture: &BoundProjectFixture,
        output: &serde_json::Value,
    ) -> identity_store::ResolvedContributionRevision {
        let record_id = RecordId::parse(output["revision_record_id"].as_str().unwrap()).unwrap();
        let digest = crate::collaboration_archive::parse_digest(
            output["revision_object_sha256"].as_str().unwrap(),
        )
        .unwrap();
        let contribution_id =
            ContributionId::parse(output["contribution_id"].as_str().unwrap()).unwrap();
        identity_store::resolve_bound_contribution_revision(
            fixture.store(),
            &fixture.binding,
            &record_id,
            digest,
            &contribution_id,
        )
        .expect("resolve exact public revision")
    }

    fn git(repo: &Path, args: &[&str]) {
        let output = Command::new("git")
            .args([
                "-c",
                "user.name=Aethyme Fixture",
                "-c",
                "user.email=fixture@aethyme.invalid",
            ])
            .args(args)
            .current_dir(repo)
            .output()
            .expect("run git fixture command");
        assert!(
            output.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn public_handler_creates_rationale_only_revisions_and_old_retry_does_not_rewind_head() {
        let mut fixture = BoundProjectFixture::new().expect("real project enrollment and bind");
        let base = fixture.bootstrap_commit.clone();
        let result = fixture
            .commit_file("a.txt", b"updated after approved binding\n")
            .expect("commit result snapshot");
        fixture
            .capture_operation("op-revision-cli", &base, &result)
            .expect("committed capture operation");
        let root = CollaborationRoot::under_host_state(fixture.host.path());
        let files = tempfile::tempdir().expect("decision files");
        let brief_a = files.path().join("brief-a.json");
        let brief_b = files.path().join("brief-b.json");
        std::fs::write(&brief_a, br#"{"intent":"The first rationale."}"#)
            .expect("write first decision");
        std::fs::write(&brief_b, br#"{"intent":"A revised rationale."}"#)
            .expect("write revised decision");
        let brief_a = brief_a.to_str().expect("UTF-8 fixture path");
        let brief_b = brief_b.to_str().expect("UTF-8 fixture path");

        let first = run_at_fixture(
            &fixture,
            &root,
            &["--operation", "op-revision-cli", "--brief-file", brief_a],
        )
        .expect("first public revision")
        .0;
        let first_revision = first["revision_record_id"]
            .as_str()
            .expect("revision ID")
            .to_string();
        let contribution_id = first["contribution_id"]
            .as_str()
            .expect("logical contribution ID")
            .to_string();
        assert_eq!(current_head(&fixture, &contribution_id), first_revision);

        let revised = run_at_fixture(
            &fixture,
            &root,
            &["--operation", "op-revision-cli", "--brief-file", brief_b],
        )
        .expect("rationale-only revision")
        .0;
        let revised_id = revised["revision_record_id"]
            .as_str()
            .expect("revision ID")
            .to_string();
        assert_ne!(first_revision, revised_id);
        assert_eq!(revised["contribution_id"], contribution_id);
        assert_eq!(first["base_snapshot"], revised["base_snapshot"]);
        assert_eq!(first["result_snapshot"], revised["result_snapshot"]);
        assert_eq!(first["source_change_count"], revised["source_change_count"]);
        assert_ne!(first["brief_record_id"], revised["brief_record_id"]);
        assert_eq!(current_head(&fixture, &contribution_id), revised_id);

        let retry_old = run_at_fixture(
            &fixture,
            &root,
            &["--operation", "op-revision-cli", "--brief-file", brief_a],
        )
        .expect("exact retry of the first immutable revision")
        .0;
        assert_eq!(retry_old["revision_record_id"], first_revision);
        assert_eq!(current_head(&fixture, &contribution_id), revised_id);

        let retry_current = run_at_fixture(
            &fixture,
            &root,
            &["--operation", "op-revision-cli", "--brief-file", brief_b],
        )
        .expect("exact retry of current immutable revision")
        .0;
        assert_eq!(retry_current["revision_record_id"], revised_id);
        assert_eq!(current_head(&fixture, &contribution_id), revised_id);
    }

    #[test]
    fn two_real_clone_bindings_resolve_the_same_bootstrap_file_identity_map() {
        let fixture = BoundProjectFixture::new().expect("real project enrollment and bind");
        let clone = fixture.clone_and_bind().expect("second clone binding");
        assert_eq!(fixture.binding.project_id(), clone.binding.project_id());
        let original = identity_store::resolve_project_file_identity_state(
            fixture.store(),
            &fixture.binding,
            &fixture.bootstrap_snapshot,
        )
        .expect("original bootstrap map");
        let cloned = identity_store::resolve_project_file_identity_state(
            &clone.store,
            &clone.binding,
            &clone.bootstrap_snapshot,
        )
        .expect("clone bootstrap map");
        let original = match original {
            IdentityStateResolution::Bootstrap(state) => state,
            other => panic!("expected bootstrap map, got {other:?}"),
        };
        let cloned = match cloned {
            IdentityStateResolution::Bootstrap(state) => state,
            other => panic!("expected bootstrap map, got {other:?}"),
        };
        assert_eq!(original.snapshot_id(), cloned.snapshot_id());
        assert_eq!(original.state(), cloned.state());
    }

    /// Plan T03, negative half: a clone with the same origin URL and the same
    /// anchor source that enrolls on its own instead of binding the approved
    /// descriptor is a different project, and its exact FileIds do not align.
    #[test]
    fn same_origin_clone_enrolled_independently_gets_disjoint_file_identities() {
        let fixture = BoundProjectFixture::new().expect("real project enrollment and bind");
        let independent = fixture
            .clone_and_enroll_independently()
            .expect("independent clone enrollment");
        assert_ne!(
            fixture.binding.project_id(),
            independent.binding.project_id(),
            "a shared origin URL and identical source never merge project identity"
        );
        let resolve = |fixture: &BoundProjectFixture| {
            match identity_store::resolve_project_file_identity_state(
                fixture.store(),
                &fixture.binding,
                &fixture.bootstrap_snapshot,
            )
            .expect("bootstrap identity map")
            {
                IdentityStateResolution::Bootstrap(state) => state,
                other => panic!("expected bootstrap map, got {other:?}"),
            }
        };
        let original = resolve(&fixture);
        let separate = resolve(&independent);
        let original_id = original
            .state()
            .file_id(b"a.txt")
            .expect("original enrolled a.txt");
        let separate_id = separate
            .state()
            .file_id(b"a.txt")
            .expect("independent clone enrolled a.txt");
        assert_ne!(
            original_id, separate_id,
            "identical path and bytes align only under one approved descriptor"
        );
    }

    #[test]
    fn public_handler_applies_valid_rename_and_exact_dependency_updates() {
        let mut fixture = BoundProjectFixture::new().expect("real project enrollment and bind");
        let root = CollaborationRoot::under_host_state(fixture.host.path());
        let base = fixture.bootstrap_commit.clone();

        fixture
            .capture_operation("op-revision-dependency", &base, &base)
            .expect("committed dependency capture operation");
        let dependency =
            run_at_fixture(&fixture, &root, &["--operation", "op-revision-dependency"])
                .expect("public prerequisite revision")
                .0;
        let dependency_id = dependency["revision_record_id"]
            .as_str()
            .expect("prerequisite revision RecordId")
            .to_string();

        std::fs::rename(
            fixture.repo_path().join("a.txt"),
            fixture.repo_path().join("b.txt"),
        )
        .expect("rename tracked file");
        git(fixture.repo_path(), &["add", "--all"]);
        git(
            fixture.repo_path(),
            &["commit", "-q", "-m", "fixture rename"],
        );
        let result = crate::collaboration_archive::pin_commit(fixture.repo_path(), "HEAD")
            .expect("pin rename result");
        fixture
            .capture_operation("op-revision-rename", &base, &result)
            .expect("committed rename capture operation");

        let files = tempfile::tempdir().expect("file-operation fixture");
        let operations = files.path().join("operations.json");
        std::fs::write(
            &operations,
            br#"{"operations":[{"from_hex":"612e747874","kind":"rename","to_hex":"622e747874"}],"schema":"aethyme.collab-file-operations/experimental-v0"}"#,
        )
        .expect("write valid rename operation");
        let operations = operations.to_str().expect("UTF-8 fixture path");

        let renamed = run_at_fixture(
            &fixture,
            &root,
            &[
                "--operation",
                "op-revision-rename",
                "--file-operations",
                operations,
                "--depends-on",
                &dependency_id,
            ],
        )
        .expect("public valid rename revision")
        .0;
        assert_eq!(renamed["depends_on"], json!([dependency_id]));
        let resolved = resolve_output(&fixture, &renamed);
        let rename = resolved
            .identity_transition()
            .changes()
            .iter()
            .find(|change| {
                change
                    .after
                    .as_ref()
                    .is_some_and(|after| after.path.as_slice() == b"b.txt")
            })
            .expect("destination rename transition");
        assert_eq!(rename.relation.as_str(), "explicit_rename");
        assert_eq!(
            resolved.base_state().state().file_id(b"a.txt"),
            resolved.result_state().state().file_id(b"b.txt")
        );

        let cleared = run_at_fixture(
            &fixture,
            &root,
            &["--operation", "op-revision-rename", "--clear-dependencies"],
        )
        .expect("public explicit dependency clear")
        .0;
        assert_eq!(cleared["depends_on"], json!([]));
        assert_eq!(cleared["contribution_id"], renamed["contribution_id"]);
        assert_ne!(cleared["revision_record_id"], renamed["revision_record_id"]);
        assert_eq!(
            current_head(&fixture, renamed["contribution_id"].as_str().unwrap()),
            cleared["revision_record_id"].as_str().unwrap()
        );
    }

    #[test]
    fn an_old_omitted_fields_retry_inherits_the_current_operations_and_dependencies() {
        let mut fixture = BoundProjectFixture::new().expect("real project enrollment and bind");
        let root = CollaborationRoot::under_host_state(fixture.host.path());
        let base = fixture.bootstrap_commit.clone();
        fixture
            .capture_operation("op-revision-hybrid-dependency", &base, &base)
            .expect("dependency capture operation");
        let dependency = run_at_fixture(
            &fixture,
            &root,
            &["--operation", "op-revision-hybrid-dependency"],
        )
        .expect("real dependency revision")
        .0["revision_record_id"]
            .as_str()
            .expect("dependency RecordId")
            .to_string();

        std::fs::rename(
            fixture.repo_path().join("a.txt"),
            fixture.repo_path().join("b.txt"),
        )
        .expect("rename tracked source");
        git(fixture.repo_path(), &["add", "--all"]);
        git(
            fixture.repo_path(),
            &["commit", "-q", "-m", "hybrid retry rename"],
        );
        let result = crate::collaboration_archive::pin_commit(fixture.repo_path(), "HEAD")
            .expect("pin renamed result");
        fixture
            .capture_operation("op-revision-hybrid", &base, &result)
            .expect("retained operation for the renamed source");

        let files = tempfile::tempdir().expect("revision input files");
        let brief_a = files.path().join("brief-a.json");
        let brief_b = files.path().join("brief-b.json");
        let operations = files.path().join("operations.json");
        std::fs::write(&brief_a, br#"{"intent":"Initial rationale."}"#).unwrap();
        std::fs::write(&brief_b, br#"{"intent":"New current rationale."}"#).unwrap();
        std::fs::write(
            &operations,
            br#"{"operations":[{"from_hex":"612e747874","kind":"rename","to_hex":"622e747874"}],"schema":"aethyme.collab-file-operations/experimental-v0"}"#,
        )
        .unwrap();
        let brief_a = brief_a.to_str().unwrap();
        let brief_b = brief_b.to_str().unwrap();
        let operations = operations.to_str().unwrap();

        let initial = run_at_fixture(
            &fixture,
            &root,
            &["--operation", "op-revision-hybrid", "--brief-file", brief_a],
        )
        .expect("initial revision with omitted operation/dependency fields")
        .0;
        assert_eq!(initial["depends_on"], json!([]));

        let current = run_at_fixture(
            &fixture,
            &root,
            &[
                "--operation",
                "op-revision-hybrid",
                "--brief-file",
                brief_b,
                "--file-operations",
                operations,
                "--depends-on",
                &dependency,
            ],
        )
        .expect("revision that changes current operation/dependency fields")
        .0;
        assert_eq!(current["depends_on"], json!([dependency]));
        assert_ne!(current["revision_record_id"], initial["revision_record_id"]);

        let retried_old_input = run_at_fixture(
            &fixture,
            &root,
            &["--operation", "op-revision-hybrid", "--brief-file", brief_a],
        )
        .expect("an omitted-field retry inherits the current head")
        .0;
        assert_eq!(
            retried_old_input["brief_record_id"],
            initial["brief_record_id"]
        );
        assert_eq!(retried_old_input["depends_on"], json!([dependency]));
        assert_ne!(
            retried_old_input["revision_record_id"], initial["revision_record_id"],
            "the old command input does not pin the omitted fields to its historical revision"
        );
        assert_ne!(
            retried_old_input["revision_record_id"],
            current["revision_record_id"]
        );
        let resolved = resolve_output(&fixture, &retried_old_input);
        assert!(
            resolved
                .identity_transition()
                .changes()
                .iter()
                .any(|change| change.relation.as_str() == "explicit_rename")
        );
        assert_eq!(
            current_head(
                &fixture,
                retried_old_input["contribution_id"].as_str().unwrap()
            ),
            retried_old_input["revision_record_id"].as_str().unwrap()
        );
    }

    #[test]
    fn distinct_capture_operations_for_the_same_pair_mint_distinct_contributions() {
        let mut fixture = BoundProjectFixture::new().expect("real project enrollment and bind");
        let root = CollaborationRoot::under_host_state(fixture.host.path());
        let same = fixture.bootstrap_commit.clone();
        fixture
            .capture_operation("op-revision-same-pair-a", &same, &same)
            .expect("first same-pair capture operation");
        fixture
            .capture_operation("op-revision-same-pair-b", &same, &same)
            .expect("second same-pair capture operation");

        let first = run_at_fixture(&fixture, &root, &["--operation", "op-revision-same-pair-a"])
            .expect("first same-pair logical contribution")
            .0;
        let second = run_at_fixture(&fixture, &root, &["--operation", "op-revision-same-pair-b"])
            .expect("second same-pair logical contribution")
            .0;

        assert_eq!(first["capture_record_id"], second["capture_record_id"]);
        assert_ne!(first["contribution_id"], second["contribution_id"]);
        assert_ne!(first["revision_record_id"], second["revision_record_id"]);
        assert_eq!(first["base_snapshot"], second["base_snapshot"]);
        assert_eq!(first["result_snapshot"], second["result_snapshot"]);
    }

    #[test]
    fn malformed_source_operations_and_dependencies_are_rejected_before_store_access() {
        let fixture = BoundProjectFixture::new().expect("real project enrollment and bind");
        let root = CollaborationRoot::under_host_state(fixture.host.path());
        let files = tempfile::tempdir().expect("operation file");
        let operations = files.path().join("operations.json");
        std::fs::write(&operations,
            br#"{"schema":"aethyme.collab-file-operations/experimental-v0","operations":[{"kind":"rename","from_hex":"61","to_hex":"6G"}]}"#,
        ).expect("write malformed operation");
        let operations = operations.to_str().expect("UTF-8 fixture path");
        let bad_operation = run_at_fixture(
            &fixture,
            &root,
            &[
                "--operation",
                "op-revision-cli",
                "--file-operations",
                operations,
            ],
        )
        .expect_err("invalid path hex is refused");
        assert_eq!(bad_operation.code, "invalid_file_operations");

        let bad_dependency = run_at_fixture(
            &fixture,
            &root,
            &[
                "--operation",
                "op-revision-cli",
                "--depends-on",
                "not-a-record",
            ],
        )
        .expect_err("invalid dependency ID is refused");
        assert_eq!(bad_dependency.code, "invalid_record_id");
        let revisions: i64 = fixture
            .store()
            .read_connection()
            .query_row("SELECT count(*) FROM contribution_revisions", [], |row| {
                row.get(0)
            })
            .expect("read unchanged revision history");
        assert_eq!(revisions, 0);
    }
}
