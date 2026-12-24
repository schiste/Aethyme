//! Path classification.

use super::*;

pub fn repo_overview_seed(map: &RepositoryMap) -> Vec<String> {
    overview_seed(
        &map.docs,
        &map.areas,
        &map.functions,
        map.configs
            .iter()
            .filter(|config| config.value.is_none())
            .map(|config| config.path.as_str()),
    )
}

// A stored overview already projects config files. The full map must
// exclude individual value nodes before handing over its paths.
pub(in crate::graph) fn overview_seed<'a>(
    docs: &'a [crate::model::doc::DocNode],
    areas: &'a [crate::model::area::AreaNode],
    functions: &'a [crate::model::function::FunctionNode],
    configs: impl IntoIterator<Item = &'a str>,
) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    docs.iter()
        .filter(|doc| matches!(doc.doc_type.as_str(), "readme" | "architecture"))
        .map(|doc| doc.path.as_str())
        .chain(
            areas
                .iter()
                .filter(|area| !area.inferred)
                .map(|area| area.name.as_str()),
        )
        .chain(
            functions
                .iter()
                .filter(|function| function.name == "main")
                .map(|function| function.file_path.as_str()),
        )
        .chain(configs)
        .filter(|path| seen.insert(*path))
        .map(str::to_owned)
        .collect()
}
