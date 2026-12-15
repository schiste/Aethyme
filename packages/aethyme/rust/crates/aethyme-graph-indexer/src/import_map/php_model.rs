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
            let Some(manifest) = json_of(&configs[path]) else {
                continue;
            };
            for section in ["autoload", "autoload-dev"] {
                let Some(map) = manifest.pointer(&format!("/{section}/psr-4")) else {
                    continue;
                };
                for (prefix, target) in map.as_object().into_iter().flatten() {
                    let targets = match target {
                        serde_json::Value::String(one) => vec![one.as_str()],
                        serde_json::Value::Array(many) => {
                            many.iter().filter_map(|value| value.as_str()).collect()
                        }
                        _ => Vec::new(),
                    };
                    for directory in targets {
                        let joined = join(dirname(path), directory.trim_end_matches('/'));
                        if let Some(dir) = normalize(&joined) {
                            psr4.push((prefix.clone(), dir));
                        }
                    }
                }
            }
        }
        psr4.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.cmp(b)));
        Self { psr4 }
    }

    pub(super) fn resolve(
        &self,
        lookup: &dyn Fn(&str) -> Option<u32>,
        from: &str,
        reference: &RawRef,
    ) -> Option<u32> {
        if reference.names.iter().any(|name| name == INCLUDE) {
            if reference.spec.starts_with('/') {
                return None;
            }
            let beside = normalize(&join(dirname(from), &reference.spec))?;
            let from_root = (!reference.spec.starts_with('.'))
                .then(|| normalize(&reference.spec))
                .flatten();
            return [Some(beside), from_root]
                .into_iter()
                .flatten()
                .find_map(|candidate| lookup(&candidate));
        }
        let class = reference.spec.trim_start_matches('\\');
        self.psr4.iter().find_map(|(prefix, directory)| {
            let rest = class
                .strip_prefix(prefix.as_str())?
                .trim_start_matches('\\');
            if rest.is_empty() {
                return None;
            }
            lookup(&join(
                directory,
                &format!("{}.php", rest.replace('\\', "/")),
            ))
        })
    }
}
