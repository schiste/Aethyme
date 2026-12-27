use std::collections::BTreeSet;

use crate::map::RepositoryMap;
use crate::model::analysis::{ExposureKind, FunctionFact, FunctionUsageFact};
use crate::model::edge::EdgeKind;
use crate::model::file::FileRole;

mod exposure;
mod roots;
pub(crate) use exposure::classify_exposure;
use exposure::{docs_config_reference_for_id, source_code_path_for_id};
use roots::{normalize_prefix, normalize_roots};

pub fn public_function_facts(
    map: &RepositoryMap,
    scope: &str,
    include_methods: bool,
) -> Vec<FunctionFact> {
    let scope = normalize_prefix(scope);
    let mut facts = map
        .functions
        .iter()
        .filter(|function| function.file_path.starts_with(&scope))
        .filter_map(|function| {
            let exposure_kind = classify_exposure(function, include_methods)?;
            let parent_class = function.parent_class_id.as_ref().and_then(|class_id| {
                map.classes
                    .iter()
                    .find(|class| &class.id == class_id)
                    .map(|class| class.name.to_string())
            });
            Some(FunctionFact {
                id: function.id.to_string(),
                name: function.name.to_string(),
                qualified_name: function.qualified_name.to_string(),
                defined_in: function.file_path.to_string(),
                line: function.line,
                language: function.language.to_string(),
                parent_class,
                exposure_kind,
            })
        })
        .collect::<Vec<_>>();
    facts.sort_by(|left, right| {
        left.defined_in
            .cmp(&right.defined_in)
            .then_with(|| left.line.cmp(&right.line))
            .then_with(|| left.name.cmp(&right.name))
    });
    facts
}

pub fn function_usage_fact(
    map: &RepositoryMap,
    fact: &FunctionFact,
    boundary: &str,
    searched_roots: &[String],
) -> FunctionUsageFact {
    let boundary = normalize_prefix(boundary);
    let roots = normalize_roots(searched_roots);
    let mut internal = BTreeSet::new();
    let mut external = BTreeSet::new();
    let mut docs_config = BTreeSet::new();

    // Use the inverted edge index instead of scanning every edge in the map.
    // For 30K functions × 3.8M edges on MediaWiki, the old scan was O(F × E);
    // this is O(F × in_degree).
    for &edge_idx in map.edges_to(&fact.id) {
        let edge = &map.edges[edge_idx];
        if matches!(edge.kind, EdgeKind::References | EdgeKind::Documents)
            && let Some((reference, reference_path)) = docs_config_reference_for_id(map, &edge.from)
        {
            if roots.is_empty() || roots.iter().any(|root| reference_path.starts_with(root)) {
                docs_config.insert(reference);
            }
            continue;
        }
        if !matches!(edge.kind, EdgeKind::Calls | EdgeKind::References) {
            continue;
        }
        let Some(caller_path) = source_code_path_for_id(map, &edge.from) else {
            continue;
        };
        if !roots.is_empty() && !roots.iter().any(|root| caller_path.starts_with(root)) {
            continue;
        }
        let display = map.display_for(&edge.from);
        if caller_path.starts_with(&boundary) {
            internal.insert(display);
        } else {
            external.insert(display);
        }
    }

    FunctionUsageFact {
        function: fact.clone(),
        boundary: boundary.trim_end_matches('/').to_string(),
        searched_roots: roots,
        internal_callers: internal.into_iter().collect(),
        external_callers: external.into_iter().collect(),
        docs_config_references: docs_config.into_iter().collect(),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::{function_usage_fact, public_function_facts};
    use crate::map::RepositoryMap;

    fn temp_repo(name: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        std::env::temp_dir().join(format!("aethyme_engine_{name}_{nonce}"))
    }

    #[test]
    fn public_function_facts_finds_exported_top_level_python_functions() {
        let root = temp_repo("facts_public_functions");
        fs::create_dir_all(root.join("src/indexing")).expect("create repo");
        fs::write(
            root.join("src/indexing/service.py"),
            "def public_one():\n    return 1\n\n\
             def _private_one():\n    return 2\n\n\
             class Thing:\n    def public_method(self):\n        return 3\n",
        )
        .expect("write source");

        let map = RepositoryMap::build(&root).expect("build map");
        let facts = public_function_facts(&map, "src/indexing", false);
        let names = facts
            .iter()
            .map(|fact| fact.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, vec!["public_one"]);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn function_usage_fact_separates_internal_and_external_callers() {
        let root = temp_repo("facts_usage");
        fs::create_dir_all(root.join("src/indexing")).expect("create indexing");
        fs::create_dir_all(root.join("src/api")).expect("create api");
        fs::create_dir_all(root.join("docs")).expect("create docs");
        fs::write(
            root.join("src/indexing/service.py"),
            "def exported_helper():\n    return 1\n\n\
             def local_user():\n    return exported_helper()\n",
        )
        .expect("write service");
        fs::write(
            root.join("src/api/routes.py"),
            "from src.indexing.service import exported_helper\n\n\
             def handler():\n    return exported_helper()\n",
        )
        .expect("write external caller");
        fs::write(
            root.join("docs/notes.md"),
            "# Notes\n\n`exported_helper` is documented here but is not called.\n",
        )
        .expect("write docs");

        let map = RepositoryMap::build(&root).expect("build map");
        let fact = public_function_facts(&map, "src/indexing", false)
            .into_iter()
            .find(|fact| fact.name == "exported_helper")
            .expect("exported_helper fact");
        let usage = function_usage_fact(&map, &fact, "src/indexing", &["src".to_string()]);

        assert_eq!(
            usage.internal_callers,
            vec!["src/indexing/service.py::local_user".to_string()]
        );
        assert_eq!(
            usage.external_callers,
            vec!["src/api/routes.py::handler".to_string()]
        );
        assert!(
            !usage
                .external_callers
                .iter()
                .any(|caller| caller.contains("notes.md"))
        );
        assert_eq!(usage.docs_config_references, Vec::<String>::new());

        let usage_with_docs = function_usage_fact(&map, &fact, "src/indexing", &[]);
        assert_eq!(
            usage_with_docs.docs_config_references,
            vec!["doc:docs/notes.md".to_string()]
        );
        assert_eq!(usage_with_docs.internal_callers, usage.internal_callers);
        assert_eq!(usage_with_docs.external_callers, usage.external_callers);

        let _ = fs::remove_dir_all(&root);
    }
}
