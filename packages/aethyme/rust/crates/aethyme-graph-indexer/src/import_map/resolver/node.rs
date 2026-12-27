//! Resolving TypeScript and package specifiers.

use super::*;

impl<'a> Resolver<'a> {
    pub(in crate::import_map) fn resolve_ts(&self, from: &str, spec: &str) -> Option<u32> {
        let spec = spec.split(['?', '#']).next().unwrap_or(spec);
        if spec.starts_with("./") || spec.starts_with("../") || spec == "." || spec == ".." {
            let base = normalize(&join(dirname(from), spec))?;
            return self.probe(&base);
        }
        if spec.starts_with('/') || spec.starts_with("node:") {
            return None;
        }
        if let Some(chain) = self.ts_chain.get(dirname(from)) {
            for position in chain {
                let config = &self.ts_configs[*position];
                if let Some(found) = self.resolve_alias(config, spec) {
                    return Some(found);
                }
            }
        }
        self.resolve_package(spec)
    }

    fn resolve_alias(&self, config: &TsConfig, spec: &str) -> Option<u32> {
        let mut matches: Vec<(usize, &Vec<String>, String)> = Vec::new();
        for (pattern, targets) in &config.paths {
            match pattern.split_once('*') {
                Some((prefix, suffix)) => {
                    if spec.len() >= prefix.len() + suffix.len()
                        && spec.starts_with(prefix)
                        && spec.ends_with(suffix)
                    {
                        let captured = &spec[prefix.len()..spec.len() - suffix.len()];
                        matches.push((prefix.len(), targets, captured.to_string()));
                    }
                }
                None if pattern == spec => matches.push((usize::MAX, targets, String::new())),
                None => {}
            }
        }
        matches.sort_by_key(|entry| std::cmp::Reverse(entry.0));
        for (_, targets, captured) in matches {
            for target in targets {
                let replaced = target.replacen('*', &captured, 1);
                if let Some(path) = normalize(&join(&config.paths_base, &replaced))
                    && let Some(found) = self.probe(&path)
                {
                    return Some(found);
                }
            }
        }
        if let Some(base_url) = &config.base_url
            && let Some(path) = normalize(&join(base_url, spec))
        {
            return self.probe(&path);
        }
        None
    }

    fn resolve_package(&self, spec: &str) -> Option<u32> {
        if self.packages.is_empty() || spec.len() > MAX_SPEC_BYTES {
            return None;
        }
        // A package name is the first segment, or the first two for `@scope/name`.
        let name_segments = if spec.starts_with('@') { 2 } else { 1 };
        let mut boundary = None;
        let mut seen = 0;
        for (index, byte) in spec.bytes().enumerate() {
            if byte == b'/' {
                seen += 1;
                if seen == name_segments {
                    boundary = Some(index);
                    break;
                }
            }
        }
        let (name, subpath) = match boundary {
            Some(index) => (&spec[..index], &spec[index + 1..]),
            // No further slash: the whole specifier is the name, which for a
            // scoped one needs its single `/`.
            None if name_segments == 1 || seen == 1 => (spec, ""),
            None => return None,
        };
        let package = self.packages.get(name)?;
        self.resolve_in_package(package, subpath)
    }

    fn resolve_in_package(&self, package: &Package, subpath: &str) -> Option<u32> {
        let key = if subpath.is_empty() {
            ".".to_string()
        } else {
            format!("./{subpath}")
        };
        for (pattern, targets) in &package.exports {
            let captured = match pattern.split_once('*') {
                Some((prefix, suffix)) => {
                    if key.len() >= prefix.len() + suffix.len()
                        && key.starts_with(prefix)
                        && key.ends_with(suffix)
                    {
                        Some(key[prefix.len()..key.len() - suffix.len()].to_string())
                    } else {
                        None
                    }
                }
                None if *pattern == key => Some(String::new()),
                None => None,
            };
            if let Some(captured) = captured {
                for target in targets {
                    let target = target.replacen('*', &captured, 1);
                    if let Some(found) = self.probe_entry(&join(&package.dir, &target)) {
                        return Some(found);
                    }
                }
            }
        }
        if subpath.is_empty() {
            for entry in &package.root_entries {
                if let Some(found) = self.probe_entry(&join(&package.dir, entry)) {
                    return Some(found);
                }
            }
            return self
                .probe(&join(&package.dir, "src/index"))
                .or_else(|| self.probe(&join(&package.dir, "index")));
        }
        self.probe(&join(&package.dir, subpath))
            .or_else(|| self.probe(&join(&join(&package.dir, "src"), subpath)))
    }
}
