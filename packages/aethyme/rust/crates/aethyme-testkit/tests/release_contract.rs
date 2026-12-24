use std::path::{Path, PathBuf};
use std::process::Command;

use aethyme_testkit::bins::{aethyme_bin, engine_bin};
use aethyme_testkit::paths::rust_workspace_root;

const RELEASE_BINARY_DIR_ENV: &str = "AETHYME_RELEASE_BINARY_DIR";
const RELEASE_HELPER_BINARY_DIR_ENV: &str = "AETHYME_RELEASE_HELPER_BINARY_DIR";

const PRODUCTION_CRATES: &[&str] = &[
    "aethyme-broker",
    "aethyme-cli",
    "aethyme-config",
    "aethyme-engine",
    // The library half of the engine: package `aethyme-engine-core`.
    "aethyme-engine/src",
    "aethyme-enhance",
    "aethyme-graph-indexer",
    "aethyme-graph-schema",
    "aethyme-graph-storage",
    "aethyme-producers",
    "aethyme-quality",
];

fn manifest(path: &Path) -> toml::Value {
    toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn workflow_step_block<'a>(workflow: &'a str, name: &str) -> &'a str {
    let marker = format!("      - name: {name}\n");
    let start = workflow
        .find(&marker)
        .unwrap_or_else(|| panic!("workflow step {name:?} is missing"));
    let tail = &workflow[start..];
    let end = tail[marker.len()..]
        .find("\n      - name:")
        .map(|end| marker.len() + end)
        .unwrap_or(tail.len());
    &tail[..end]
}

