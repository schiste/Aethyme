//! Reading fragments and building a snapshot from them.

use super::*;

pub(in crate::map) fn read_all_fragments(store: &FragmentStore) -> Result<Vec<Fragment>, String> {
    let paths = store
        .list_indexed_source_paths()
        .map_err(|err| format!("list indexed fragments: {err}"))?;
    let mut fragments = Vec::with_capacity(paths.len());
    for path in paths {
        let fragment = store
            .read_fragment(&path)
            .map_err(|err| format!("read fragment {path}: {err}"))?;
        fragments.push(fragment);
    }
    Ok(fragments)
}

pub(in crate::map) fn collect_fragment_files(
    fragments: &[Fragment],
) -> std::collections::BTreeMap<String, FragmentFileInfo> {
    let mut files = std::collections::BTreeMap::new();
    for fragment in fragments {
        let mut info = None;
        for node in fragment.nodes() {
            match node {
                Node::File(file) => {
                    info = Some(FragmentFileInfo {
                        path: file.path().to_string(),
                        language: optional_language(file.language()),
                        byte_size: file.byte_size(),
                        content_hash: file.content_hash().to_string(),
                    });
                    break;
                }
                Node::NonCodeFile(file) => {
                    info = Some(FragmentFileInfo {
                        path: file.path().to_string(),
                        language: Some(non_code_format_label(file.format()).to_string()),
                        byte_size: 0,
                        content_hash: format!("fragment-{}", file.path()),
                    });
                    break;
                }
                _ => {}
            }
        }
        let info = info.unwrap_or_else(|| FragmentFileInfo {
            path: fragment.file_path().to_string(),
            language: None,
            byte_size: 0,
            content_hash: format!("fragment-{}", fragment.file_path()),
        });
        files.insert(info.path.clone(), info);
    }
    files
}

pub(in crate::map) fn snapshot_from_files(root_path: String, files: &[FileNode]) -> RepoSnapshot {
    let mut languages = BTreeSet::new();
    let mut top_level_dirs = BTreeSet::new();
    let mut readme_path = None;
    let mut repo_files = Vec::with_capacity(files.len());

    for file in files {
        if let Some(language) = &file.language {
            languages.insert(language.clone());
        }
        if let Some((top, _rest)) = file.path.split_once('/') {
            top_level_dirs.insert(top.to_string());
        }
        if readme_path.is_none() {
            let lowercase = leaf_name(&file.path).to_ascii_lowercase();
            if lowercase == "readme.md" || lowercase == "readme" {
                readme_path = Some(file.path.clone());
            }
        }
        repo_files.push(RepoFile {
            path: file.path.clone(),
            language: file.language.clone(),
            line_count: file.line_count,
            size_bytes: file.size_bytes,
        });
    }

    repo_files.sort_by(|left, right| left.path.cmp(&right.path));

    RepoSnapshot {
        root: root_path,
        files: repo_files,
        languages: languages.into_iter().collect(),
        top_level_dirs: top_level_dirs.into_iter().collect(),
        readme_path,
    }
}
