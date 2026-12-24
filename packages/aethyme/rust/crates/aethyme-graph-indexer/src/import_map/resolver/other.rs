//! Resolving Python, document and data references.

use super::*;

impl<'a> Resolver<'a> {
    pub(in crate::import_map) fn resolve_python(
        &self,
        from: &str,
        spec: &str,
        names: &[String],
    ) -> Vec<u32> {
        let level = spec.bytes().take_while(|byte| *byte == b'.').count();
        let rest = &spec[level..];
        let module_path = rest.replace('.', "/");
        let mut bases: Vec<String> = Vec::new();
        if level > 0 {
            let mut directory = dirname(from).to_string();
            for _ in 1..level {
                directory = dirname(&directory).to_string();
            }
            bases.push(directory);
        } else {
            let directory = dirname(from);
            let is_ancestor = |root: &str| {
                root.is_empty() || directory == root || directory.starts_with(&format!("{root}/"))
            };
            let mut ordered: Vec<&String> = self
                .python_conftest_roots
                .iter()
                .filter(|root| is_ancestor(root))
                .collect();
            ordered.sort_by_key(|root| std::cmp::Reverse(root.len()));
            bases.extend(ordered.into_iter().cloned());
            let mut globals: Vec<&String> = self.python_global_roots.iter().collect();
            globals.sort_by_key(|root| {
                (
                    std::cmp::Reverse(is_ancestor(root)),
                    std::cmp::Reverse(root.len()),
                )
            });
            bases.extend(globals.into_iter().cloned());
        }
        for base in bases {
            let module = join(&base, &module_path);
            let mut found: Vec<u32> = Vec::new();
            if module_path.is_empty() {
                found.extend(self.file(&join(&module, "__init__.py")));
            } else {
                found.extend(
                    self.file(&format!("{module}.py"))
                        .or_else(|| self.file(&format!("{module}/__init__.py"))),
                );
            }
            for name in names {
                let submodule = join(&module, name);
                found.extend(
                    self.file(&format!("{submodule}.py"))
                        .or_else(|| self.file(&format!("{submodule}/__init__.py"))),
                );
            }
            if !found.is_empty() {
                found.sort_unstable();
                found.dedup();
                return found;
            }
        }
        Vec::new()
    }

    pub(in crate::import_map) fn resolve_doc(&self, from: &str, spec: &str) -> Option<u32> {
        let spec = spec.split(['#', '?']).next().unwrap_or(spec);
        let spec = spec.trim_end_matches('/');
        if spec.is_empty() {
            return None;
        }
        let relative = normalize(&join(dirname(from), spec));
        for candidate in [relative, normalize(spec.trim_start_matches('/'))]
            .into_iter()
            .flatten()
        {
            if let Some(found) = self.file(&candidate)
                && self.index.get(from) != Some(&found)
            {
                return Some(found);
            }
        }
        None
    }

    /// A data-path literal, as a file of the tree: next to the file that
    /// names it, or (when it has a directory part) from the repository root.
    /// A bare name is only looked up next to the file, so `package.json` in a
    /// string does not bind to the root manifest from everywhere.
    pub(in crate::import_map) fn resolve_data(&self, from: &str, literal: &str) -> Option<u32> {
        let literal = literal.trim();
        let beside = normalize(&join(dirname(from), literal));
        let from_root =
            (literal.contains('/') && !literal.starts_with("./") && !literal.starts_with("../"))
                .then(|| normalize(literal))
                .flatten();
        [beside, from_root]
            .into_iter()
            .flatten()
            .find_map(|candidate| self.file(&candidate))
    }
}