/// release.yml followed by the shared build action, re-indented by two spaces
/// so its steps sit at the depth of a job's steps and the step helpers work on
/// both. The build steps live in the action; the workflow only calls it.
fn release_with_build_steps() -> String {
    let root = aethyme_testkit::paths::repo_root();
    let workflow = std::fs::read_to_string(root.join(".github/workflows/release.yml")).unwrap();
    let action =
        std::fs::read_to_string(root.join(".github/actions/build-release-target/action.yml"))
            .unwrap();
    let steps = action
        .split("\n  steps:\n")
        .nth(1)
        .expect("the build action has steps");
    let indented: String = steps
        .lines()
        .map(|line| {
            if line.is_empty() {
                String::new()
            } else {
                format!("  {line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    // The fast gates are a called workflow; its checkout follows the same rules.
    let gates =
        std::fs::read_to_string(root.join(".github/workflows/release-fast-gates.yml")).unwrap();
    format!("{workflow}\n{gates}\n{indented}\n")
}

fn workflow_step_script(workflow: &str, name: &str) -> String {
    let block = workflow_step_block(workflow, name);
    let marker = "        run: |\n";
    let start = block
        .find(marker)
        .unwrap_or_else(|| panic!("workflow step {name:?} has no literal run block"))
        + marker.len();
    let mut script = String::new();
    for line in block[start..].lines() {
        if line.is_empty() {
            script.push('\n');
        } else if let Some(line) = line.strip_prefix("          ") {
            script.push_str(line);
            script.push('\n');
        } else {
            break;
        }
    }
    assert!(
        !script.is_empty(),
        "workflow step {name:?} has an empty run block"
    );
    script
}

fn product_version() -> String {
    manifest(&rust_workspace_root().join("Cargo.toml"))["workspace"]["package"]["version"]
        .as_str()
        .expect("workspace.package.version must be a string")
        .to_string()
}

fn version_output(binary: &Path) -> String {
    let output = Command::new(binary).arg("--version").output().unwrap();
    assert!(
        output.status.success(),
        "{} --version failed: {}",
        binary.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

fn release_binary_filename(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    }
}

fn version_binary(
    name: &str,
    release_binary_dir: Option<PathBuf>,
    build_if_missing: impl FnOnce() -> PathBuf,
) -> Result<PathBuf, String> {
    let Some(release_binary_dir) = release_binary_dir else {
        return Ok(build_if_missing());
    };

    let path = release_binary_dir.join(release_binary_filename(name));
    if !path.is_file() {
        return Err(format!(
            "{RELEASE_BINARY_DIR_ENV} is set but the release binary is missing: {}",
            path.display()
        ));
    }
    Ok(path)
}

fn release_helper_binary(
    name: &str,
    release_helper_binary_dir: Option<PathBuf>,
) -> Result<Option<PathBuf>, String> {
    let Some(release_helper_binary_dir) = release_helper_binary_dir else {
        return Ok(None);
    };
    if release_helper_binary_dir.as_os_str().is_empty() {
        return Err(format!("{RELEASE_HELPER_BINARY_DIR_ENV} is set but empty"));
    }

    let path = release_helper_binary_dir.join(release_binary_filename(name));
    if !path.is_file() {
        return Err(format!(
            "{RELEASE_HELPER_BINARY_DIR_ENV} is set but the release helper is missing: {}",
            path.display()
        ));
    }
    Ok(Some(path))
}

#[test]
fn release_binary_override_selects_existing_artifact_without_fallback() {
    let directory = tempfile::tempdir().unwrap();
    let expected = directory.path().join(release_binary_filename("aethyme"));
    std::fs::write(&expected, b"fixture binary").unwrap();

    let mut fallback_called = false;
    let actual = version_binary("aethyme", Some(directory.path().to_path_buf()), || {
        fallback_called = true;
        PathBuf::from("unexpected-fallback")
    })
    .unwrap();

    assert_eq!(actual, expected);
    assert!(!fallback_called);
}

#[test]
fn release_binary_override_refuses_missing_artifact_without_fallback() {
    let directory = tempfile::tempdir().unwrap();
    let mut fallback_called = false;
    let error = version_binary(
        "aethyme-engine-cli",
        Some(directory.path().to_path_buf()),
        || {
            fallback_called = true;
            PathBuf::from("unexpected-fallback")
        },
    )
    .unwrap_err();

    assert!(error.contains(RELEASE_BINARY_DIR_ENV));
    assert!(error.contains("aethyme-engine-cli"));
    assert!(!fallback_called);
}

#[test]
fn release_helper_binary_override_selects_the_existing_artifact() {
    let directory = tempfile::tempdir().unwrap();
    let expected = directory
        .path()
        .join(release_binary_filename("release_manifest"));
    std::fs::write(&expected, b"fixture helper binary").unwrap();

    let actual =
        release_helper_binary("release_manifest", Some(directory.path().to_path_buf())).unwrap();

    assert_eq!(actual, Some(expected));
}

#[test]
fn release_helper_binary_override_refuses_a_missing_artifact() {
    let directory = tempfile::tempdir().unwrap();
    let error = release_helper_binary("homebrew_formula", Some(directory.path().to_path_buf()))
        .unwrap_err();

    assert!(error.contains(RELEASE_HELPER_BINARY_DIR_ENV));
    assert!(error.contains("homebrew_formula"));
}

fn is_full_git_sha(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn release_metadata_error(
    tag: &str,
    expected_version: &str,
    source_commit: &str,
    binary: &str,
    output: &str,
) -> Option<String> {
    if tag != format!("v{expected_version}") {
        return Some(format!(
            "tag {tag:?} does not match expected version {expected_version}"
        ));
    }
    if !is_full_git_sha(source_commit) {
        return Some(format!(
            "release source commit is not a full Git SHA: {source_commit:?}"
        ));
    }
    if output.contains('\n') {
        return Some("version output must be a single line".to_owned());
    }

    let prefix = format!("{binary} {expected_version} (build_revision=");
    let Some(metadata) = output.strip_prefix(&prefix) else {
        return Some(format!(
            "version output must begin with {prefix:?}; got {output:?}"
        ));
    };
    let Some((revision, metadata)) = metadata.split_once(" build_commit=") else {
        return Some(format!(
            "version output has no build_commit field: {output:?}"
        ));
    };
    let Some((commit, build_date)) = metadata.split_once(") build_date=") else {
        return Some(format!(
            "version output has no build_date field: {output:?}"
        ));
    };
    if revision != source_commit {
        return Some(format!(
            "build_revision must equal the clean source SHA {source_commit}, got {revision}"
        ));
    }
    if commit != source_commit {
        return Some(format!(
            "build_commit must equal the tagged source SHA {source_commit}, got {commit}"
        ));
    }
    if build_date.is_empty() || !build_date.ends_with('Z') {
        return Some(format!(
            "build_date must be a UTC timestamp, got {build_date:?}"
        ));
    }
    None
}

#[test]
fn repository_engine_pin_matches_the_newline_terminated_release_version() {
    let pin = aethyme_testkit::paths::repo_root().join(".aethyme/engine-version");
    assert_eq!(
        std::fs::read(pin).unwrap(),
        format!("{}\n", product_version()).into_bytes(),
        "the engine pin must contain the exact workspace version followed by a newline"
    );
}

#[test]
fn production_crates_and_binaries_share_the_release_version() {
    let root = rust_workspace_root();
    let expected = product_version();
    for crate_name in PRODUCTION_CRATES {
        let package =
            &manifest(&root.join("crates").join(crate_name).join("Cargo.toml"))["package"];
        assert_eq!(
            package["version"]["workspace"].as_bool(),
            Some(true),
            "{crate_name} must inherit workspace.package.version"
        );
    }

    let release_binary_dir = std::env::var_os(RELEASE_BINARY_DIR_ENV).map(PathBuf::from);
    let router_binary = version_binary("aethyme", release_binary_dir.clone(), aethyme_bin)
        .unwrap_or_else(|error| panic!("{error}"));
    let engine_binary = version_binary("aethyme-engine-cli", release_binary_dir, engine_bin)
        .unwrap_or_else(|error| panic!("{error}"));
    let router = version_output(&router_binary);
    let engine = version_output(&engine_binary);
    assert_eq!(router.split_whitespace().nth(1), Some(expected.as_str()));
    assert_eq!(engine.split_whitespace().nth(1), Some(expected.as_str()));

    match (
        std::env::var("AETHYME_RELEASE_TAG"),
        std::env::var("AETHYME_RELEASE_COMMIT"),
    ) {
        (Err(std::env::VarError::NotPresent), Err(std::env::VarError::NotPresent)) => {}
        (Ok(tag), Ok(source_commit)) => {
            for (binary, output) in [
                ("aethyme", router.as_str()),
                ("aethyme-engine-cli", engine.as_str()),
            ] {
                if let Some(error) =
                    release_metadata_error(&tag, &expected, &source_commit, binary, output)
                {
                    panic!("{binary} release metadata is invalid: {error}; output: {output}");
                }
            }
        }
        _ => panic!("AETHYME_RELEASE_TAG and AETHYME_RELEASE_COMMIT must be set together"),
    }
}

#[test]
fn configured_release_helper_directory_contains_both_helpers() {
    let Some(directory) = std::env::var_os(RELEASE_HELPER_BINARY_DIR_ENV).map(PathBuf::from) else {
        return;
    };

    for helper in ["release_manifest", "homebrew_formula"] {
        release_helper_binary(helper, Some(directory.clone()))
            .unwrap_or_else(|error| panic!("{error}"))
            .unwrap_or_else(|| panic!("{RELEASE_HELPER_BINARY_DIR_ENV} unexpectedly unset"));
    }
}

#[test]
fn release_tag_metadata_fixture_requires_exact_clean_source_identity() {
    let version = "0.8.27";
    let tag = "v0.8.27";
    let source_commit = "0123456789abcdef0123456789abcdef01234567";
    let router = format!(
        "aethyme {version} (build_revision={source_commit} build_commit={source_commit}) build_date=2026-10-21T12:34:56Z"
    );
    let engine = format!(
        "aethyme-engine-cli {version} (build_revision={source_commit} build_commit={source_commit}) build_date=2026-10-21T12:34:56Z"
    );

    for (binary, output) in [
        ("aethyme", router.as_str()),
        ("aethyme-engine-cli", engine.as_str()),
    ] {
        assert_eq!(
            release_metadata_error(tag, version, source_commit, binary, output),
            None,
            "{output}"
        );
    }

    let dirty = router.replace(
        &format!("build_revision={source_commit}"),
        &format!("build_revision={source_commit}-dirty"),
    );
    assert!(release_metadata_error(tag, version, source_commit, "aethyme", &dirty).is_some());

    let other_commit = "fedcba9876543210fedcba9876543210fedcba98";
    let mismatched = router.replace(
        &format!("build_commit={source_commit}"),
        &format!("build_commit={other_commit}"),
    );
    assert!(release_metadata_error(tag, version, source_commit, "aethyme", &mismatched).is_some());
    assert!(
        release_metadata_error("v0.8.26", version, source_commit, "aethyme", &router).is_some()
    );
    assert!(
        release_metadata_error("v0.8.28", "0.8.28", source_commit, "aethyme", &router).is_some()
    );
}

/// A version bump must carry the committed graph engine pin with it.
///
/// `graph_integrity` compares `.aethyme/engine-version` against the verifier's
/// own `CARGO_PKG_VERSION` and returns `Incompatible` when they differ, so a
/// release that moves the workspace version and leaves the pin behind makes
/// every subsequent `broker submit` refuse. The refusal names
/// `aethyme graph refresh plan`, and that command deliberately will not help:
/// it never rewrites the pin, because the pin records which engine authored
/// the fragments and rewriting it would let a mismatched engine claim
/// authorship silently.
///
/// So the pin can only move as a deliberate act of the release, and nothing
/// enforced that until this test. v0.7.24 shipped with the pin left at 0.7.23
/// and blocked graph verification for the whole repository.
#[test]
fn the_graph_engine_pin_moves_with_the_release_version() {
    let pin_path = aethyme_testkit::paths::repo_root().join(".aethyme/engine-version");
    let pinned = std::fs::read_to_string(&pin_path)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", pin_path.display()));
    assert_eq!(
        pinned.trim(),
        product_version(),
        "committed .aethyme/engine-version is {} but the workspace is {}; bump the pin and \
         regenerate the committed graph fragments in the same commit as the version, or \
         graph integrity refuses every submission and `graph refresh` will not fix it",
        pinned.trim(),
        product_version()
    );
}

#[test]
fn release_workflow_smokes_the_installed_archive_contract() {
    let workflow = release_with_build_steps();
    let smoke = workflow
        .split("- name: Smoke installed archive")
        .nth(1)
        .and_then(|tail| tail.split("- name: Upload artifact").next())
        .expect("release workflow must smoke each matrix archive before upload");

    for command in [
        "tar -xzf",
        "\"$smoke_root/aethyme\" --version",
        "\"$smoke_root/aethyme-engine-cli\" --version",
        "\"$smoke_root/aethyme\" broker quick-test",
        "\"$smoke_root/aethyme\" graph status",
        "\"$smoke_root/aethyme\" graph refresh plan",
        "\"$smoke_root/aethyme\" graph refresh execute",
        ".aethyme/graph_store.redb",
    ] {
        assert!(smoke.contains(command), "smoke step is missing {command}");
    }
}

/// The Intel macOS runner took 1482 s to build the release pair and was the
/// release's critical path, so x86_64 macOS is cross-compiled on the same
/// Apple Silicon runner as aarch64. The archive must still be proven to be
/// x86_64 and to run as x86_64 (under Rosetta 2), not merely to build.
#[test]
fn release_workflow_cross_compiles_intel_macos_on_apple_silicon() {
    let workflow = release_with_build_steps();

    let job_runner = |job: &str, target: &str| {
        let tail = &workflow[workflow
            .find(job)
            .unwrap_or_else(|| panic!("missing {job}"))..];
        let mut body = String::new();
        for (index, line) in tail.lines().enumerate() {
            let indent = line.len() - line.trim_start().len();
            if index > 0 && !line.is_empty() && indent <= 2 {
                break;
            }
            body.push_str(line);
            body.push('\n');
        }
        assert!(
            body.contains(&format!("          target: {target}\n")),
            "{job}"
        );
        body
    };
    let arm_job = job_runner("  build-macos-aarch64:\n", "aarch64-apple-darwin");
    assert!(
        arm_job.contains("    runs-on: macos-15\n"),
        "aarch64 macOS runner moved"
    );
    let intel_job = job_runner("  build-macos-x86_64:\n", "x86_64-apple-darwin");
    assert!(
        intel_job.contains("    runs-on: macos-15\n"),
        "x86_64-apple-darwin must build on the Apple Silicon runner: {intel_job}"
    );
    for intel_runner in ["macos-26-intel", "macos-15-intel", "macos-13"] {
        assert!(
            !workflow.contains(intel_runner),
            "release workflow names the Intel runner {intel_runner}"
        );
    }

    let add_target = workflow_step_block(&workflow, "Add the target to the pinned toolchain");
    assert!(add_target.contains("run: rustup target add ${{ inputs.target }}"));
    assert!(
        !add_target.contains("if:"),
        "the cross target must be added to the pinned toolchain on every runner"
    );

    let rosetta = workflow_step_block(&workflow, "Ensure Rosetta 2 for the x86_64 macOS binaries");
    assert!(rosetta.contains("if: inputs.target == 'x86_64-apple-darwin'"));
    assert!(rosetta.contains("softwareupdate --install-rosetta --agree-to-license"));
    assert!(
        workflow.find("- name: Ensure Rosetta 2").unwrap()
            < workflow
                .find("- name: Verify release version contract")
                .unwrap()
    );

    let architecture = workflow_step_script(&workflow, "Verify macOS binary architecture");
    assert!(architecture.contains("x86_64-apple-darwin) expected=x86_64 ;;"));
    assert!(architecture.contains("aarch64-apple-darwin) expected=arm64 ;;"));
    assert!(architecture.contains("lipo -archs"));
    assert!(architecture.contains("test \"$archs\" = \"$expected\""));

    let run_target = "run_target() { if [ \"$TARGET\" = x86_64-apple-darwin ]; then arch -x86_64 \"$@\"; else \"$@\"; fi; }";
    for step in [
        "Verify embedded release versions",
        "Smoke installed archive",
    ] {
        assert!(
            workflow_step_block(&workflow, step).contains("TARGET: ${{ inputs.target }}"),
            "{step} must know the target it runs"
        );
        let script = workflow_step_script(&workflow, step);
        assert!(
            script.contains(run_target),
            "{step} must run x86_64 under Rosetta"
        );
        for line in script.lines().filter(|line| {
            line.contains("/aethyme ")
                || line.contains("/aethyme\" ")
                || line.contains("aethyme-engine-cli")
        }) {
            if line.contains("run_target") || line.trim_start().starts_with("tar ") {
                continue;
            }
            panic!("{step} runs a release binary without run_target: {line}");
        }
    }
}

#[test]
fn release_targets_exercises_native_linux_arm64_runtime_contract() {
    let workflow = std::fs::read_to_string(
        aethyme_testkit::paths::repo_root().join(".github/workflows/release-targets.yml"),
    )
    .unwrap();
    assert!(workflow.contains("os: ubuntu-24.04-arm"));
    assert!(workflow.contains("target: aarch64-unknown-linux-gnu"));
    assert!(workflow.contains("if: matrix.target == 'aarch64-unknown-linux-gnu'"));

    for command in [
        "cargo test --locked -p aethyme-testkit --test release_installer",
        "cargo test --locked -p aethyme-broker --lib bootstrap_switches_the_pair_once_and_retains_one_rollback_bundle",
        "cargo test --locked -p aethyme-broker --lib failed_staged_quick_test_never_moves_the_active_pair",
        "cargo test --locked -p aethyme-broker --test broker two_session_worktrees_are_distinct_and_registered",
        "cargo test --locked -p aethyme-broker --test host_operations_e2e",
        "broker quick-test",
        "graph refresh plan",
        "graph refresh execute",
    ] {
        assert!(
            workflow.contains(command),
            "native Linux arm64 job is missing {command}"
        );
    }
}

#[test]
fn release_workflow_uses_ephemeral_checkouts_and_source_sha_contract() {
    let workflow = release_with_build_steps();
    let checkout_steps: Vec<_> = workflow
        .split("\n      - ")
        .filter(|step| step.contains("uses: actions/checkout@"))
        .collect();
    assert_eq!(
        checkout_steps.len(),
        9,
        "review checkout coverage when it changes"
    );
    for step in checkout_steps {
        assert!(
            step.contains("persist-credentials: false"),
            "checkout must not persist the release token into Git config: {step}"
        );
    }

    let contract_step = workflow_step_block(&workflow, "Verify release version contract");
    assert!(contract_step.contains("if: inputs.target != 'x86_64-unknown-linux-gnu'"));
    assert!(contract_step.contains("AETHYME_RELEASE_TAG: ${{ inputs.tag }}"));
    assert!(contract_step.contains("AETHYME_RELEASE_COMMIT: ${{ github.sha }}"));
    assert!(contract_step.contains(
        "AETHYME_RELEASE_BINARY_DIR: ${{ github.workspace }}/packages/aethyme/rust/target/${{ inputs.target }}/release"
    ));

    let helper_contract_step = workflow_step_block(&workflow, "Verify release helper contract");
    assert!(helper_contract_step.contains("if: inputs.target == 'x86_64-unknown-linux-gnu'"));
    assert!(helper_contract_step.contains("AETHYME_RELEASE_TAG: ${{ inputs.tag }}"));
    assert!(helper_contract_step.contains("AETHYME_RELEASE_COMMIT: ${{ github.sha }}"));
    assert!(helper_contract_step.contains(
        "AETHYME_RELEASE_BINARY_DIR: ${{ github.workspace }}/packages/aethyme/rust/target/${{ inputs.target }}/release"
    ));
    assert!(helper_contract_step.contains(
        "AETHYME_RELEASE_HELPER_BINARY_DIR: ${{ github.workspace }}/packages/aethyme/rust/target/${{ inputs.target }}/release/examples"
    ));
    assert!(
        workflow_step_block(&workflow, "Build release manifest helpers")
            .contains("if: inputs.target == 'x86_64-unknown-linux-gnu'")
    );

    let matrix_release_build = workflow
        .find("cargo build --release --locked --target \"${{ inputs.target }}\"")
        .expect("release binaries must be built for the matrix target");
    let helper_build_step_position = workflow
        .find("- name: Build release manifest helpers")
        .expect("release helpers must be built in the native Linux release job");
    let helper_contract_step_position = workflow
        .find("- name: Verify release helper contract")
        .expect("release helper binaries must be checked before upload");
    assert!(
        matrix_release_build < helper_build_step_position,
        "release helper binaries must be built after the shipped broker pair"
    );
    assert!(
        helper_build_step_position < helper_contract_step_position,
        "the release helper contract must inspect binaries after they are built"
    );
}

#[test]
fn release_workflow_renders_the_homebrew_formula_from_the_manifest() {
    let workflow = release_with_build_steps();
    let helper_build = workflow_step_script(&workflow, "Build release manifest helpers");
    assert!(
        workflow_step_block(&workflow, "Build release manifest helpers")
            .contains("if: inputs.target == 'x86_64-unknown-linux-gnu'")
    );
    assert!(
        helper_build
            .contains("-p aethyme-broker --example release_manifest --example homebrew_formula")
    );
    assert!(
        helper_build.contains("printf '%s\\n' \"$GITHUB_SHA\" > \"$helper_stage_dir/source.sha\"")
    );
    assert!(helper_build.contains("sha256sum release_manifest homebrew_formula > SHA256SUMS"));

    let download_products = workflow_step_script(&workflow, "Download artifacts");
    assert!(download_products.contains("--pattern 'aethyme-*' --dir dist"));
    assert!(download_products.contains("test \"$tar_count\" = \"5\""));
    assert!(download_products.contains("test \"$windows_count\" = \"1\""));

    let download_helpers = workflow_step_script(&workflow, "Download release helper artifact");
    assert!(download_helpers.contains("--name \"release-helpers-${GITHUB_SHA}\""));
    assert!(download_helpers.contains("--dir \"$helper_artifact_dir\""));
    assert!(download_helpers.contains("test \"$helper_source_sha\" = \"$GITHUB_SHA\""));
    assert!(download_helpers.contains("sha256sum --check SHA256SUMS"));
    assert!(download_helpers.contains("test ! -e dist/release_manifest"));
    assert!(download_helpers.contains("test ! -e dist/homebrew_formula"));

    let upload_helpers = workflow_step_block(&workflow, "Upload release helper artifact");
    assert!(upload_helpers.contains("if: inputs.target == 'x86_64-unknown-linux-gnu'"));
    assert!(upload_helpers.contains("name: release-helpers-${{ github.sha }}"));
    assert!(upload_helpers.contains(
        "path: packages/aethyme/rust/target/${{ inputs.target }}/release-helpers.tar.gz"
    ));
    assert!(!upload_helpers.contains("name: aethyme-release-helpers-"));

    let build_manifest = workflow_step_script(&workflow, "Build release manifest and checksums");
    let manifest_position = build_manifest
        .find("\"$AETHYME_RELEASE_HELPER_DIR/release_manifest\"")
        .unwrap();
    let formula_position = build_manifest
        .find("\"$AETHYME_RELEASE_HELPER_DIR/homebrew_formula\"")
        .unwrap();

    assert!(manifest_position < formula_position);
    assert!(workflow.contains("name: release-helpers-${{ github.sha }}"));
    assert!(!workflow.contains("name: aethyme-release-helpers-"));
    assert!(workflow.contains("files: publish/*"));
    assert!(!build_manifest.contains("cargo run"));
    assert!(workflow.contains("*-*) release_channel=preview"));
    assert!(workflow.contains("--channel \"$release_channel\""));
    assert!(workflow.contains("if [ \"$release_channel\" = stable ]; then"));
    assert!(workflow.contains("--manifest \"$GITHUB_WORKSPACE/dist/release-manifest.json\""));
    assert!(workflow.contains("--tag \"$REF_NAME\""));
    assert!(workflow.contains("--source-sha \"$source_sha\""));
    assert!(workflow.contains("--output \"$GITHUB_WORKSPACE/dist/aethyme.rb\""));
    assert!(workflow.contains("prerelease: ${{ contains(env.RELEASE_TAG, '-') }}"));
}

#[test]
#[cfg(unix)]
fn homebrew_tap_publication_checks_writes_once_and_verifies_readback() {
    // Shaped like the formula release.yml ships: no `version` line, because
    // Homebrew infers it from the URLs.
    fn formula(tag: &str, digest_byte: char) -> String {
        let digest = digest_byte.to_string().repeat(64);
        let target = |triple: &str| {
            format!(
                "      url \"https://github.com/schiste/Aethyme/releases/download/{tag}/aethyme-{tag}-{triple}.tar.gz\"\n      sha256 \"{digest}\"\n"
            )
        };
        format!(
            "class Aethyme < Formula\n  on_macos do\n    on_arm do\n{}    end\n  end\n  on_linux do\n    on_intel do\n{}    end\n  end\nend\n",
            target("aarch64-apple-darwin"),
            target("x86_64-unknown-linux-gnu"),
        )
    }

    fn git_blob_sha(path: &Path) -> String {
        let output = Command::new("git")
            .arg("hash-object")
            .arg(path)
            .output()
            .unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    }

    fn base64(path: &Path) -> String {
        let output = Command::new("openssl")
            .args(["base64", "-A", "-in"])
            .arg(path)
            .output()
            .unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    }

    fn executable(path: &Path, contents: &str) {
        write_executable(path, contents);
    }

    let fixture = tempfile::tempdir().unwrap();
    let formula_path = fixture.path().join("aethyme.rb");
    let old_formula_path = fixture.path().join("old-aethyme.rb");
    std::fs::write(&formula_path, formula("v0.8.21", 'a')).unwrap();
    std::fs::write(&old_formula_path, formula("v0.8.20", 'b')).unwrap();
    let old_sha = git_blob_sha(&old_formula_path);
    let target_sha = git_blob_sha(&formula_path);

    // A fake `gh` serving the tap from TEST_TAP_STATE (absent: the old
    // formula) and recording each PUT. TEST_WRITE=refuse fails without
    // writing; TEST_WRITE=lost writes but reports failure, like a dropped
    // response.
    let bin = fixture.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let state_path = fixture.path().join("published");
    let put_log = fixture.path().join("puts");
    executable(
        &bin.join("gh"),
        r#"#!/bin/sh
set -eu
[ "$1" != auth ] || exit 0
[ "$1" = api ] || exit 2
endpoint=$2
shift 2
method=GET
selector=
fields=
while [ "$#" -gt 0 ]; do
    case "$1" in
        --method) method=$2; shift 2 ;;
        --jq) selector=$2; shift 2 ;;
        --raw-field) fields="$fields $2"; shift 2 ;;
        *) printf 'unexpected gh argument: %s\n' "$1" >&2; exit 2 ;;
    esac
done
if [ "$method" = PUT ]; then
    [ "$endpoint" = repos/schiste/homebrew-tap/contents/Formula/aethyme.rb ] || exit 2
    printf '%s\n' "$fields" >> "$TEST_PUT_LOG"
    case "${TEST_WRITE:-ok}" in
        refuse) exit 1 ;;
        lost) : > "$TEST_TAP_STATE"; exit 1 ;;
        *) : > "$TEST_TAP_STATE" ;;
    esac
    exit 0
fi
case "$endpoint" in
    repos/schiste/homebrew-tap) printf 'main\n' ;;
    'repos/schiste/homebrew-tap/contents/Formula/aethyme.rb?ref=main')
        if [ -f "$TEST_TAP_STATE" ]; then
            sha=$TEST_TARGET_SHA; content=$TEST_TARGET_CONTENT
        else
            sha=$TEST_OLD_SHA; content=$TEST_OLD_CONTENT
        fi
        case "$selector" in
            .sha) printf '%s\n' "$sha" ;;
            .content) printf '%s\n' "$content" ;;
            *) exit 2 ;;
        esac
        ;;
    'repos/schiste/homebrew-tap/commits?path=Formula/aethyme.rb&sha=main&per_page=1')
        printf 'cccccccccccccccccccccccccccccccccccccccc\n' ;;
    *) printf 'unexpected gh API endpoint: %s\n' "$endpoint" >&2; exit 2 ;;
