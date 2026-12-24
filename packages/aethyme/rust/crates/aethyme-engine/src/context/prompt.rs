//! Agent prompt generation with pre-computed navigation context.
//!
//! Generates complete, paste-ready prompts that include task description
//! plus curated file excerpts derived from the repository graph.
//! The agent receives pre-digested context — not raw graph data.

use std::fs;
use std::path::Path;

use crate::map::RepositoryMap;
use crate::model::edge::EdgeKind;
use crate::model::file::FileRole;

mod bootstrap;
mod describe;
mod manifest;
mod overview;
mod readme;
mod sections;
mod subsystem;
mod suggestions;
use bootstrap::find_bootstrap_chain;
use describe::describe_entry_point;
use manifest::describe_manifest;
use overview::build_overview_context;
use readme::{extract_doc_comment, extract_module_docstring, find_root_readme, read_file_header};
use sections::{build_configs_context, build_docs_context, build_testing_context};
use subsystem::build_area_context;
pub use subsystem::generate_subsystem_context;
use suggestions::{suggest_starting_files, top_sub_areas};

/// Generate a complete agent-ready prompt with navigation context.
pub fn generate_prompt(
    repo_root: &Path,
    map: &RepositoryMap,
    task: &str,
    focus: Option<&str>,
) -> String {
    let focus = focus.unwrap_or("overview");

    let context = match focus {
        "overview" => build_overview_context(repo_root, map),
        "testing" => build_testing_context(repo_root, map),
        "docs" | "documentation" => build_docs_context(repo_root, map),
        "configs" | "configuration" => build_configs_context(repo_root, map),
        // Treat any other focus as an area name
        area => build_area_context(repo_root, map, area),
    };

    let framing = match focus {
        "overview" => {
            "\
The navigation context below is a pre-computed map of the repository structure \
derived from graph analysis. Use it as your starting point — validate and deepen \
by reading the actual source files listed. Focus on architecture, not surface \
descriptions."
        }
        "testing" => {
            "\
The navigation context below maps the testing infrastructure derived from graph \
analysis. Use it to locate test frameworks, configurations, and directories, then \
read the actual test files to understand the testing strategy."
        }
        _ => {
            "\
The navigation context below is a pre-computed map of this subsystem derived from \
graph analysis. Use it as your starting point — validate by reading the source files \
listed. Trace connections to understand how this area fits into the larger codebase."
        }
    };

    format!(
        "{task}\n\n\
         Repository path: {root}\n\n\
         {framing}\n\n\
         ## Navigation Context\n\n\
         {context}",
        task = task,
        root = repo_root.display(),
        framing = framing,
        context = context,
    )
}

#[cfg(test)]
mod tests;
