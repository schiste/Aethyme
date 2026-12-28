//! Whether a unit was built from local or external source.

use super::*;

/// Where a unit's sources came from, by its dep-info file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SourceOrigin {
    /// A path package: a workspace member or another local package.
    Local,
    /// A registry or git dependency.
    External,
}

/// Path fragments of the source directories cargo builds registry and git
/// dependencies from, under its home.
const EXTERNAL_SOURCE_MARKERS: [&str; 2] = ["/registry/src/", "/git/checkouts/"];

/// The most of a dep-info file read to judge it.
const DEP_INFO_READ_LIMIT: u64 = 256 * 1024;

/// The origin a dep-info file's text gives: the sources of its first rule
/// (`<output>: <source> ...`). `None` when it names none.
pub(super) fn origin_of_dep_info(text: &str) -> Option<SourceOrigin> {
    let (_, sources) = text.lines().next()?.split_once(": ")?;
    let sources = sources.trim();
    if sources.is_empty() {
        return None;
    }
    let sources = sources.replace('\\', "/");
    Some(
        if EXTERNAL_SOURCE_MARKERS
            .iter()
            .any(|marker| sources.contains(marker))
        {
            SourceOrigin::External
        } else {
            SourceOrigin::Local
        },
    )
}

/// The origin of the dep-info file at `path`, `None` when it cannot be read
/// or names no source.
fn dep_info_origin(path: &Path) -> Option<SourceOrigin> {
    use std::io::Read as _;
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(DEP_INFO_READ_LIMIT)
        .read_to_string(&mut text)
        .ok()?;
    origin_of_dep_info(&text)
}

/// The packages of `units` (one profile's) that are local: some unit's
/// dep-info names local sources and none names an external one.
pub(super) fn local_packages(profile: &Path, units: &[Unit]) -> std::collections::BTreeSet<String> {
    let outputs = outputs_by_hash(&profile.join("deps"));
    let mut verdicts: BTreeMap<&str, bool> = BTreeMap::new();
    for unit in units {
        let own = match unit.layout {
            UnitLayout::Shared => Vec::new(),
            UnitLayout::PerUnit => unit_outputs(&profile.join("build").join(&unit.directory_name)),
        };
        let shared = match unit.layout {
            UnitLayout::Shared => outputs.get(&unit.hash),
            UnitLayout::PerUnit => None,
        };
        let origin = shared
            .into_iter()
            .flatten()
            .chain(&own)
            .filter(|output| {
                output
                    .path
                    .extension()
                    .is_some_and(|extension| extension == "d")
            })
            .find_map(|output| dep_info_origin(&output.path));
        match origin {
            Some(SourceOrigin::External) => {
                verdicts.insert(&unit.package, false);
            }
            Some(SourceOrigin::Local) => {
                verdicts.entry(&unit.package).or_insert(true);
            }
            None => {}
        }
    }
    verdicts
        .into_iter()
        .filter(|(_, local)| *local)
        .map(|(package, _)| package.to_string())
        .collect()
}

/// Entries of `deps/` or `examples/` by the unit hash in their name:
/// `<stem>-<hash>` with an optional extension (`.rlib`, `.rmeta`, `.d`,
/// `.dSYM`, ...). Sizes come from this listing; a directory counts zero.
pub(super) fn outputs_by_hash(directory: &Path) -> BTreeMap<String, Vec<Output>> {
    let mut found: BTreeMap<String, Vec<Output>> = BTreeMap::new();
    let Ok(entries) = std::fs::read_dir(directory) else {
        return found;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let stem = name.split_once('.').map_or(name.as_str(), |(stem, _)| stem);
        let Some((_, hash)) = unit_name(stem) else {
            continue;
        };
        let bytes = entry
            .metadata()
            .ok()
            .filter(std::fs::Metadata::is_file)
            .map_or(0, |metadata| metadata.len());
        found.entry(hash.to_string()).or_default().push(Output {
            path: entry.path(),
            bytes,
        });
    }
    found
}