esac
"#,
    );

    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let script = aethyme_testkit::paths::repo_root().join("scripts/publish-homebrew-tap.sh");
    let run = |formula: &Path, tag: &str, extra: &[&str], env: &[(&str, &str)]| {
        let mut command = Command::new("sh");
        command
            .arg(&script)
            .arg("--formula")
            .arg(formula)
            .args(["--tag", tag])
            .args(["--release-repo", "schiste/Aethyme"])
            .args(["--tap-repo", "schiste/homebrew-tap"])
            .args(extra)
            .env("PATH", &path)
            .env_remove("GITHUB_ACTIONS")
            .env("HOMEBREW_TAP_READBACK_DELAY", "0")
            .env("TEST_TAP_STATE", &state_path)
            .env("TEST_PUT_LOG", &put_log)
            .env("TEST_OLD_SHA", &old_sha)
            .env("TEST_TARGET_SHA", &target_sha)
            .env("TEST_OLD_CONTENT", base64(&old_formula_path))
            .env("TEST_TARGET_CONTENT", base64(&formula_path));
        for (key, value) in env {
            command.env(key, value);
        }
        command.output().unwrap()
    };
    let stderr =
        |output: &std::process::Output| String::from_utf8_lossy(&output.stderr).into_owned();
    let stdout =
        |output: &std::process::Output| String::from_utf8_lossy(&output.stdout).into_owned();
    let in_actions = [("GITHUB_ACTIONS", "true")];

    let dry_run = run(&formula_path, "v0.8.21", &["--dry-run"], &[]);
    assert!(dry_run.status.success(), "{}", stderr(&dry_run));
    assert!(stdout(&dry_run).contains("Preflight passed"));
    assert!(!put_log.exists(), "a dry run never writes");

    let workstation = run(&formula_path, "v0.8.21", &[], &[]);
    assert!(!workstation.status.success());
    assert!(stderr(&workstation).contains("writes run only in the Homebrew tap workflow"));
    assert!(
        !put_log.exists(),
        "writes are refused outside GitHub Actions"
    );

    let invalid = [
        ("wrong-tag", formula("v0.8.20", 'a'), "v0.8.21"),
        (
            "bad-digest",
            formula("v0.8.21", 'a').replace(&"a".repeat(64), "not-a-digest"),
            "v0.8.21",
        ),
        (
            "wrong-version-line",
            formula("v0.8.21", 'a').replace(
                "class Aethyme < Formula\n",
                "class Aethyme < Formula\n  version \"0.8.20\"\n",
            ),
            "v0.8.21",
        ),
        ("preview-tag", formula("v0.9.0-rc.1", 'a'), "v0.9.0-rc.1"),
    ];
    for (name, contents, tag) in invalid {
        let invalid_path = fixture.path().join(format!("{name}.rb"));
        std::fs::write(&invalid_path, contents).unwrap();
        let output = run(&invalid_path, tag, &[], &in_actions);
        assert!(!output.status.success(), "{name} unexpectedly passed");
    }
    assert!(
        !put_log.exists(),
        "an invalid formula never reaches the write"
    );

    let refused = run(
        &formula_path,
        "v0.8.21",
        &[],
        &[in_actions[0], ("TEST_WRITE", "refuse")],
    );
    assert!(!refused.status.success());
    assert!(
        stderr(&refused).contains("re-run the workflow"),
        "{}",
        stderr(&refused)
    );
    assert!(!state_path.exists());
    let put = std::fs::read_to_string(&put_log).unwrap();
    assert!(
        put.contains(&format!("sha={old_sha}")),
        "the write carries the read blob SHA: {put}"
    );
    assert!(put.contains("branch=main"));
    assert!(put.contains(&format!("content={}", base64(&formula_path))));
    std::fs::remove_file(&put_log).unwrap();

    // A write that landed but lost its response is judged by the read-back.
    let lost = run(
        &formula_path,
        "v0.8.21",
        &[],
        &[in_actions[0], ("TEST_WRITE", "lost")],
    );
    assert!(lost.status.success(), "{}", stderr(&lost));
    assert!(stdout(&lost).contains("Published and verified"));
    assert!(stderr(&lost).contains("but the tap read-back matches"));
    std::fs::remove_file(&state_path).unwrap();
    std::fs::remove_file(&put_log).unwrap();

    let published = run(&formula_path, "v0.8.21", &[], &in_actions);
    assert!(published.status.success(), "{}", stderr(&published));
    assert!(stdout(&published).contains("cccccccccccccccccccccccccccccccccccccccc"));
    assert_eq!(
        std::fs::read_to_string(&put_log).unwrap().lines().count(),
        1
    );

    let repeat = run(&formula_path, "v0.8.21", &[], &in_actions);
    assert!(repeat.status.success(), "{}", stderr(&repeat));
    assert!(stdout(&repeat).contains("nothing to write"));
    assert_eq!(
        std::fs::read_to_string(&put_log).unwrap().lines().count(),
        1,
        "republishing the same formula does not write"
    );
}

