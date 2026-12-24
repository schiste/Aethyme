//! PHP `use` imports, matched against the namespace a file declares.

use super::*;

#[derive(Debug)]
pub(in crate::linker) struct PhpNamespaces {
    root: PathBuf,
    /// Filled on first use: only files with a candidate symbol are read.
    declared: HashMap<String, OnceLock<Vec<String>>>,
}

impl PhpNamespaces {
    pub(in crate::linker) fn new(root: &Path, source_paths: &[String]) -> Self {
        PhpNamespaces {
            root: root.to_path_buf(),
            declared: source_paths
                .iter()
                .filter(|path| Language::of(path) == Language::Php)
                .map(|path| (path.clone(), OnceLock::new()))
                .collect(),
        }
    }

    /// Whether `file` declares `namespace`; `""` is the global namespace.
    fn declares(&self, file: &str, namespace: &str) -> bool {
        let Some(cell) = self.declared.get(file) else {
            return false;
        };
        let declared = cell.get_or_init(|| {
            let content = std::fs::read(self.root.join(file)).unwrap_or_default();
            let mut found: Vec<String> = String::from_utf8_lossy(&content)
                .lines()
                .filter_map(|line| {
                    let line = line.trim_start().trim_start_matches("<?php").trim_start();
                    let rest = line.strip_prefix("namespace ")?;
                    Some(rest.split([';', '{']).next()?.trim().to_string())
                })
                .collect();
            if found.is_empty() {
                found.push(String::new());
            }
            found
        });
        declared
            .iter()
            .any(|name| name.eq_ignore_ascii_case(namespace))
    }
}

impl GlobalSymbolIndex {
    pub(in crate::linker) fn resolve_php_import(
        &self,
        import: &FileImport,
    ) -> Option<ResolvedRecord> {
        if !import.is_named {
            return None;
        }
        let path = import.path.trim_start_matches('\\');
        let (namespace, name) = path.rsplit_once('\\').unwrap_or(("", path));
        let hits = self
            .by_name
            .get(name)?
            .iter()
            .filter(|record| record.kind != NodeKind::Method)
            .filter(|record| self.php.declares(&record.file, namespace))
            .cloned()
            .collect();
        unique(hits)
    }
}
