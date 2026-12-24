//! Which areas and files to start with.

use super::*;

/// Generate detailed subsystem context: all public functions with their files.
/// This is appended to the main prompt when --subsystem is specified.
pub fn generate_subsystem_context(
    _repo_root: &Path,
    map: &RepositoryMap,
    subsystem: &str,
) -> String {
    let mut sections = Vec::new();
    let subsystem = subsystem.trim_end_matches('/');
    let subsystem_prefix = format!("{subsystem}/");

    let area_files: Vec<&str> = map
        .files
        .iter()
        .filter(|f| f.path.starts_with(&subsystem_prefix))
        .map(|f| f.path.as_str())
        .collect();

    sections.push(format!(
        "## Subsystem Detail: `{subsystem}/`\n\n\
         **Files:** {}\n",
        area_files.len()
    ));

    // List all classes in the subsystem
    let classes: Vec<String> = map
        .classes
        .iter()
        .filter(|c| c.file_path.starts_with(&subsystem_prefix))
        .map(|c| format!("- class `{}` in `{}`", c.name, c.file_path))
        .collect();

    if !classes.is_empty() {
        let mut section = String::from("### Classes\n");
        for c in &classes {
            section.push_str(&format!("{c}\n"));
        }
        sections.push(section);
    }

    // List public-like methods plus top-level functions with their files.
    let functions: Vec<String> = map
        .functions
        .iter()
        .filter(|f| {
            f.file_path.starts_with(&subsystem_prefix)
                && (f.parent_class_id.is_none() || f.signature.trim_start().starts_with("public "))
                && f.name != "__construct"
                && f.name != "__destruct"
                && f.name != "__init__"
        })
        .map(|f| format!("- `{}()` in `{}`", f.name, f.file_path))
        .collect();

    if !functions.is_empty() {
        let mut section = format!("### Public Functions ({} total)\n", functions.len());
        for f in &functions {
            section.push_str(&format!("{f}\n"));
        }
        sections.push(section);
    }

    // Files outside subsystem that import files from it
    let external_importers: Vec<String> = map
        .edges
        .iter()
        .filter(|e| {
            matches!(e.kind, EdgeKind::Imports)
                && !e.from.starts_with(&subsystem_prefix)
                && e.to.starts_with(&subsystem_prefix)
        })
        .map(|e| format!("- `{}` imports `{}`", e.from, e.to))
        .take(20)
        .collect();

    if !external_importers.is_empty() {
        let mut section = format!(
            "### External Consumers ({} files import from this subsystem)\n",
            external_importers.len()
        );
        for imp in &external_importers {
            section.push_str(&format!("{imp}\n"));
        }
        sections.push(section);
    }

    sections.join("\n")
}

// ── Area-specific context ───────────────────────────────────────────

pub(super) fn build_area_context(root: &Path, map: &RepositoryMap, area_name: &str) -> String {
    let mut sections = Vec::new();

    // Find files in this area
    let area_files: Vec<&str> = map
        .files
        .iter()
        .filter(|f| f.path.starts_with(&format!("{area_name}/")))
        .map(|f| f.path.as_str())
        .collect();

    sections.push(format!(
        "**Area:** `{area_name}/` ({} files)\n",
        area_files.len()
    ));

    // Sub-directories
    let mut subdirs: Vec<(&str, usize)> = map
        .areas
        .iter()
        .filter(|a| {
            a.path_prefix.starts_with(&format!("{area_name}/"))
                && a.path_prefix.matches('/').count() == area_name.matches('/').count() + 1
        })
        .map(|a| {
            let count = area_files
                .iter()
                .filter(|f| f.starts_with(&format!("{}/", a.path_prefix)))
                .count();
            (a.path_prefix.as_str(), count)
        })
        .filter(|(_, c)| *c > 0)
        .collect();
    subdirs.sort_by_key(|entry| std::cmp::Reverse(entry.1));

    if !subdirs.is_empty() {
        let mut section = String::from("### Sub-directories\n");
        for (name, count) in subdirs.iter().take(10) {
            section.push_str(&format!("- `{name}/` ({count} files)\n"));
        }
        sections.push(section);
    }

    // Key files: look for index/main/init/mod files, README, configs
    let key_file_patterns = [
        "index.",
        "main.",
        "__init__.",
        "mod.rs",
        "README",
        "package.json",
    ];
    let key_files: Vec<&str> = area_files
        .iter()
        .filter(|f| {
            let name = f.rsplit('/').next().unwrap_or(f);
            key_file_patterns
                .iter()
                .any(|p| name.starts_with(p) || name == *p)
        })
        .copied()
        .take(8)
        .collect();

    if !key_files.is_empty() {
        let mut section = String::from("### Key Files\n");
        for path in &key_files {
            if let Some(header) = read_file_header(root, path, 15) {
                let first_line = header.lines().next().unwrap_or("");
                section.push_str(&format!("- `{path}`: {first_line}\n"));
            }
        }
        sections.push(section);
    }

    // Symbols in this area (classes and top-level functions)
    let area_symbols: Vec<String> = map
        .classes
        .iter()
        .filter(|c| c.file_path.starts_with(&format!("{area_name}/")))
        .map(|c| format!("class `{}` in `{}`", c.name, c.file_path))
        .chain(
            map.functions
                .iter()
                .filter(|f| {
                    f.file_path.starts_with(&format!("{area_name}/"))
                        && f.name != "__construct"
                        && f.name != "__init__"
                })
                .take(15)
                .map(|f| format!("`{}()` in `{}`", f.name, f.file_path)),
        )
        .take(15)
        .collect();

    if !area_symbols.is_empty() {
        let mut section = String::from("### Key Symbols\n");
        for sym in &area_symbols {
            section.push_str(&format!("- {sym}\n"));
        }
        sections.push(section);
    }

    // Imports into/from this area
    let imports_from: Vec<String> = map
        .edges
        .iter()
        .filter(|e| {
            matches!(e.kind, EdgeKind::Imports)
                && e.from.contains(&format!("{area_name}/"))
                && !e.to.contains(&format!("{area_name}/"))
        })
        .map(|e| map.display_for(&e.to))
        .take(10)
        .collect();

    if !imports_from.is_empty() {
        let mut section =
            String::from("### External Dependencies (imports from outside this area)\n");
        let mut seen = std::collections::HashSet::new();
        for dep in &imports_from {
            if seen.insert(dep.clone()) {
                section.push_str(&format!("- `{dep}`\n"));
            }
        }
        sections.push(section);
    }

    sections.join("\n")
}