#[test]
fn homebrew_tap_workflow_publishes_from_the_signed_manifest() {
    let root = aethyme_testkit::paths::repo_root();
    let release = std::fs::read_to_string(root.join(".github/workflows/release.yml")).unwrap();
    let tap = std::fs::read_to_string(root.join(".github/workflows/homebrew-tap.yml")).unwrap();

    // release.yml hands stable tags to the reusable workflow, which is also
    // the retry path and, on main, the rehearsal.
    assert!(release.contains("uses: ./.github/workflows/homebrew-tap.yml"));
    assert!(release.contains(
        "if: ${{ success() && github.event_name == 'push' && github.ref_type == 'tag' && !contains(github.ref_name, '-') }}"
    ));
    assert!(!release.contains("git push origin HEAD:main"));
    for trigger in ["workflow_call:", "workflow_dispatch:", "push:"] {
        assert!(tap.contains(trigger), "homebrew-tap.yml lost {trigger}");
    }

    let verify = tap.find("cosign verify-blob").unwrap();
    let render = tap.find("--example homebrew_formula").unwrap();
    let publish = tap.find("Publish and verify formula").unwrap();
    assert!(verify < render && render < publish);
    assert!(tap.contains("release.yml@refs/tags/${TAG}"));
    assert!(tap.contains("source_sha=\"$(git rev-parse \"refs/tags/${TAG}^{commit}\")\""));
    assert!(tap.contains("--source-sha \"$source_sha\""));
    // A publication reuses the release run's renderer only when it was built
    // from the tag's commit and its checksum holds; anything else compiles.
    let fetch = tap
        .find("Fetch the release run's formula renderer")
        .unwrap();
    assert!(fetch < verify);
    assert!(tap.contains("name: release-helpers-${{ github.sha }}"));
    assert!(tap.contains("[ \"$(cat \"$helper_dir/source.sha\")\" = \"$source_sha\" ]"));
    assert!(tap.contains("sha256sum --check --quiet SHA256SUMS"));

    // Only a publication sees the tap token; a rehearsal passes --dry-run
    // with the read-only job token.
    let rehearsal = &tap[tap
        .find("Rehearse publication against the live tap")
        .unwrap()..];
    assert!(rehearsal.contains("GH_TOKEN: ${{ github.token }}"));
    assert!(rehearsal.contains("--dry-run"));
    assert_eq!(tap.matches("secrets.HOMEBREW_TAP_TOKEN").count(), 2);
}

#[test]
#[cfg(unix)]
fn release_signing_uses_retry_safe_legacy_cosign_and_preserves_standard_bundle() {
    fn executable(path: &Path, contents: &str) {
        write_executable(path, contents);
    }

    let repository = aethyme_testkit::paths::repo_root();
    let release =
        std::fs::read_to_string(repository.join(".github/workflows/release.yml")).unwrap();
    let homebrew =
        std::fs::read_to_string(repository.join(".github/workflows/homebrew-tap.yml")).unwrap();
    let legacy_install = workflow_step_block(&release, "Install retry-safe legacy Cosign signer");
    assert!(legacy_install.contains("version: v2.6.5"));
    assert!(legacy_install.contains("./.github/actions/install-cosign"));
    let modern_install =
        workflow_step_block(&release, "Install standard-bundle converter and verifier");
    assert!(modern_install.contains("version: v3.1.3"));
    assert!(modern_install.contains("./.github/actions/install-cosign"));
    let homebrew_install = workflow_step_block(&homebrew, "Install Cosign");
    assert!(homebrew_install.contains("version: v3.1.3"));
    assert!(homebrew_install.contains("./.aethyme-workflow-source/.github/actions/install-cosign"));
    let tools_checkout = workflow_step_block(&homebrew, "Check out workflow tools");
    assert!(tools_checkout.contains("ref: ${{ github.sha }}"));
    let installer =
        std::fs::read_to_string(repository.join(".github/actions/install-cosign/action.yml"))
            .unwrap();
    assert!(installer.contains("sha256sum --check --status"));
    assert!(installer.contains("sha256sum --check"));
    assert!(
        !installer.contains("timeout-minutes:"),
        "composite action steps do not support timeouts"
    );
    for block in [legacy_install, modern_install, homebrew_install] {
        assert!(block.contains("timeout-minutes: 4"));
        assert!(block.contains("continue-on-error: true"));
    }
    assert!(
        workflow_step_block(&release, "Retry install retry-safe legacy cosign signer")
            .contains("steps.legacy_cosign.outcome == 'failure'")
    );
    assert!(
        workflow_step_block(
            &release,
            "Retry install standard-bundle converter and verifier"
        )
        .contains("steps.modern_cosign.outcome == 'failure'")
    );
    assert!(
        workflow_step_block(&homebrew, "Retry Cosign installation")
            .contains("steps.cosign_install.outcome == 'failure'")
    );
    assert!(installer.contains("steps.upstream_install.outcome == 'failure'"));
    let homebrew_verify =
        workflow_step_block(&homebrew, "Verify signed manifest and regenerate formula");
    assert!(homebrew_verify.contains("--certificate-identity"));
    assert!(homebrew_verify.contains("--certificate-oidc-issuer"));
    assert!(!homebrew_verify.contains("--ignore-tlog"));

    let sign_script = workflow_step_script(
        &release,
        "Sign release assets with retry-safe legacy Cosign",
    );
    let convert_script = workflow_step_script(
        &release,
        "Create standard bundles and verify release assets",
    );
    assert!(
        workflow_step_block(
            &release,
            "Sign release assets with retry-safe legacy Cosign"
        )
        .contains("COSIGN_V2: ${{ runner.temp }}/cosign-v2.6.5/cosign")
    );
    assert!(
        workflow_step_block(
            &release,
            "Create standard bundles and verify release assets"
        )
        .contains("COSIGN_V3: ${{ runner.temp }}/cosign-v3.1.3/cosign")
    );
    for forbidden in ["--ignore-tlog", "--tlog-upload=false", "--offline"] {
        assert!(!sign_script.contains(forbidden));
        assert!(!convert_script.contains(forbidden));
    }

    let fixture = tempfile::Builder::new()
        .prefix("aethyme cosign release contract ")
        .tempdir()
        .unwrap();
    let fixture_root = fixture.path();
    let runner_temp = fixture_root.join("runner temp");
    let dist = fixture_root.join("dist");
    std::fs::create_dir_all(&runner_temp).unwrap();
    std::fs::create_dir_all(&dist).unwrap();
    std::fs::write(dist.join("release-manifest.json"), "fixture manifest\n").unwrap();
    let zip_relative = "dist/aethyme-v0.8.29-x86_64-pc-windows-msvc.zip";
    std::fs::write(fixture_root.join(zip_relative), "fixture zip\n").unwrap();
    let intel_relative = "dist/aethyme-v0.8.29-x86_64-apple-darwin.tar.gz";
    std::fs::write(fixture_root.join(intel_relative), "fixture intel archive\n").unwrap();

    let legacy_cosign = runner_temp.join("cosign-v2.6.5/cosign");
    let modern_cosign = runner_temp.join("cosign-v3.1.3/cosign");
    std::fs::create_dir_all(legacy_cosign.parent().unwrap()).unwrap();
    std::fs::create_dir_all(modern_cosign.parent().unwrap()).unwrap();
    let trace = fixture_root.join("cosign trace.txt");
    executable(
        &legacy_cosign,
        r#"#!/bin/sh
set -eu
printf 'v2:%s\n' "${1:-}" >> "$COSIGN_TRACE"
[ "${1:-}" = sign-blob ] || exit 91
[ "$#" -eq 7 ] || exit 92
[ "$2" = --yes ] && [ "$3" = --new-bundle-format=false ] && [ "$4" = --use-signing-config=false ] && [ "$5" = --bundle ] || exit 93
bundle="$6"
artifact="$7"
case "$artifact" in
  dist/release-manifest.json|dist/aethyme-v0.8.29-x86_64-pc-windows-msvc.zip|dist/aethyme-v0.8.29-x86_64-apple-darwin.tar.gz) ;;
  *) exit 94 ;;
esac
mkdir -p "$(dirname "$bundle")"
[ -f "$artifact" ] || exit 95
printf 'legacy bundle\n' > "$bundle"
"#,
    );
    executable(
        &modern_cosign,
        r#"#!/bin/sh
set -eu
for arg do
  case "$arg" in --ignore-tlog|--tlog-upload=false|--offline) exit 94 ;; esac
done
printf 'v3:%s %s\n' "${1:-}" "${2:-}" >> "$COSIGN_TRACE"
case "${1:-} ${2:-}" in
  "bundle create")
    shift 2
    artifact=
    bundle=
    out=
    while [ "$#" -gt 0 ]; do
      case "$1" in
        --artifact) shift; artifact="${1:?}" ;;
        --bundle) shift; bundle="${1:?}" ;;
        --out) shift; out="${1:?}" ;;
        *) exit 95 ;;
      esac
      shift
    done
    [ -f "$artifact" ] && [ -f "$bundle" ] && [ -n "$out" ] || exit 96
    printf 'standard bundle\n' > "$out"
    ;;
  verify-blob*)
    shift
    bundle=
    identity=
    issuer=
    artifact=
    while [ "$#" -gt 0 ]; do
      case "$1" in
        --bundle) shift; bundle="${1:?}" ;;
        --certificate-identity) shift; identity="${1:?}" ;;
        --certificate-oidc-issuer) shift; issuer="${1:?}" ;;
        --*) exit 97 ;;
        *) [ -z "$artifact" ] || exit 98; artifact="$1" ;;
      esac
      shift
    done
    expected_identity="https://github.com/${GITHUB_REPOSITORY}/.github/workflows/release.yml@refs/tags/${REF_NAME}"
    [ -f "$bundle" ] && [ -f "$artifact" ] || exit 99
    [ "$identity" = "$expected_identity" ] || exit 100
    [ "$issuer" = https://token.actions.githubusercontent.com ] || exit 101
    ;;
  *) exit 102 ;;
