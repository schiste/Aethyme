//! Units in directories of their own, as Cargo writes them since 1.100.

use super::*;

const OLD: &str = "aaaaaaaaaaaaaaaa";
const NEW: &str = "bbbbbbbbbbbbbbbb";

/// Write `files` (path under `directory`, content) as last written and read
/// `age` seconds ago.
fn write_aged(directory: &Path, files: &[(&str, &str)], age: u64) {
    let when = SystemTime::now() - Duration::from_secs(age);
    for (name, content) in files {
        let path = directory.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, content).unwrap();
        let times = std::fs::FileTimes::new()
            .set_modified(when)
            .set_accessed(when);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(times)
            .unwrap();
    }
}

/// The pinned Cargo itself: after a version bump a prune takes exactly the
/// first build's units, and Cargo then finds nothing to rebuild. Cargo does
/// not promise its layout, so this is what notices the next change.
#[test]
fn a_prune_of_a_real_cargo_target_leaves_the_current_build_fresh() {
    let tmp = tempfile::tempdir().unwrap();
    let target = tmp.path().join("target");
    let build = |version: &str| -> String {
        let manifest = format!(
            "[package]\nname = \"real-unit\"\nversion = \"{version}\"\nedition = \"2024\"\n"
        );
        std::fs::write(tmp.path().join("Cargo.toml"), manifest).unwrap();
        let output = std::process::Command::new(std::env::var_os("CARGO").expect("CARGO"))
            .args(["test", "--no-run", "--offline", "-j", "1", "--target-dir"])
            .arg(&target)
            .current_dir(tmp.path())
            .env_remove("RUSTC_WRAPPER")
            .env_remove("RUSTC_WORKSPACE_WRAPPER")
            .env_remove("CARGO_BUILD_TARGET")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(output.status.success(), "{text}");
        text
    };
    write_aged(
        tmp.path(),
        &[
            (
                "src/lib.rs",
                "include!(concat!(env!(\"OUT_DIR\"), \"/made.rs\"));\n",
            ),
            (
                "build.rs",
                "fn main() { println!(\"cargo::rerun-if-changed=build.rs\"); let out = \
                 std::env::var(\"OUT_DIR\").unwrap(); \
                 std::fs::write(format!(\"{out}/made.rs\"), \"pub fn made() {}\").unwrap(); }\n",
            ),
        ],
        60,
    );
    build("0.1.0");
    let first = unit_directories(&target.join("debug"));
    let mut first: Vec<String> = first.into_iter().map(|unit| unit.name).collect();
    build("0.2.0");

    let outcome = prune_superseded_units_in(
        &target,
        &tmp.path().join("staging"),
        u64::MAX,
        Instant::now() + Duration::from_secs(60),
        UnitScope::Worker(WorkerRule {
            now: SystemTime::now() + 2 * ACCESS_TIME_WINDOW,
            unused_for: ACCESS_TIME_WINDOW,
        }),
    );

    let mut staged: Vec<String> = outcome
        .staged
        .iter()
        .filter_map(|unit| unit.strip_prefix("debug/build/"))
        .map(str::to_string)
        .collect();
    staged.sort();
    first.sort();
    assert!(
        first.len() >= 3,
        "library, build script and its run: {first:?}"
    );
    assert_eq!(staged, first);
    assert!(outcome.bytes > 0);
    let again = build("0.2.0");
    assert!(!again.contains("Compiling"), "{again}");
    assert_eq!(rebuilt_units(&target, &outcome.staged), 0);
}

/// Units of both layouts supersede each other. A registry package stays, also
/// when its build script left a dep-info that looks local.
#[test]
fn a_mixed_target_loses_only_superseded_local_units() {
    let tmp = tempfile::tempdir().unwrap();
    let target = tmp.path().join("target");
    let profile = target.join("debug");
    const DAY: u64 = 24 * 60 * 60;
    let local = "/t/x: crates/work/src/lib.rs\n";
    let shared = format!("deps/work-{OLD}.d");
    let fingerprint = format!(".fingerprint/work-{OLD}/lib-work");
    write_aged(
        &profile,
        &[(&fingerprint, "1"), (&shared, local), (".cargo-lock", "")],
        3 * DAY,
    );
    let own = profile.join("build/work").join(NEW);
    write_aged(
        &own,
        &[("fingerprint/lib-work", "1"), ("out/work.d", local)],
        DAY,
    );
    for (hash, age) in [(OLD, 3 * DAY), (NEW, DAY)] {
        write_aged(
            &profile.join("build/registry-dep").join(hash),
            &[
                ("fingerprint/run-build-script-build-script-build", "1"),
                ("run/stdout", ""),
                ("out/native.d", "native.o: src/native.c\n"),
            ],
            age,
        );
    }

    let outcome = prune_superseded_units_in(
        &target,
        &tmp.path().join("staging"),
        u64::MAX,
        Instant::now() + Duration::from_secs(60),
        UnitScope::Worker(WorkerRule {
            now: SystemTime::now(),
            unused_for: ACCESS_TIME_WINDOW,
        }),
    );

    assert_eq!(outcome.staged, [format!("debug/.fingerprint/work-{OLD}")]);
    assert_eq!(outcome.not_local, 1);
    assert!(own.is_dir());
    assert!(profile.join("build/registry-dep").join(OLD).is_dir());
}
