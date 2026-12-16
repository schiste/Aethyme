//! What the import map read for a `forbid_imports` check, per language, and
//! the rules it cannot check at all.
//!
//! A rule over files the map does not parse used to pass without a word. Each
//! finding now says how many files of every parsed language the rules
//! examined and how many of their imports resolved to no repository file
//! (external packages included), and warns once per rule and unsupported
//! language when the rule's `from` group holds files in a language the map
//! has no resolver for.

use std::collections::BTreeMap;

use aethyme_graph_indexer::import_map::UNRESOLVED_LOCAL;
use aethyme_graph_storage::main_graph::{EdgeKind, ImportMap, Lang};
use serde::{Deserialize, Serialize};

use crate::boundaries::{BoundaryPolicy, printable};

/// Source extensions the import map does not read, with the language name.
const UNSUPPORTED: [(&str, &str); 27] = [
    ("go", "Go"),
    ("java", "Java"),
    ("kt", "Kotlin"),
    ("kts", "Kotlin"),
    ("scala", "Scala"),
    ("rb", "Ruby"),
    ("cs", "C#"),
    ("c", "C"),
    ("h", "C/C++"),
    ("cc", "C++"),
    ("cpp", "C++"),
    ("cxx", "C++"),
    ("hpp", "C++"),
    ("m", "Objective-C"),
    ("mm", "Objective-C++"),
    ("swift", "Swift"),
    ("dart", "Dart"),
    ("ex", "Elixir"),
    ("exs", "Elixir"),
    ("lua", "Lua"),
    ("pl", "Perl"),
    ("zig", "Zig"),
    ("hs", "Haskell"),
    ("clj", "Clojure"),
    ("vue", "Vue"),
    ("svelte", "Svelte"),
    ("astro", "Astro"),
];

/// What one language contributed to a check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanguageScan {
    pub language: String,
    /// Files of this language the rules examined.
    pub files_scanned: usize,
    /// Their import references (`import`, `use`, `mod`, `require`, ...).
    pub imports: usize,
    /// Of those, the ones that resolved to no file of the repository.
    pub unresolved_imports: usize,
    /// Of those, the references that should have named a file of this
    /// repository (a missing module, an include outside the package, a root
    /// nothing declares) and found none. The check cannot call such a file
    /// clean, so a non-zero count stops it as unknown.
    #[serde(default)]
    pub unresolved_local: usize,
}

/// Per-language counts over `paths`, in the map. Markdown and unparsed files
/// are not languages the import check reads.
pub fn scan_languages<'a>(
    map: &ImportMap,
    paths: impl Iterator<Item = &'a str>,
) -> Vec<LanguageScan> {
    let mut scans: BTreeMap<&'static str, LanguageScan> = BTreeMap::new();
    for path in paths {
        let Some(index) = map.file_index(path) else {
            continue;
        };
        let file = &map.files[index];
        if matches!(file.lang, Lang::Unparsed | Lang::Markdown) {
            continue;
        }
        let name = file.lang.as_str();
        let scan = scans.entry(name).or_insert_with(|| LanguageScan {
            language: name.to_string(),
            files_scanned: 0,
            imports: 0,
            unresolved_imports: 0,
            unresolved_local: 0,
        });
        scan.files_scanned += 1;
        for reference in file.refs.iter().filter(|r| counts(r.kind)) {
            scan.imports += 1;
            scan.unresolved_imports += usize::from(reference.targets.is_empty());
            scan.unresolved_local += usize::from(is_unresolved_local(reference));
        }
    }
    scans.into_values().collect()
}

/// Whether the resolver marked `reference` unresolved-local.
pub fn is_unresolved_local(reference: &aethyme_graph_storage::main_graph::RawRef) -> bool {
    reference.names.iter().any(|name| name == UNRESOLVED_LOCAL)
}

fn counts(kind: EdgeKind) -> bool {
    matches!(
        kind,
        EdgeKind::Import
            | EdgeKind::TypeImport
            | EdgeKind::Dynamic
            | EdgeKind::Reexport
            | EdgeKind::PyLocal
    )
}

/// One warning per `forbid_imports` rule and unsupported language that the
/// rule's `from` group holds files of.
pub fn unsupported_warnings(policy: &BoundaryPolicy, map: &ImportMap) -> Vec<String> {
    let mut found: BTreeMap<(String, &'static str), (usize, String)> = BTreeMap::new();
    for file in map.files.iter().filter(|file| file.lang == Lang::Unparsed) {
        let extension = file.path.rsplit_once('.').map_or("", |(_, ext)| ext);
        let Some((_, language)) = UNSUPPORTED.iter().find(|(ext, _)| *ext == extension) else {
            continue;
        };
        let groups = policy.groups_for(&file.path);
        for [from, to] in &policy.forbid_imports {
            if groups.contains(&from.as_str()) {
                let entry = found
                    .entry((format!("{from} -> {to}"), language))
                    .or_insert_with(|| (0, file.path.clone()));
                entry.0 += 1;
            }
        }
    }
    found
        .into_iter()
        .map(|((rule, language), (count, example))| {
            format!(
                "forbid_imports rule `{}` is not checked for {count} {language} file(s) (e.g. \
                 `{}`): the import map has no {language} resolver, so a violation there passes",
                printable(&rule),
                printable(&example)
            )
        })
        .collect()
}