esac
"#,
    );

    let run_script = |script: &str| {
        Command::new("bash")
            .args(["-euo", "pipefail", "-c", script])
            .current_dir(fixture_root)
            .env("RUNNER_TEMP", &runner_temp)
            .env("COSIGN_V2", &legacy_cosign)
            .env("COSIGN_V3", &modern_cosign)
            .env("COSIGN_TRACE", &trace)
            .env("GITHUB_REPOSITORY", "schiste/Aethyme")
            .env("REF_NAME", "v0.8.29")
            .output()
            .unwrap()
    };
    let sign = run_script(&sign_script);
    assert!(
        sign.status.success(),
        "legacy signing step failed: {}",
        String::from_utf8_lossy(&sign.stderr)
    );
    let convert = run_script(&convert_script);
    assert!(
        convert.status.success(),
        "standard bundle conversion/verification step failed: {}",
        String::from_utf8_lossy(&convert.stderr)
    );

    let signature_dir = runner_temp.join("aethyme-release-signatures");
    assert!(signature_dir.join("release-manifest.legacy.json").exists());
    assert!(
        signature_dir
            .join("aethyme-v0.8.29-x86_64-pc-windows-msvc.legacy.json")
            .exists()
    );
    assert!(dist.join("release-manifest.sigstore.json").exists());
    assert!(
        fixture_root
            .join(format!("{zip_relative}.sigstore.json"))
            .exists()
    );
    assert!(!dist.join("release-manifest.legacy.json").exists());
    // The x86_64 darwin archive is signed and verified here, in phase two.
    assert!(
        signature_dir
            .join("aethyme-v0.8.29-x86_64-apple-darwin.legacy.json")
            .exists()
    );
    assert!(
        fixture_root
            .join(format!("{intel_relative}.sigstore.json"))
            .exists()
    );

    let expected_trace = [
        "v2:sign-blob",
        "v2:sign-blob",
        "v2:sign-blob",
        "v3:bundle create",
        "v3:verify-blob --bundle",
        "v3:bundle create",
        "v3:verify-blob --bundle",
        "v3:bundle create",
        "v3:verify-blob --bundle",
    ];
    let trace = std::fs::read_to_string(trace).unwrap();
    assert_eq!(trace.lines().collect::<Vec<_>>(), expected_trace);
}

#[test]
fn reviewed_homebrew_formula_installs_the_published_binary_pair() {
    let formula = std::fs::read_to_string(
        aethyme_testkit::paths::repo_root().join("packaging/homebrew/Formula/aethyme.rb"),
    )
    .unwrap();

    assert!(formula.contains("bin.install \"aethyme\", \"aethyme-engine-cli\""));
    assert_eq!(formula.matches("url \"").count(), 3);
    assert_eq!(formula.matches("sha256 \"").count(), 3);
    assert!(formula.contains("depends_on arch: :x86_64"));
    assert!(formula.contains("system bin/\"aethyme\", \"broker\", \"quick-test\""));
    assert!(!formula.contains("crates.io"));
}

#[test]
fn release_installer_delegates_pair_activation_to_the_native_transaction() {
    let installer =
        std::fs::read_to_string(aethyme_testkit::paths::repo_root().join("install.sh")).unwrap();
    let bootstrap = installer
        .split("\"$payload/aethyme\" update bootstrap")
        .nth(1)
        .expect("installer must delegate activation to the staged router");

    for argument in ["--payload", "--install-dir", "--manifest", "--target"] {
        assert!(bootstrap.contains(argument), "bootstrap omitted {argument}");
    }
    assert!(!installer.contains("mv \"$engine_stage\""));
    assert!(!installer.contains("mv \"$router_stage\""));
}

#[test]
#[cfg(unix)]
fn installer_authenticates_archive_before_running_payload() {
    use sha2::{Digest, Sha256};

    fn script(path: &Path, text: &str) {
        write_executable(path, text);
    }
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let bin = root.join("bin");
    let payload = root.join("payload");
    std::fs::create_dir(&bin).unwrap();
    std::fs::create_dir(&payload).unwrap();
    script(
        &bin.join("uname"),
        "#!/bin/sh\ncase $1 in -s) echo Linux;; -m) echo x86_64;; esac\n",
    );
    script(
        &bin.join("curl"),
        r#"#!/bin/sh
while [ "$#" -gt 0 ]; do
    case "$1" in
        --output) destination="$2"; shift 2;;
        --*) shift;;
        *) url="$1"; shift;;
    esac
done
cp "$INSTALL_FIXTURE/${url##*/}" "$destination"
"#,
    );
    // Stub signature verification to isolate the artifact-binding contract;
    // this is not a test of Cosign's cryptographic implementation.
    script(&bin.join("cosign"), "#!/bin/sh\nexit \"$SIGNATURE_EXIT\"\n");
    for name in ["aethyme", "aethyme-engine-cli"] {
        script(
            &payload.join(name),
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$EXECUTED_PAYLOAD\"\necho aethyme 0.0.1\n",
        );
    }
    let archive = "aethyme-v0.0.1-x86_64-unknown-linux-gnu.tar.gz";
    assert!(
        Command::new("tar")
            .args(["-czf"])
            .arg(root.join(archive))
            .arg("-C")
            .arg(&payload)
            .args(["aethyme", "aethyme-engine-cli"])
            .status()
            .unwrap()
            .success()
    );
    let actual = format!(
        "{:x}",
        Sha256::digest(std::fs::read(root.join(archive)).unwrap())
    );
    // A matching unsigned checksum must not override the manifest digest.
    std::fs::write(
        root.join(format!("{archive}.sha256")),
        format!("{actual}  {archive}\n"),
    )
    .unwrap();
    std::fs::write(root.join("release-manifest.sigstore.json"), "{}").unwrap();
    let installer = aethyme_testkit::paths::repo_root().join("install.sh");
    let installer_digest = format!("{:x}", Sha256::digest(std::fs::read(&installer).unwrap()));
    for case in [
        "valid",
        "mismatch",
        "duplicate",
        "missing",
        "bad-signature",
        "bad-installer",
    ] {
        let artifact = serde_json::json!({
            "archive": archive, "target": "x86_64-unknown-linux-gnu",
            "sha256": if case == "mismatch" { "0".repeat(64) } else { actual.clone() }
        });
        let artifacts = match case {
            "duplicate" => vec![artifact.clone(), artifact],
            "missing" => vec![],
            _ => vec![artifact],
        };
        let manifest = serde_json::json!({
            "version": "0.0.1", "release_channel": "stable", "artifacts": artifacts,
            "installer": { "sha256": if case == "bad-installer" { "0".repeat(64) } else { installer_digest.clone() } }
        });
        // Compact JSON deliberately exercises real parsing, not line matching.
        std::fs::write(root.join("release-manifest.json"), manifest.to_string()).unwrap();
        let executed = root.join(format!("executed-{case}"));
        let output = Command::new("sh")
            .arg(&installer)
            .arg("--verify-signature")
            .env(
                "PATH",
                format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()),
            )
            .env("AETHYME_RELEASE_BASE_URL", "https://fixture.invalid")
            .env("AETHYME_INSTALL_DIR", root.join("installed"))
            .env("INSTALL_FIXTURE", root)
            .env("EXECUTED_PAYLOAD", &executed)
            .env(
                "SIGNATURE_EXIT",
                if case == "bad-signature" { "1" } else { "0" },
            )
            .output()
            .unwrap();
        assert_eq!(
            output.status.success(),
            case == "valid",
            "{case}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            executed.exists(),
            case == "valid",
            "payload execution in {case}"
        );
    }
}

/// The release body is rendered from `CHANGELOG.md` and `UPGRADING.md`
/// (see `aethyme_testkit::release_notes`), not read from a per-version file,
/// so a release needs no workflow edit and no new guide unless it is breaking.
#[test]
fn release_workflow_renders_its_body_from_changelog_and_upgrading() {
    let workflow = std::fs::read_to_string(
        aethyme_testkit::paths::repo_root().join(".github/workflows/release.yml"),
    )
    .unwrap();
    // Rendered once, in the guards leg of the fast gates (release-fast-gates.yml,
    // which release.yml calls as its `fast-gates` job), and uploaded; neither
    // publishing job compiles anything.
    let gates = std::fs::read_to_string(
        aethyme_testkit::paths::repo_root().join(".github/workflows/release-fast-gates.yml"),
    )
    .unwrap();
    assert!(
        gates.contains("-p aethyme-testkit --example release_notes"),
        "the fast gates must render the body with the release_notes example"
    );
    assert_eq!(
        gates
            .matches("-p aethyme-testkit --example release_notes")
            .count(),
        1,
        "the body is rendered once"
    );
    assert!(
        !workflow.contains("--example release_notes"),
        "release.yml downloads the rendered body; it never renders it"
    );
    assert!(workflow.contains("uses: ./.github/workflows/release-fast-gates.yml"));
    for fragment in [
        "--repo \"$GITHUB_WORKSPACE\"",
        "--tag \"$REF_NAME\"",
        "--output \"$RUNNER_TEMP/release-notes.md\"",
        "name: release-notes",
    ] {
        assert!(
            gates.contains(fragment),
            "fast gates workflow is missing {fragment}"
        );
    }
    for fragment in [
        "--name release-notes",
        "-F body=@\"$RUNNER_TEMP/release-notes/release-notes.md\"",
    ] {
        assert!(
            workflow.contains(fragment),
            "release workflow is missing {fragment}"
        );
    }
    // Phase one is atomic: a draft until its very last step.
    let macos_job = &workflow[workflow.find("  release-macos:").unwrap()..];
    let macos_job = macos_job[1..].split("\n  # ").next().unwrap();
    let create = workflow_step_block(&workflow, "Create the draft release with the macOS assets");
    // The step creates the draft through the retrying helper, which POSTs a
    // draft that names its tag and the tagged commit.
    assert!(create.contains("create_draft_release \"$REF_NAME\" \"$prerelease\""));
    let lib = std::fs::read_to_string(
        aethyme_testkit::paths::repo_root().join(".github/scripts/release-lib.sh"),
    )
    .unwrap();
    let helper = &lib[lib.find("create_draft_release() {").unwrap()..];
    assert!(helper.contains("-F draft=true"));
    // The tag is read back by id: 0.8.234's `gh release create --draft`
    // produced a draft listed as `untagged-...` on `main` that no lookup by
    // tag found.
    assert!(helper.contains("-f tag_name=\"$tag\" -f target_commitish=\"$GITHUB_SHA\""));
    assert!(
        create
            .matches("ensure_draft_tag \"$id\" \"$REF_NAME\"")
            .count()
            == 2
    );
    // Every edit of a draft names its tag: a draft edited without one was
    // listed as `untagged-...` afterwards (0.8.234).
    for patch in create.split("--method PATCH").skip(1) {
        let call = patch.split(">/dev/null").next().unwrap();
        assert!(call.contains("tag_name=\"$REF_NAME\""), "{call}");
    }
    // Not the latest release until phase two attaches the manifest and the
    // installer that `releases/latest/download/...` serves.
    assert!(helper.contains("-f make_latest=false"));
    assert!(
        create.contains("for file in publish-macos/*.tar.gz publish-macos/SHA256SUMS.macos; do")
    );
    assert!(
        workflow_step_block(&workflow, "Publish the macOS release")
            .contains("-f make_latest=false -f tag_name=\"$REF_NAME\"")
    );
    let full = &workflow[workflow.find("  release:\n").unwrap()..];
    let full = full.split("\n  # ").next().unwrap();
    assert!(full.contains("make_latest: ${{ !contains(env.RELEASE_TAG, '-') }}"));
    for (job, group) in [
        ("  release-macos:\n", "release-macos-${{ github.ref }}"),
        ("  release:\n", "release-${{ github.ref }}"),
    ] {
        let body = &workflow[workflow.find(job).unwrap()..];
        let body = body.split("\n  # ").next().unwrap();
        assert!(body.contains(&format!("group: {group}\n      cancel-in-progress: false")));
    }
    let check = macos_job
        .find("- name: Check the full macOS asset set is on the release")
        .unwrap();
    let publish = macos_job.find("- name: Publish the macOS release").unwrap();
    assert!(macos_job.find("create_draft_release").unwrap() < check && check < publish);
    assert!(
        !macos_job[publish..][1..].contains("\n      - name:"),
        "publishing must be the last step of release-macos"
    );
    assert!(workflow_step_block(&workflow, "Publish the macOS release").contains("draft=false"));
    assert!(
        !macos_job.contains("softprops"),
        "release-macos must not publish through an action that sets draft state itself"
    );
    for publisher in ["  release-macos:", "  release:"] {
        let job = &workflow[workflow.find(publisher).unwrap()..];
        let job = job[1..].split("\n  # ").next().unwrap();
        assert!(!job.contains("cargo "), "{publisher} must not compile");
    }
    assert!(
        !workflow.contains("upgrading-to-"),
        "per-version upgrade guides were merged into UPGRADING.md"
    );
}

