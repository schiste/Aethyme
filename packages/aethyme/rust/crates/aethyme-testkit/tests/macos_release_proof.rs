//! The Apple Silicon release is built on an Intel Mac, which cannot run it.
//! These tests pin what keeps that safe: nothing is published before a proof
//! that the archive ran, and a check that was not run is never named as one
//! that passed. The scripts' behaviour is tested by `test-*-macos-*.sh`.

fn repo_file(path: &str) -> String {
    std::fs::read_to_string(aethyme_testkit::paths::repo_root().join(path)).unwrap()
}

/// The step named `name`, up to the next step.
fn step<'a>(yaml: &'a str, name: &str) -> &'a str {
    let start = yaml
        .find(&format!("- name: {name}\n"))
        .unwrap_or_else(|| panic!("step {name:?} is missing"));
    yaml[start..].split("\n\n").next().unwrap()
}

#[test]
fn nothing_is_published_before_the_archive_is_proven_to_run() {
    let release = repo_file(".github/workflows/release.yml");
    let phase_one = &release[release.find("\n  release-macos:\n").unwrap()..];
    let phase_one = &phase_one[..phase_one.find("\n  release:\n").unwrap()];
    let at = |name: &str| {
        phase_one
            .find(&format!("- name: {name}\n"))
            .unwrap_or_else(|| panic!("step {name:?} is missing"))
    };
    let order = [
        at("Sign and verify the macOS archive"),
        at("Create the draft release with the macOS assets"),
        at("Check the full macOS asset set is on the release"),
        at("Wait for proof that the archive runs on Apple Silicon"),
        at("Publish the macOS release"),
    ];
    assert!(order.is_sorted(), "{order:?}");
    assert_eq!(phase_one.matches("draft=false").count(), 1);
    assert!(phase_one.find("draft=false").unwrap() > order[4]);

    let wait = step(
        phase_one,
        "Wait for proof that the archive runs on Apple Silicon",
    );
    assert!(wait.contains("wait-macos-smoke-proof.sh \"$REF_NAME\""));
    assert!(wait.contains("publish-macos/aethyme-${REF_NAME}-aarch64-apple-darwin.tar.gz"));
    assert!(wait.contains("WAIT_SECONDS: \"2700\""));
    assert!(!wait.contains("continue-on-error") && !wait.contains("if:"));
    assert!(phase_one.contains("      statuses: read\n"));
    assert!(!release.contains("statuses: write"));

    // The one workflow that may post the proof can do nothing else.
    let proof = repo_file(".github/workflows/release-macos-proof.yml");
    assert!(proof.contains("\non:\n  workflow_dispatch:\n"));
    assert!(proof.contains("\npermissions:\n  contents: read\n  statuses: write\n\njobs:\n"));
    assert_eq!(proof.matches("write").count(), 1);
    assert!(proof.contains("    if: github.ref == 'refs/heads/main'\n"));
    assert_eq!(proof.matches(" uses: ").count(), 1);
    assert!(proof.contains("uses: actions/checkout@"));
    assert_eq!(proof.matches("run: ").count(), 1);
    assert!(!proof.split("run: ").nth(1).unwrap().contains("${{"));
}

/// Every step that runs the built binaries is skipped where they cannot run,
/// and its replacement has another name. The cache key names the runner's
/// architecture, so the warm-up must run where the release builds.
#[test]
fn the_steps_and_the_cache_fit_the_runner_that_builds() {
    let runner = "macos-26-intel";
    let release = repo_file(".github/workflows/release.yml");
    let build = &release[release.find("\n  build-macos-aarch64:\n").unwrap()..];
    assert!(build[..build.find("\n    steps:").unwrap()].contains(&format!("runs-on: {runner}\n")));
    let warm = repo_file(".github/workflows/release-cache-warm.yml");
    assert!(warm.contains(&format!(
        "- os: {runner}\n            target: aarch64-apple-darwin\n"
    )));

    let action = repo_file(".github/actions/build-release-target/action.yml");
    let host = step(&action, "Check whether this runner can run the target");
    assert!(host.contains("\"aarch64-apple-darwin x86_64\") runs=false ;;"));
    assert!(host.contains("*) runs=true ;;"));
    for name in [
        "Verify release version contract",
        "Verify embedded release versions",
        "Smoke installed archive",
    ] {
        assert!(
            step(&action, name).contains("steps.host.outputs.runs == 'true'"),
            "{name}"
        );
    }
    for name in [
        "Verify release contract without the binaries that cannot run here",
        "Inspect the archive that this runner cannot run",
    ] {
        assert!(
            step(&action, name).contains("if: steps.host.outputs.runs == 'false'"),
            "{name}"
        );
    }
    let skipped = "production_crates_and_binaries_share_the_release_version";
    assert!(action.contains(&format!("--skip {skipped}")));
    let contract = "packages/aethyme/rust/crates/aethyme-testkit/tests/release_contract.rs";
    assert!(repo_file(contract).contains(&format!("fn {skipped}()")));
}
