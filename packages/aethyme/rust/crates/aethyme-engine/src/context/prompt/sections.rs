//! Which areas and files to start with.

use super::*;

// ── Testing context ─────────────────────────────────────────────────

pub(super) fn build_testing_context(root: &Path, map: &RepositoryMap) -> String {
    let mut sections = Vec::new();

    let test_files: Vec<&str> = map
        .files
        .iter()
        .filter(|f| matches!(f.role, FileRole::Test))
        .map(|f| f.path.as_str())
        .collect();

    sections.push(format!("**Test files:** {}\n", test_files.len()));

    // Test configs
    let test_configs: Vec<&str> = map
        .configs
        .iter()
        .filter(|config| config.value.is_none())
        .filter(|c| {
            let name = c.path.rsplit('/').next().unwrap_or(&c.path);
            name.contains("test")
                || name.contains("jest")
                || name.contains("vitest")
                || name.contains("phpunit")
                || name.contains("pytest")
                || name.contains("mocha")
        })
        .map(|c| c.path.as_str())
        .collect();

    if !test_configs.is_empty() {
        let mut section = String::from("### Test Configuration\n");
        for path in test_configs.iter().take(5) {
            if let Some(header) = read_file_header(root, path, 25) {
                section.push_str(&format!("**{path}:**\n```\n{header}\n```\n"));
            }
        }
        sections.push(section);
    }

    // Test directories
    let mut test_dirs: Vec<(&str, usize)> = map
        .areas
        .iter()
        .filter(|a| {
            let name = a.path_prefix.rsplit('/').next().unwrap_or(&a.path_prefix);
            name.contains("test") || name.contains("spec") || name == "__tests__"
        })
        .map(|a| {
            let count = test_files
                .iter()
                .filter(|f| f.starts_with(&format!("{}/", a.path_prefix)))
                .count();
            (a.path_prefix.as_str(), count)
        })
        .filter(|(_, c)| *c > 0)
        .collect();
    test_dirs.sort_by_key(|entry| std::cmp::Reverse(entry.1));

    if !test_dirs.is_empty() {
        let mut section = String::from("### Test Directories\n");
        for (name, count) in test_dirs.iter().take(8) {
            section.push_str(&format!("- `{name}/` ({count} test files)\n"));
        }
        sections.push(section);
    }

    sections.join("\n")
}

// ── Docs context ────────────────────────────────────────────────────

pub(super) fn build_docs_context(_root: &Path, map: &RepositoryMap) -> String {
    let mut sections = Vec::new();

    sections.push(format!("**Documentation files:** {}\n", map.docs.len()));

    // Group by type
    let readmes: Vec<&str> = map
        .docs
        .iter()
        .filter(|d| d.doc_type == "readme")
        .map(|d| d.path.as_str())
        .collect();
    let architecture: Vec<&str> = map
        .docs
        .iter()
        .filter(|d| d.doc_type == "architecture")
        .map(|d| d.path.as_str())
        .collect();
    let guides: Vec<&str> = map
        .docs
        .iter()
        .filter(|d| d.doc_type != "readme" && d.doc_type != "architecture")
        .map(|d| d.path.as_str())
        .take(10)
        .collect();

    if !readmes.is_empty() {
        let mut section = String::from("### READMEs\n");
        for path in readmes.iter().take(5) {
            section.push_str(&format!("- `{path}`\n"));
        }
        sections.push(section);
    }
    if !architecture.is_empty() {
        let mut section = String::from("### Architecture Docs\n");
        for path in &architecture {
            section.push_str(&format!("- `{path}`\n"));
        }
        sections.push(section);
    }
    if !guides.is_empty() {
        let mut section = String::from("### Other Documentation\n");
        for path in &guides {
            section.push_str(&format!("- `{path}`\n"));
        }
        sections.push(section);
    }

    sections.join("\n")
}

// ── Configs context ─────────────────────────────────────────────────

pub(super) fn build_configs_context(root: &Path, map: &RepositoryMap) -> String {
    let mut sections = Vec::new();

    sections.push(format!(
        "**Configuration files:** {}\n",
        map.configs
            .iter()
            .filter(|config| config.value.is_none())
            .count()
    ));

    // Root-level configs with excerpts
    let root_configs: Vec<&str> = map
        .configs
        .iter()
        .filter(|config| config.value.is_none())
        .filter(|c| !c.path.contains('/'))
        .map(|c| c.path.as_str())
        .collect();

    if !root_configs.is_empty() {
        let mut section = String::from("### Root Configuration\n");
        for path in root_configs.iter().take(8) {
            if let Some(header) = read_file_header(root, path, 15) {
                section.push_str(&format!("**{path}:**\n```\n{header}\n```\n"));
            }
        }
        sections.push(section);
    }

    sections.join("\n")
}