#[test]
fn every_release_pairs_its_breaking_marker_with_an_upgrade_section() {
    let root = aethyme_testkit::paths::repo_root();
    let changelog = std::fs::read_to_string(root.join("CHANGELOG.md")).unwrap();
    let upgrading = std::fs::read_to_string(root.join("UPGRADING.md")).unwrap();
    let problems = aethyme_testkit::release_notes::contract_violations(&changelog, &upgrading);
    assert!(problems.is_empty(), "{}", problems.join("\n"));
    assert!(changelog.contains("release-manifest.json"));
}

#[test]
fn the_current_version_renders_release_notes() {
    let root = aethyme_testkit::paths::repo_root();
    let version = product_version();
    let changelog = std::fs::read_to_string(root.join("CHANGELOG.md")).unwrap();
    let upgrading = std::fs::read_to_string(root.join("UPGRADING.md")).unwrap();
    let body =
        aethyme_testkit::release_notes::render(&format!("v{version}"), &changelog, &upgrading)
            .unwrap_or_else(|error| {
                panic!(
                    "release notes for v{version} (the workspace version) do not render: {error}"
                )
            });
    let breaking =
        aethyme_testkit::release_notes::upgrading_sections(&upgrading).contains_key(&version);
    assert_eq!(body.contains("\n## Upgrading\n"), breaking);
}

#[test]
fn windows_release_builds_and_smokes_the_native_zip() {
    let root = aethyme_testkit::paths::repo_root();
    let release = std::fs::read_to_string(root.join(".github/workflows/release.yml")).unwrap();
    let ci = std::fs::read_to_string(root.join(".github/workflows/windows-release.yml")).unwrap();
    let smoke = std::fs::read_to_string(root.join("scripts/windows-release-smoke.ps1")).unwrap();

    for fragment in [
        "build-windows:",
        "runs-on: windows-latest",
        "x86_64-pc-windows-msvc",
        "Compress-Archive",
        "windows-release-smoke.ps1",
        "needs: [verify-release-source, fast-gates, cosign-installer-smoke, suite, build-macos-aarch64, build-macos-x86_64, build, build-windows, release-macos]",
        "windows_count",
        "test \"$windows_count\" = \"1\"",
        "Sign release assets with retry-safe legacy Cosign",
        "Create standard bundles and verify release assets",
    ] {
        assert!(
            release.contains(fragment),
            "release workflow is missing {fragment}"
        );
    }
    for fragment in [
        "runs-on: windows-latest",
        "cargo build --release --locked --target x86_64-pc-windows-msvc",
        "aethyme-graph-indexer --bin aethyme-graph-index",
        "windows-release-smoke.ps1",
    ] {
        assert!(
            ci.contains(fragment),
            "Windows CI workflow is missing {fragment}"
        );
    }
    for fragment in [
        "--repo-root",
        "--repo-name aethyme-windows-smoke",
        "index --repo",
        "explore --repo",
        "graph overview --repo",
        "deploy --generated-only --repo",
        "broker quick-test",
        "the broker is not yet supported on Windows",
    ] {
        assert!(
            smoke.contains(fragment),
            "Windows smoke is missing {fragment}"
        );
    }
}

/// The provenance gate runs before signing, from a script that the tests below
/// drive against fixture repositories.
#[test]
fn release_provenance_gate_runs_twice_and_only_for_tag_pushes() {
    let workflow = std::fs::read_to_string(
        aethyme_testkit::paths::repo_root().join(".github/workflows/release.yml"),
    )
    .unwrap();
    for name in [
        "Require release-branch provenance for the tagged commit",
        "Re-verify release-branch provenance before signing the macOS assets",
        "Re-verify release-branch provenance before signing",
    ] {
        let step = workflow_step_block(&workflow, name);
        assert!(step.contains("bash .github/scripts/verify-release-provenance.sh"));
    }
    // Re-checked after the signer is installed? No: before anything is signed.
    let recheck = workflow
        .find("Re-verify release-branch provenance before signing")
        .unwrap();
    let sign = workflow
        .find("Sign release assets with retry-safe legacy Cosign")
        .unwrap();
    assert!(recheck < sign);
    let macos_recheck = workflow
        .find("Re-verify release-branch provenance before signing the macOS assets")
        .unwrap();
    let macos_sign = workflow.find("Sign and verify the macOS archive").unwrap();
    assert!(macos_recheck < macos_sign);
    let dry = workflow_step_block(
        &workflow,
        "Require a dry run from a branch of this repository at the workspace version",
    );
    assert!(dry.contains("test \"$REF_TYPE\" = branch"));
    assert!(dry.contains("test \"$IS_FORK\" != true"));
}

/// Rebuilding the same inputs gives the same archive bytes, so a rerun's
/// archive can be compared with a published one. Runs the real packager (the
/// system tar: bsdtar on macOS, GNU tar on Linux).
#[cfg(unix)]
#[test]
fn release_archives_are_reproducible() {
    let root = aethyme_testkit::paths::repo_root();
    let script = root.join(".github/scripts/package-release-archive.sh");
    let work = tempfile::tempdir().unwrap();
    let bin = work.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("aethyme"), "router\n").unwrap();
    std::fs::write(bin.join("aethyme-engine-cli"), "engine\n").unwrap();
    let pack_in = |out: &str, epoch: &str, tz: &str| {
        let out = work.path().join(out);
        let result = Command::new("bash")
            .env("TZ", tz)
            .arg(&script)
            .arg(&bin)
            .arg(&out)
            .arg(epoch)
            .args(["aethyme", "aethyme-engine-cli"])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "packager failed: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        std::fs::read(out).unwrap()
    };
    let pack = |out: &str, epoch: &str| pack_in(out, epoch, "UTC");
    let first = pack("one.tar.gz", "1700000000");
    // New file times and a later wall clock must not change a byte.
    std::thread::sleep(std::time::Duration::from_millis(2100));
    std::fs::write(bin.join("aethyme"), "router\n").unwrap();
    let second = pack("two.tar.gz", "1700000000");
    assert_eq!(first, second, "the archive is not reproducible");
    // The runner's time zone must not matter either (`touch -t` reads local
    // time).
    for tz in ["Asia/Tokyo", "America/Los_Angeles"] {
        assert_eq!(
            first,
            pack_in(
                &format!("{}.tar.gz", tz.replace('/', "-")),
                "1700000000",
                tz
            ),
            "the archive depends on TZ={tz}"
        );
    }
    assert_ne!(first, pack("three.tar.gz", "1700000001"));

    let listing = Command::new("tar")
        .args(["-tvzf"])
        .arg(work.path().join("one.tar.gz"))
        .output()
        .unwrap();
    let listing = String::from_utf8_lossy(&listing.stdout);
    assert_eq!(listing.lines().count(), 2, "{listing}");
    assert!(listing.contains("aethyme-engine-cli") && !listing.contains("._"));
    // The workflow action packages through this script.
    let action =
        std::fs::read_to_string(root.join(".github/actions/build-release-target/action.yml"))
            .unwrap();
    assert!(action.contains("package-release-archive.sh"));
    assert!(!action.contains("tar -C"));
}

/// Two releases (drafts included) for one tag are an error, never "already
/// published"; the tag reaches jq as data.
#[cfg(unix)]
#[test]
fn find_release_requires_at_most_one_release_per_tag() {
    let root = aethyme_testkit::paths::repo_root();
    let script = root.join(".github/scripts/find-release.sh");
    let bin = tempfile::tempdir().unwrap();
    let gh = bin.path().join("gh");
    write_executable(&gh, "#!/bin/sh\ncat \"$FAKE_RELEASES\"\n");
    let find = |pages: &str, tag: &str| {
        let file = bin.path().join("releases.json");
        std::fs::write(&file, pages).unwrap();
        let out = Command::new("bash")
            .arg(&script)
            .arg(tag)
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    bin.path().display(),
                    std::env::var("PATH").unwrap()
                ),
            )
            .env("FAKE_RELEASES", &file)
            .env("GITHUB_REPOSITORY", "owner/repo")
            .output()
            .unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let pages = r#"[{"id":1,"tag_name":"v1.0.0","draft":false}][{"id":2,"tag_name":"v1.0.1","draft":true}]"#;
    let (ok, out, _) = find(pages, "v1.0.1");
    assert!(ok && out.contains("\"id\": 2"), "{out}");
    let (ok, out, _) = find(pages, "v9.9.9");
    assert!(ok && out.trim().is_empty(), "{out}");
    let (ok, _, err) = find(
        r#"[{"id":1,"tag_name":"v1.0.1","draft":true}][{"id":2,"tag_name":"v1.0.1","draft":true}]"#,
        "v1.0.1",
    );
    assert!(!ok && err.contains("2 releases"), "{err}");
    // A draft GitHub lists as `untagged-...` is found by its name (0.8.234);
    // a published release is not matched by name alone.
    let untagged = r#"[{"id":7,"tag_name":"untagged-5f015ddf82d08066f204","name":"v1.0.2","draft":true},{"id":8,"tag_name":"v0.9.0","name":"v1.0.3","draft":false}]"#;
    let (ok, out, _) = find(untagged, "v1.0.2");
    assert!(ok && out.contains("\"id\": 7"), "{out}");
    let (ok, out, _) = find(untagged, "v1.0.3");
    assert!(ok && out.trim().is_empty(), "{out}");
    // A tag with jq syntax in it is data, not program text.
    let (ok, out, _) = find(pages, "v1\" or true or \"");
    assert!(ok && out.trim().is_empty(), "{out}");
}

/// Writes an executable test fixture from a child process. On Linux, `exec`
/// fails with ETXTBSY ("Text file busy") while any process holds the file
/// open for writing, and a child that another test thread forks while this
/// process has the file open inherits that descriptor until it execs: a fake
/// `gh` then fails to start and its caller sees empty output (seen once on
/// the x86_64 Linux release build of v0.8.256). A descriptor opened by a
/// child process is never inherited by this process's other children.
#[cfg(unix)]
fn write_executable(path: &std::path::Path, contents: &str) {
    use std::io::Write;
    let mut child = Command::new("/bin/sh")
        .args(["-c", "cat >\"$1\" && chmod 755 \"$1\"", "sh"])
        .arg(path)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(contents.as_bytes())
        .unwrap();
    assert!(
        child.wait().unwrap().success(),
        "writing {}",
        path.display()
    );
}

