//! PSR-4 autoload maps of the `composer.json` files of a map, and the file a
//! class name or include path resolves to.

use std::collections::HashMap;

use aethyme_graph_storage::main_graph::RawRef;

use super::php_extract::INCLUDE;
use super::{dirname, file_name, join, json_of, normalize};

/// `(namespace prefix with a trailing \, directory)`, longest prefix first.
#[derive(Default)]
pub(super) struct PhpModel {
    psr4: Vec<(String, String)>,
}

impl PhpModel {
    pub(super) fn build(configs: &HashMap<String, Vec<u8>>) -> Self {
        let mut psr4: Vec<(String, String)> = Vec::new();
        let mut paths: Vec<&String> = configs
            .keys()
            .filter(|path| file_name(path) == "composer.json")
            .collect();
        paths.sort();
        for path in paths {
            psr4.extend(psr4_of(path, &configs[path]).unwrap_or_default());
        }
        psr4.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.cmp(b)));
        Self { psr4 }
    }

    /// `(target, unresolved-local)`: a path or class that should name a file
    /// of this repository (an include, or a class under a PSR-4 prefix) and
    /// finds none is unresolved-local; a class outside every prefix belongs
    /// to a dependency or the language.
    pub(super) fn resolve(
        &self,
        lookup: &dyn Fn(&str) -> Option<u32>,
        from: &str,
        reference: &RawRef,
    ) -> (Option<u32>, bool) {
        if reference.names.iter().any(|name| name == INCLUDE) {
            let found = self.include(lookup, from, &reference.spec);
            return (found, found.is_none());
        }
        let class = reference.spec.trim_start_matches('\\');
        let mut local = false;
        for (prefix, directory) in &self.psr4 {
            let Some(rest) = class.strip_prefix(prefix.as_str()) else {
                continue;
            };
            let rest = rest.trim_start_matches('\\');
            if rest.is_empty() {
                continue;
            }
            local = true;
            let file = join(directory, &format!("{}.php", rest.replace('\\', "/")));
            if let Some(found) = lookup(&file) {
                return (Some(found), false);
            }
        }
        (None, local)
    }

    /// An include path: beside the including file, then from the root.
    fn include(&self, lookup: &dyn Fn(&str) -> Option<u32>, from: &str, spec: &str) -> Option<u32> {
        if spec.starts_with('/') {
            return None;
        }
        let beside = normalize(&join(dirname(from), spec));
        let from_root = (!spec.starts_with('.')).then(|| normalize(spec)).flatten();
        [beside, from_root]
            .into_iter()
            .flatten()
            .find_map(|candidate| lookup(&candidate))
    }
}

/// `(namespace prefix, directory)` of the `autoload` and `autoload-dev` PSR-4
/// maps of one `composer.json`, directories as repository paths; `None` when
/// the file cannot be parsed. The resolver and the manifest signature both
/// read manifests through this.
pub(super) fn psr4_of(path: &str, bytes: &[u8]) -> Option<Vec<(String, String)>> {
    let manifest = json_of(bytes)?;
    let mut entries = Vec::new();
    for section in ["autoload", "autoload-dev"] {
        let Some(map) = manifest.pointer(&format!("/{section}/psr-4")) else {
            continue;
        };
        for (prefix, target) in map.as_object()? {
            let targets = match target {
                serde_json::Value::String(one) => vec![one.as_str()],
                serde_json::Value::Array(many) => {
                    many.iter().filter_map(|value| value.as_str()).collect()
                }
                _ => Vec::new(),
            };
            for directory in targets {
                let joined = join(dirname(path), directory.trim_end_matches('/'));
                entries.extend(normalize(&joined).map(|dir| (prefix.clone(), dir)));
            }
        }
    }
    entries.sort();
    Some(entries)
}
