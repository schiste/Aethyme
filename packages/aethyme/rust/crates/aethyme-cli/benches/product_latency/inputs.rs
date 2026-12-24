//! Fixture and binary locations.

use super::*;

pub(crate) fn copy_tree(source: &Path, destination: &Path) {
    for entry in fs::read_dir(source)
        .unwrap_or_else(|error| panic!("read fixture {}: {error}", source.display()))
    {
        let entry = entry.expect("read fixture entry");
        let from = entry.path();
        let to = destination.join(entry.file_name());
        if from.is_dir() {
            fs::create_dir_all(&to).expect("create fixture directory");
            copy_tree(&from, &to);
        } else {
            fs::copy(&from, &to).unwrap_or_else(|error| panic!("copy {}: {error}", from.display()));
        }
    }
}

pub(crate) fn binary_env(name: &str) -> PathBuf {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| path.is_file())
        .unwrap_or_else(|| {
            panic!("set {name} to the release executable; use scripts/bench-product-latency.sh")
        })
}

pub(crate) fn fixture_root() -> PathBuf {
    if let Some(fixture) = std::env::var_os("AETHYME_BENCH_FIXTURE") {
        let path = PathBuf::from(fixture)
            .canonicalize()
            .expect("AETHYME_BENCH_FIXTURE points to a checked-in Playground fixture");
        assert!(
            path.is_dir(),
            "benchmark fixture is not a directory: {}",
            path.display()
        );
        return path;
    }

    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../../packages/aethyme-eval/benchmarks/performance/fixture")
        .canonicalize()
        .expect("checked-in Playground fixture")
}