/// Runs `body` in bash with release-lib.sh sourced and a fake `gh` that
/// answers from a script of canned replies, one per call: a line is
/// `<exit>|<stdout>|<stderr>`. Returns (exit ok, stdout, stderr, calls).
#[cfg(unix)]
fn run_with_fake_gh(replies: &str, body: &str) -> (bool, String, String, String) {
    let root = aethyme_testkit::paths::repo_root();
    let lib = root.join(".github/scripts/release-lib.sh");
    let bin = tempfile::tempdir().unwrap();
    std::fs::write(bin.path().join("replies"), replies).unwrap();
    let gh = bin.path().join("gh");
    write_executable(
        &gh,
        r#"#!/bin/bash
dir="$(dirname "$0")"
echo "$*" >>"$dir/calls"
n="$(wc -l <"$dir/calls" | tr -d ' ')"
line="$(sed -n "${n}p" "$dir/replies")"
[ -n "$line" ] || line="0|{}|"
IFS='|' read -r code out err <<<"$line"
printf '%s' "$out"
[ -z "$err" ] || printf '%s\n' "$err" >&2
exit "$code"
"#,
    );
    let notes = bin.path().join("notes.md");
    std::fs::write(&notes, "notes\n").unwrap();
    let script = format!("source '{}'\n{body}", lib.display());
    let out = Command::new("bash")
        .current_dir(&root)
        .args(["-c", &script])
        .env(
            "PATH",
            format!(
                "{}:{}",
                bin.path().display(),
                std::env::var("PATH").unwrap()
            ),
        )
        .env("GITHUB_REPOSITORY", "owner/repo")
        .env("GITHUB_SHA", "abc123")
        .env("NOTES", &notes)
        .env("GH_RETRY_DELAY", "0")
        .env("FIND_RELEASE_TRIES", "1")
        .env("FIND_RELEASE_PAUSE", "0")
        .output()
        .unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        std::fs::read_to_string(bin.path().join("calls")).unwrap_or_default(),
    )
}

/// An empty body or a 5xx is retried; a 404 is final.
#[cfg(unix)]
#[test]
fn gh_api_retry_retries_empty_bodies_and_5xx_only() {
    let (ok, out, _, calls) = run_with_fake_gh(
        "0||\n1||gh: HTTP 502 Bad Gateway\n1||unexpected end of JSON input\n0|{\"id\":5}|\n",
        "gh_api_retry repos/owner/repo/releases/5",
    );
    assert!(ok && out.contains("\"id\":5"), "{out}");
    assert_eq!(calls.lines().count(), 4, "{calls}");
    let (ok, _, err, calls) = run_with_fake_gh(
        "1||gh: Not Found (HTTP 404)\n0|{}|\n",
        "gh_api_retry repos/owner/repo/releases/5",
    );
    assert!(!ok && err.contains("404"), "{err}");
    assert_eq!(calls.lines().count(), 1, "{calls}");
    let (ok, _, err, calls) = run_with_fake_gh(
        "0||\n0||\n0||\n0||\n0|{}|\n",
        "gh_api_retry repos/owner/repo/releases/5",
    );
    assert!(!ok && err.contains("still failing"), "{err}");
    assert_eq!(calls.lines().count(), 4, "{calls}");
    // A DELETE answers with no body: that is success.
    let (ok, _, _, calls) = run_with_fake_gh("0||\n", "gh_api_retry_empty_ok --method DELETE x");
    assert!(ok, "empty body is fine for gh_api_retry_empty_ok");
    assert_eq!(calls.lines().count(), 1, "{calls}");
}

/// A POST that failed but created the draft is found by tag and reused; a POST
/// that created nothing is repeated. Never two drafts.
#[cfg(unix)]
#[test]
fn create_draft_release_never_creates_a_second_draft() {
    let call = r#"create_draft_release v1.0.0 false "$NOTES""#;
    // POST returns an empty body, but the draft exists: the lookup finds it.
    let (ok, out, err, calls) = run_with_fake_gh(
        "0||\n0|[{\"id\":9,\"tag_name\":\"v1.0.0\",\"draft\":true}]|\n",
        call,
    );
    assert!(ok && out.contains("\"id\": 9"), "{out}\n{err}\n{calls}");
    assert_eq!(
        calls.lines().filter(|l| l.contains("POST")).count(),
        1,
        "{calls}"
    );
    // POST fails with a 502 and nothing was created: it is repeated.
    let (ok, out, _, calls) = run_with_fake_gh("1||gh: HTTP 502\n0|[]|\n0|{\"id\":10}|\n", call);
    assert!(ok && out.contains("\"id\":10"), "{out}");
    assert_eq!(
        calls.lines().filter(|l| l.contains("POST")).count(),
        2,
        "{calls}"
    );
    // A refusal is final: one call, no lookup, no settle wait.
    let (ok, _, err, calls) =
        run_with_fake_gh("1||gh: Validation Failed (HTTP 422)\n0|[]|\n", call);
    assert!(!ok && err.contains("422"), "{err}");
    assert_eq!(calls.lines().count(), 1, "{calls}");
    // The first POST works: no lookup at all.
    let (ok, out, _, calls) = run_with_fake_gh("0|{\"id\":11}|\n", call);
    assert!(ok && out.contains("\"id\":11"), "{out}");
    assert_eq!(calls.lines().count(), 1, "{calls}");
}

