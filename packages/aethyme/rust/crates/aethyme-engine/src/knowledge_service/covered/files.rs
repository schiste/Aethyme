//! What counts as source. The rule is generic: a tracked file with a code
//! extension that is not a test, a fixture, generated or vendored, by its path
//! or by the repository's `linguist-generated` / `linguist-vendored` attribute.
use super::*;
use crate::knowledge_service::curate::source::git;
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Listing {
    pub source: BTreeSet<String>,
    /// Lines of each source file as it is in the checkout.
    pub lines: BTreeMap<String, usize>,
    /// Count per reason, so nothing is left out silently.
    pub left_out: BTreeMap<&'static str, usize>,
}

const CODE: &[&str] = &[
    "bash", "c", "cc", "cjs", "clj", "cpp", "cs", "cu", "dart", "erl", "ex", "exs", "go",
    "graphql", "h", "hpp", "hs", "java", "jl", "js", "jsx", "kt", "lua", "m", "metal", "mjs", "ml",
    "mm", "nim", "php", "proto", "ps1", "py", "r", "rb", "rs", "scala", "sh", "sql", "svelte",
    "swift", "tf", "ts", "tsx", "vue", "zig", "zsh",
];

pub(super) fn list(root: &Path, scope: &[String]) -> Result<Listing, &'static str> {
    let _span = crate::phase_spans::span("knowledge_coverage_files");
    let tracked = git(root, &["ls-files", "-z"])?;
    let declared = declared(root)?;
    let mut listing = Listing {
        source: BTreeSet::new(),
        lines: BTreeMap::new(),
        left_out: ["tests", "fixtures", "generated", "vendored", "not_code"]
            .map(|reason| (reason, 0))
            .into(),
    };
    for path in tracked.split(|&b| b == 0).filter(|p| !p.is_empty()) {
        let path = String::from_utf8_lossy(path).into_owned();
        let under = |dir: &String| {
            dir.is_empty()
                || path
                    .strip_prefix(dir.as_str())
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        };
        if !scope.is_empty() && !scope.iter().any(under) {
            continue;
        }
        match declared.get(&path).copied().or_else(|| excluded(&path)) {
            Some(reason) => *listing.left_out.entry(reason).or_default() += 1,
            None => {
                let file = root.join(&path);
                // A link or a missing file counts as a file without lines.
                let bytes = std::fs::symlink_metadata(&file)
                    .is_ok_and(|meta| meta.is_file())
                    .then(|| std::fs::read(&file).ok())
                    .flatten()
                    .unwrap_or_default();
                let ended = bytes.iter().filter(|&&b| b == b'\n').count();
                let open = usize::from(bytes.last().is_some_and(|&b| b != b'\n'));
                listing.lines.insert(path.clone(), ended + open);
                listing.source.insert(path);
            }
        }
    }
    Ok(listing)
}

/// Files the repository itself marks, in one Git process per attribute.
fn declared(root: &Path) -> Result<BTreeMap<String, &'static str>, &'static str> {
    let mut marked = BTreeMap::new();
    for reason in ["generated", "vendored"] {
        let set = format!(":(attr:linguist-{reason})");
        let truthy = format!(":(attr:linguist-{reason}=true)");
        // Attribute pathspecs need the magic that `git()` turns off.
        let output = std::process::Command::new("git")
            .current_dir(root)
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_LITERAL_PATHSPECS")
            .args(["ls-files", "-z", "--", &set, &truthy])
            .output()
            .map_err(|_| "unavailable")?;
        if !output.status.success() {
            return Err("unavailable");
        }
        for path in output.stdout.split(|&b| b == 0).filter(|p| !p.is_empty()) {
            marked.insert(String::from_utf8_lossy(path).into_owned(), reason);
        }
    }
    Ok(marked)
}

pub(super) fn excluded(path: &str) -> Option<&'static str> {
    let (dirs, name) = path.rsplit_once('/').unwrap_or(("", path));
    let Some((stem, extension)) = name.rsplit_once('.') else {
        return Some("not_code");
    };
    if !CODE.contains(&extension.to_ascii_lowercase().as_str()) {
        return Some("not_code");
    }
    let within = |names: &[&str]| dirs.split('/').any(|dir| names.contains(&dir));
    if within(&[
        "vendor",
        "vendored",
        "third_party",
        "third-party",
        "node_modules",
    ]) {
        Some("vendored")
    } else if within(&["fixtures", "fixture", "testdata", "__snapshots__"]) {
        Some("fixtures")
    } else if within(&["generated", "__generated__", "dist"])
        || [".generated.", ".min.", ".pb.", ".g.dart", "_pb2."]
            .iter()
            .any(|mark| name.contains(mark))
    {
        Some("generated")
    } else if within(&[
        "tests",
        "test",
        "__tests__",
        "spec",
        "specs",
        "e2e",
        "benches",
    ]) || matches!(stem, "test" | "tests" | "conftest")
        || stem.starts_with("test_")
        || ["_test", "_tests", "_spec", ".test", ".spec"]
            .iter()
            .any(|end| stem.ends_with(end))
        || matches!(extension, "java" | "kt" | "swift" | "cs" | "php")
            && (stem.ends_with("Test") || stem.ends_with("Tests"))
    {
        Some("tests")
    } else {
        None
    }
}
