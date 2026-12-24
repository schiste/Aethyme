//! Which areas and files to start with.

use super::*;

// ── Overview context ────────────────────────────────────────────────

pub(super) fn build_overview_context(root: &Path, map: &RepositoryMap) -> String {
    let mut sections = Vec::new();

    // Languages + size
    let lang_str = if map.snapshot.languages.is_empty() {
        "unknown".to_string()
    } else {
        map.snapshot.languages.join(", ")
    };
    sections.push(format!(
        "**Repository:** {} files, languages: {}\n",
        map.files.len(),
        lang_str,
    ));

    // README excerpt — prefer root README.md over nested READMEs
    let readme_path = find_root_readme(map);
    if let Some(path) = &readme_path
        && let Some(header) = read_file_header(root, path, 25)
    {
        sections.push(format!("### README (`{path}`)\n```\n{header}\n```\n"));
    }

    // Root-level entry points (source files at repo root)
    let root_sources: Vec<&str> = map
        .files
        .iter()
        .filter(|f| matches!(f.role, FileRole::Source) && !f.path.contains('/'))
        .map(|f| f.path.as_str())
        .collect();

    if !root_sources.is_empty() {
        let mut entry_section = String::from("### Entry Points (root-level source files)\n");
        for path in root_sources.iter().take(8) {
            let description = describe_entry_point(root, path);
            entry_section.push_str(&format!("- `{path}` — {description}\n"));
        }
        sections.push(entry_section);
    }

    // Bootstrap chain — trace from entry points into includes/
    let bootstrap_files = find_bootstrap_chain(root, map, &root_sources);
    if !bootstrap_files.is_empty() {
        let mut section = String::from("### Bootstrap Chain\n");
        section.push_str(&bootstrap_files.join(" → "));
        section.push('\n');
        sections.push(section);
    }

    // Manifests
    let manifests: Vec<&str> = map
        .configs
        .iter()
        .filter(|config| config.value.is_none())
        .filter(|c| {
            !c.path.contains('/')
                && matches!(
                    c.config_type.as_str(),
                    "package_json" | "composer" | "cargo" | "pyproject" | "gemfile" | "go_mod"
                )
        })
        .map(|c| c.path.as_str())
        .collect();

    if !manifests.is_empty() {
        let mut section = String::from("### Manifests\n");
        for path in manifests.iter().take(4) {
            let desc = describe_manifest(root, path);
            section.push_str(&format!("- `{path}` — {desc}\n"));
        }
        sections.push(section);
    }

    // Top areas by file count (excluding vendor/generated)
    let excluded = super::super::snippets::EXCLUDED_AREAS;
    let mut area_counts: Vec<(&str, usize)> = map
        .areas
        .iter()
        .filter(|a| {
            !a.inferred
                && !a.path_prefix.contains('/')
                && !a.name.starts_with('.')
                && !excluded.contains(&a.path_prefix.as_str())
        })
        .map(|a| {
            let count = map
                .files
                .iter()
                .filter(|f| f.path.starts_with(&format!("{}/", a.path_prefix)))
                .count();
            (a.path_prefix.as_str(), count)
        })
        .filter(|(_, count)| *count > 0)
        .collect();
    area_counts.sort_by_key(|entry| std::cmp::Reverse(entry.1));

    if !area_counts.is_empty() {
        let mut section = String::from("### Structure (top directories by file count)\n");
        for (name, count) in area_counts.iter().take(10) {
            // Add sub-area summary for the largest areas
            let sub_areas = top_sub_areas(map, name, 5);
            if sub_areas.is_empty() {
                section.push_str(&format!("- `{name}/` ({count} files)\n"));
            } else {
                let subs = sub_areas.join(", ");
                section.push_str(&format!("- `{name}/` ({count} files) — key: {subs}\n"));
            }
        }
        sections.push(section);
    }

    // Suggested starting files for exploration
    let starting_files = suggest_starting_files(root, map);
    if !starting_files.is_empty() {
        let mut section = String::from("### Suggested Starting Files\n");
        for (path, reason) in &starting_files {
            section.push_str(&format!("- `{path}` — {reason}\n"));
        }
        sections.push(section);
    }

    sections.join("\n")
}