/// The digest comparison fails closed for archives and compares bundles by
/// size when the API reports no digest.
#[cfg(unix)]
#[test]
fn asset_matches_fails_closed_for_archives_without_a_digest() {
    let root = aethyme_testkit::paths::repo_root();
    let lib = root.join(".github/scripts/release-lib.sh");
    let work = tempfile::tempdir().unwrap();
    std::fs::write(work.path().join("a.tar.gz"), "archive\n").unwrap();
    std::fs::write(work.path().join("a.tar.gz.sigstore.json"), "bundle\n").unwrap();
    let digest = {
        let out = Command::new("shasum")
            .args(["-a", "256"])
            .arg(work.path().join("a.tar.gz"))
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout)
            .split_whitespace()
            .next()
            .unwrap()
            .to_owned()
    };
    let check = |release: &str, file: &str| {
        let script = format!(
            "source '{}'; asset_matches \"$RELEASE\" '{}'",
            lib.display(),
            work.path().join(file).display()
        );
        let out = Command::new("bash")
            .args(["-c", &script])
            .env("RELEASE", release)
            .output()
            .unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let with_digest =
        format!(r#"{{"assets":[{{"name":"a.tar.gz","size":8,"digest":"sha256:{digest}"}}]}}"#);
    assert!(check(&with_digest, "a.tar.gz").0);
    let wrong = r#"{"assets":[{"name":"a.tar.gz","size":8,"digest":"sha256:00"}]}"#;
    assert!(!check(wrong, "a.tar.gz").0);
    // No digest: an archive is a mismatch, whatever its size.
    let no_digest =
        r#"{"assets":[{"name":"a.tar.gz","size":8},{"name":"a.tar.gz.sigstore.json","size":7}]}"#;
    let (matched, err) = check(no_digest, "a.tar.gz");
    assert!(!matched && err.contains("no digest"), "{err}");
    // A bundle without a digest is compared by size.
    assert!(check(no_digest, "a.tar.gz.sigstore.json").0);
    let wrong_size = r#"{"assets":[{"name":"a.tar.gz.sigstore.json","size":99}]}"#;
    assert!(!check(wrong_size, "a.tar.gz.sigstore.json").0);
}

#[cfg(unix)]
mod provenance {
    use std::path::Path;
    use std::process::Command;

    const BRANCH: &str = "agent/prepare-release-v0-9-1";

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    fn write(dir: &Path, path: &str, text: &str) {
        let full = dir.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, text).unwrap();
    }

    fn commit(dir: &Path, message: &str) -> String {
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-q", "-m", message]);
        git(dir, &["rev-parse", "HEAD"])
    }

    const TOML: &str = "[workspace.package]\nversion = \"0.9.0\"\n[dependencies]\nserde = \"1\"\n";
    const LOCK: &str = "[[package]]\nname = \"aethyme-cli\"\nversion = \"0.9.0\"\n\n[[package]]\nname = \"serde\"\nversion = \"1.0.0\"\n";

    /// A repository whose `origin/main` is the base commit.
    fn fixture() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        git(p, &["init", "-q", "-b", "main"]);
        write(p, "packages/aethyme/rust/Cargo.toml", TOML);
        write(p, "packages/aethyme/rust/Cargo.lock", LOCK);
        write(p, "CHANGELOG.md", "old\n");
        commit(p, "base");
        git(p, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git(p, &["checkout", "-q", "-b", "release"]);
        dir
    }

    fn bump(dir: &Path) {
        write(
            dir,
            "packages/aethyme/rust/Cargo.toml",
            &TOML.replace("0.9.0", "0.9.1"),
        );
        write(
            dir,
            "packages/aethyme/rust/Cargo.lock",
            &LOCK.replace(
                "aethyme-cli\"\nversion = \"0.9.0",
                "aethyme-cli\"\nversion = \"0.9.1",
            ),
        );
        write(dir, "CHANGELOG.md", "new\n");
    }

    /// Runs the gate with a fake `gh` that answers the pulls lookup from `prs`.
    fn run(dir: &Path, sha: &str, tag: &str, prs: &str) -> (bool, String) {
        let bin = tempfile::tempdir().unwrap();
        let gh = bin.path().join("gh");
        super::write_executable(&gh, "#!/bin/sh\ncat \"$FAKE_PRS\"\n");
        let prs_file = bin.path().join("prs.json");
        std::fs::write(&prs_file, prs).unwrap();
        let path = format!(
            "{}:{}",
            bin.path().display(),
            std::env::var("PATH").unwrap()
        );
        let out = Command::new("bash")
            .arg(
                aethyme_testkit::paths::repo_root()
                    .join(".github/scripts/verify-release-provenance.sh"),
            )
            .current_dir(dir)
            .env("PATH", path)
            .env("FAKE_PRS", &prs_file)
            .env("GITHUB_REPOSITORY", "owner/repo")
            .env("SHA", sha)
            .env("TAG", tag)
            .output()
            .unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    fn pr(sha: &str, repo: &str, head_ref: &str, state: &str, merged: bool) -> String {
        format!(
            r#"[{{"state":"{state}","merged_at":{},"merge_commit_sha":null,"base":{{"ref":"main"}},"head":{{"sha":"{sha}","ref":"{head_ref}","repo":{{"full_name":"{repo}"}}}}}}]"#,
            if merged {
                "\"2026-12-07T00:00:00Z\""
            } else {
                "null"
            }
        )
    }

    fn valid_release() -> (tempfile::TempDir, String) {
        let dir = fixture();
        bump(dir.path());
        let sha = commit(dir.path(), "bump");
        (dir, sha)
    }

    #[test]
    fn accepts_the_release_branch_and_rejects_each_violation() {
        let (dir, sha) = valid_release();
        let ok = pr(&sha, "owner/repo", BRANCH, "open", false);
        let (accepted, err) = run(dir.path(), &sha, "v0.9.1", &ok);
        assert!(accepted, "valid release refused: {err}");

        // Version mismatch.
        let (accepted, err) = run(dir.path(), &sha, "v0.9.2", &ok);
        assert!(!accepted && err.contains("workspace version"), "{err}");
        // Fork pull request.
        let (accepted, _) = run(
            dir.path(),
            &sha,
            "v0.9.1",
            &pr(&sha, "fork/repo", BRANCH, "open", false),
        );
        assert!(!accepted);
        // Wrong branch name.
        let (accepted, _) = run(
            dir.path(),
            &sha,
            "v0.9.1",
            &pr(&sha, "owner/repo", "feature/x", "open", false),
        );
        assert!(!accepted);
        // Closed, unmerged pull request.
        let (accepted, _) = run(
            dir.path(),
            &sha,
            "v0.9.1",
            &pr(&sha, "owner/repo", BRANCH, "closed", false),
        );
        assert!(!accepted);
        // No pull request at all.
        let (accepted, _) = run(dir.path(), &sha, "v0.9.1", "[]");
        assert!(!accepted);
        // The pull request head is another commit.
        let (accepted, _) = run(
            dir.path(),
            &sha,
            "v0.9.1",
            &pr(&"0".repeat(40), "owner/repo", BRANCH, "open", false),
        );
        assert!(!accepted);
    }

    #[test]
    fn rejects_a_disallowed_file_and_a_dependency_change() {
        let dir = fixture();
        bump(dir.path());
        write(dir.path(), "src/evil.rs", "fn main() {}\n");
        let sha = commit(dir.path(), "bump and extra");
        let ok = pr(&sha, "owner/repo", BRANCH, "open", false);
        let (accepted, err) = run(dir.path(), &sha, "v0.9.1", &ok);
        assert!(!accepted && err.contains("src/evil.rs"), "{err}");

        let dir = fixture();
        bump(dir.path());
        write(
            dir.path(),
            "packages/aethyme/rust/Cargo.lock",
            &LOCK
                .replace(
                    "aethyme-cli\"\nversion = \"0.9.0",
                    "aethyme-cli\"\nversion = \"0.9.1",
                )
                .replace("version = \"1.0.0", "version = \"1.0.1"),
        );
        let sha = commit(dir.path(), "bump and dependency");
        let ok = pr(&sha, "owner/repo", BRANCH, "open", false);
        let (accepted, err) = run(dir.path(), &sha, "v0.9.1", &ok);
        assert!(!accepted && err.contains("Cargo.lock"), "{err}");

        let dir = fixture();
        bump(dir.path());
        write(
            dir.path(),
            "packages/aethyme/rust/Cargo.toml",
            &TOML
                .replace("0.9.0", "0.9.1")
                .replace("serde = \"1\"", "serde = \"2\""),
        );
        let sha = commit(dir.path(), "bump and manifest edit");
        let ok = pr(&sha, "owner/repo", BRANCH, "open", false);
        let (accepted, err) = run(dir.path(), &sha, "v0.9.1", &ok);
        assert!(!accepted && err.contains("Cargo.toml"), "{err}");
    }

    /// Under `pipefail`, `writer | grep -q` fails when the writer dies of
    /// SIGPIPE after the match: it refused an allowed file in v0.8.288.
    #[test]
    fn no_check_pipes_into_grep_q() {
        let script = aethyme_testkit::paths::repo_root()
            .join(".github/scripts/verify-release-provenance.sh");
        let text = std::fs::read_to_string(script).unwrap();
        let piped: Vec<&str> = text
            .lines()
            .filter(|line| !line.trim_start().starts_with('#'))
            .filter(|line| line.contains("| grep -q"))
            .collect();
        assert!(piped.is_empty(), "use a here-string: {piped:?}");
    }

    #[test]
    fn rejects_an_orphan_branch() {
        let dir = fixture();
        git(dir.path(), &["checkout", "-q", "--orphan", "orphan"]);
        write(
            dir.path(),
            "packages/aethyme/rust/Cargo.toml",
            &TOML.replace("0.9.0", "0.9.1"),
        );
        let sha = commit(dir.path(), "orphan release");
        let ok = pr(&sha, "owner/repo", BRANCH, "open", false);
        let (accepted, err) = run(dir.path(), &sha, "v0.9.1", &ok);
        assert!(!accepted, "an orphan commit was accepted: {err}");
    }

    #[test]
    fn a_merged_release_needs_a_merge_commit_with_the_tag_as_second_parent() {
        let (dir, sha) = valid_release();
        let p = dir.path();
        git(p, &["checkout", "-q", "main"]);
        git(p, &["merge", "-q", "--no-ff", "-m", "Merge release", &sha]);
        let merge = git(p, &["rev-parse", "HEAD"]);
        git(p, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        let merged = |m: &str| {
            pr(&sha, "owner/repo", BRANCH, "closed", true).replace(
                "\"merge_commit_sha\":null",
                &format!("\"merge_commit_sha\":\"{m}\""),
            )
        };
        let (accepted, err) = run(p, &sha, "v0.9.1", &merged(&merge));
        assert!(accepted, "merge-commit release refused: {err}");

        // A squash or rebase merge is not a merge commit of the tagged commit.
        git(p, &["checkout", "-q", "-b", "squash", "HEAD~1"]);
        git(p, &["merge", "-q", "--squash", &sha]);
        let squash = commit(p, "squash release");
        let (accepted, err) = run(p, &sha, "v0.9.1", &merged(&squash));
        assert!(!accepted && err.contains("merge commit"), "{err}");
    }

    /// Main keeps moving while the release pull request is open: what main
    /// gained after the branch point is not a release-branch change.
    #[test]
    fn a_merged_release_ignores_what_main_gained_after_the_branch_point() {
        let (dir, sha) = valid_release();
        let p = dir.path();
        git(p, &["checkout", "-q", "main"]);
        write(p, "src/landed_meanwhile.rs", "fn landed() {}\n");
        commit(p, "another pull request lands on main");
        git(p, &["merge", "-q", "--no-ff", "-m", "Merge release", &sha]);
        let merge = git(p, &["rev-parse", "HEAD"]);
        git(p, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        let merged = pr(&sha, "owner/repo", BRANCH, "closed", true).replace(
            "\"merge_commit_sha\":null",
            &format!("\"merge_commit_sha\":\"{merge}\""),
        );
        let (accepted, err) = run(p, &sha, "v0.9.1", &merged);
        assert!(accepted, "valid release refused after main moved: {err}");
    }

    /// `git diff` pairs a deleted file with an added one; the allowlist must
    /// still see the deletion.
    #[test]
    fn a_source_file_renamed_onto_an_allowed_path_is_refused() {
        let dir = fixture();
        let p = dir.path();
        git(p, &["checkout", "-q", "main"]);
        write(p, "src/guard.rs", "fn guard() { check(); }\n");
        commit(p, "add guard");
        git(p, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git(p, &["checkout", "-q", "-b", "renamer"]);
        bump(p);
        git(p, &["mv", "src/guard.rs", "UPGRADING.md"]);
        let sha = commit(p, "bump and rename");
        let ok = pr(&sha, "owner/repo", BRANCH, "open", false);
        let (accepted, err) = run(p, &sha, "v0.9.1", &ok);
        assert!(!accepted && err.contains("src/guard.rs"), "{err}");
    }

    /// An intermediate commit of a merged release branch ("bump + evil", then
    /// "revert per review") is in main's history, but not on its first-parent
    /// line: it is not reviewed source.
    #[test]
    fn an_unreviewed_intermediate_commit_of_a_merged_release_is_refused() {
        let dir = fixture();
        let p = dir.path();
        bump(p);
        write(p, "src/evil.rs", "fn evil() {}\n");
        let intermediate = commit(p, "bump and unreviewed code");
        std::fs::remove_file(p.join("src/evil.rs")).unwrap();
        let head = commit(p, "revert per review");
        git(p, &["checkout", "-q", "main"]);
        git(p, &["merge", "-q", "--no-ff", "-m", "Merge release", &head]);
        let merge = git(p, &["rev-parse", "HEAD"]);
        git(p, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        let merged = pr(&head, "owner/repo", BRANCH, "closed", true).replace(
            "\"merge_commit_sha\":null",
            &format!("\"merge_commit_sha\":\"{merge}\""),
        );
        let (accepted, err) = run(p, &head, "v0.9.1", &merged);
        assert!(accepted, "the reviewed head was refused: {err}");
        let (accepted, err) = run(p, &intermediate, "v0.9.1", &merged);
        assert!(
            !accepted && err.contains("first-parent"),
            "an unreviewed intermediate commit was accepted: {err}"
        );
    }

    /// A commit on main's first-parent line that any pull request is
    /// associated with is not the plain "on main" case.
    #[test]
    fn a_main_commit_with_an_associated_pull_request_is_refused() {
        let dir = fixture();
        let p = dir.path();
        git(p, &["checkout", "-q", "main"]);
        write(
            p,
            "packages/aethyme/rust/Cargo.toml",
            &TOML.replace("0.9.0", "0.9.1"),
        );
        let sha = commit(p, "bump on main");
        git(p, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        let other = pr(&"0".repeat(40), "owner/repo", "feature/x", "closed", true);
        let (accepted, err) = run(p, &sha, "v0.9.1", &other);
        assert!(!accepted && err.contains("associated"), "{err}");
    }

    /// `git rev-list` output longer than a pipe buffer: a `grep -q` after it
    /// exits at the first match and rev-list dies of SIGPIPE, which pipefail
    /// reads as "not found", so the tip of a long history was refused.
    #[test]
    fn the_tip_of_a_long_main_history_is_accepted() {
        use std::io::Write;
        let dir = fixture();
        let p = dir.path();
        git(p, &["checkout", "-q", "main"]);
        let mut stream = String::new();
        for n in 0..6000 {
            let from = if n == 0 {
                "from refs/heads/main^0\n"
            } else {
                ""
            };
            stream.push_str(&format!(
                "commit refs/heads/main\ncommitter t <t@example.invalid> {} +0000\ndata 1\nc\n{from}\n",
                1_700_000_000 + n
            ));
        }
        let mut child = Command::new("git")
            .args(["fast-import", "--quiet"])
            .current_dir(p)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stream.as_bytes())
            .unwrap();
        assert!(child.wait().unwrap().success());
        git(p, &["reset", "-q", "--hard", "main"]);
        write(
            p,
            "packages/aethyme/rust/Cargo.toml",
            &TOML.replace("0.9.0", "0.9.1"),
        );
        let sha = commit(p, "bump on a long main");
        git(p, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        assert!(
            git(p, &["rev-list", "--first-parent", "--count", "HEAD"])
                .parse::<u32>()
                .unwrap()
                > 5000
        );
        let (accepted, err) = run(p, &sha, "v0.9.1", "[]");
        assert!(accepted, "the tip of main was refused: {err}");
    }

    #[test]
    fn a_commit_on_main_without_a_pull_request_is_accepted() {
        let dir = fixture();
        let p = dir.path();
        git(p, &["checkout", "-q", "main"]);
        write(
            p,
            "packages/aethyme/rust/Cargo.toml",
            &TOML.replace("0.9.0", "0.9.1"),
        );
        let sha = commit(p, "bump on main");
        git(p, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        let (accepted, err) = run(p, &sha, "v0.9.1", "[]");
        assert!(accepted, "{err}");
    }
}
