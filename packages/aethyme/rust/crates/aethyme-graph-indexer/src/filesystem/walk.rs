//! Walking the source tree.

use super::*;

/// Default ignore list: directories that universally never
/// contain content we want to index. Kept lowercase for
/// case-insensitive matching on case-insensitive filesystems.
const DEFAULT_IGNORE_DIRS: &[&str] = &[
    ".git",
    ".aethyme",
    "node_modules",
    "target",
    ".venv",
    "venv",
    ".tox",
    "__pycache__",
    "dist",
    "build",
    ".cache",
    ".pnpm-store",
    ".pytest_cache",
    ".ruff_cache",
    ".mypy_cache",
    ".next",
    ".nuxt",
    ".idea",
    ".vscode",
    ".DS_Store",
];

/// Default max file size — files larger than this are skipped. 5 MiB.
/// Hand-edited code rarely exceeds this; generated files and binary
/// blobs do. Caller can override via [`WalkOptions::max_file_size_bytes`].
const DEFAULT_MAX_FILE_SIZE: u64 = 5 * 1024 * 1024;

/// Walk the repo's source tree and produce one `IndexedFile` per
/// recognized file.
pub fn walk_source_tree(
    ctx: &IndexerContext,
    options: &WalkOptions,
) -> Result<FilesystemIndexResult, FilesystemIndexerError> {
    let max_size = options.max_file_size_bytes.unwrap_or(DEFAULT_MAX_FILE_SIZE);
    let mut files = Vec::new();
    let mut skipped = Vec::new();

    let root = ctx.repo_root().to_path_buf();
    let walker = WalkDir::new(&root).follow_links(false).into_iter();
    let filtered = walker.filter_entry(|e| {
        if e.path() == root {
            return true;
        }
        !is_ignored_dir(e.path(), &root, &options.extra_ignore_dirs)
    });

    for entry in filtered {
        let entry = entry.map_err(|e| FilesystemIndexerError::Walk {
            message: e.to_string(),
        })?;
        if !entry.file_type().is_file() {
            continue;
        }

        let Some(source_path) = relative_path(entry.path(), &root) else {
            continue;
        };

        let file_name = entry.file_name().to_string_lossy().into_owned();
        match classify_file(&file_name) {
            FileClassification::Ignored => {
                skipped.push(SkippedFile {
                    source_path: source_path.into(),
                    reason: SkipReason::UnrecognizedExtension,
                });
                continue;
            }
            FileClassification::Code { language } => {
                let read = read_metadata(entry.path(), max_size);
                match read {
                    Ok(Some(meta)) => {
                        let node = File::new(
                            ctx.repo_name(),
                            &source_path,
                            language,
                            meta.byte_size,
                            &meta.content_hash,
                        )
                        .map_err(FilesystemIndexerError::FileNode)?;
                        files.push(IndexedFile {
                            source_path: source_path.into(),
                            top_node: Node::File(node),
                            language: language.into(),
                        });
                    }
                    Ok(None) => skipped.push(SkippedFile {
                        source_path: source_path.into(),
                        reason: SkipReason::OverSizeLimit,
                    }),
                    Err(_) => skipped.push(SkippedFile {
                        source_path: source_path.into(),
                        reason: SkipReason::ReadError,
                    }),
                }
            }
            FileClassification::NonCode { format } => {
                let lang_label = non_code_format_label(&format);
                let node = NonCodeFile::new(ctx.repo_name(), &source_path, format)
                    .map_err(FilesystemIndexerError::NonCodeNode)?;
                files.push(IndexedFile {
                    source_path: source_path.into(),
                    top_node: Node::NonCodeFile(node),
                    language: lang_label.into(),
                });
            }
        }
    }

    // Canonical order for deterministic output.
    files.sort_by(|a, b| a.source_path.cmp(&b.source_path));
    skipped.sort_by(|a, b| a.source_path.cmp(&b.source_path));

    Ok(FilesystemIndexResult { files, skipped })
}

fn is_ignored_dir(path: &Path, root: &Path, extra: &[String]) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if DEFAULT_IGNORE_DIRS
        .iter()
        .any(|ig| ig.eq_ignore_ascii_case(name))
    {
        return true;
    }
    if let Ok(rel) = path.strip_prefix(root) {
        let rel_str = rel.to_string_lossy();
        if extra.iter().any(|ig| ig.as_str() == rel_str) {
            return true;
        }
    }
    false
}

fn relative_path(p: &Path, root: &Path) -> Option<String> {
    let rel = p.strip_prefix(root).ok()?;
    // Normalize to forward slashes for cross-platform stability.
    // Schema NodeIds use the path verbatim, so / is the canonical
    // separator on disk too.
    let mut out = String::with_capacity(rel.as_os_str().len());
    for (i, comp) in rel.components().enumerate() {
        if i > 0 {
            out.push('/');
        }
        out.push_str(&comp.as_os_str().to_string_lossy());
    }
    Some(out)
}
