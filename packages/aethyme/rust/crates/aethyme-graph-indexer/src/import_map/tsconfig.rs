//! Loading `tsconfig.json` and what it extends.

use super::*;

/// Most `extends` entries read from one tsconfig.
pub(in crate::import_map) const MAX_EXTENDS_PER_FILE: usize = 8;

/// Longest `extends` chain followed.
const MAX_EXTENDS_DEPTH: usize = 5;

/// Most tsconfig loads in one build, memoised hits excluded.
const MAX_TSCONFIG_LOADS: usize = 5_000;

/// Loads tsconfigs once each, following `extends` without cycles.
pub(in crate::import_map) struct TsConfigLoader<'a> {
    pub(in crate::import_map) configs: &'a HashMap<String, Vec<u8>>,
    pub(in crate::import_map) memo: HashMap<String, Option<TsConfig>>,
    pub(in crate::import_map) active: Vec<String>,
    pub(in crate::import_map) loads: usize,
}

impl<'a> TsConfigLoader<'a> {
    pub(in crate::import_map) fn new(configs: &'a HashMap<String, Vec<u8>>) -> Self {
        Self {
            configs,
            memo: HashMap::new(),
            active: Vec::new(),
            loads: 0,
        }
    }

    pub(in crate::import_map) fn load(&mut self, path: &str) -> Option<TsConfig> {
        if let Some(done) = self.memo.get(path) {
            return done.clone();
        }
        // A config already being loaded is a cycle: skip it, do not memoise.
        if self.active.iter().any(|open| open == path)
            || self.active.len() > MAX_EXTENDS_DEPTH
            || self.loads >= MAX_TSCONFIG_LOADS
        {
            return None;
        }
        self.loads += 1;
        self.active.push(path.to_string());
        let loaded = self.parse(path);
        self.active.pop();
        self.memo.insert(path.to_string(), loaded.clone());
        loaded
    }

    pub(in crate::import_map) fn parse(&mut self, path: &str) -> Option<TsConfig> {
        let value = json_of(self.configs.get(path)?)?;
        let dir = dirname(path).to_string();
        let mut config = TsConfig {
            dir: dir.clone(),
            paths_base: dir.clone(),
            ..TsConfig::default()
        };
        let extended: Vec<String> = match value.get("extends") {
            Some(serde_json::Value::String(text)) => vec![text.clone()],
            Some(serde_json::Value::Array(items)) => items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .take(MAX_EXTENDS_PER_FILE)
                .collect(),
            _ => Vec::new(),
        };
        for parent in extended {
            if !parent.starts_with('.') {
                continue;
            }
            let Some(mut parent_path) = normalize(&join(&dir, &parent)) else {
                continue;
            };
            if !self.configs.contains_key(&parent_path) {
                parent_path.push_str(".json");
            }
            if let Some(parent_config) = self.load(&parent_path) {
                if parent_config.base_url.is_some() {
                    config.base_url = parent_config.base_url;
                }
                if !parent_config.paths.is_empty() {
                    config.paths = parent_config.paths;
                    config.paths_base = parent_config.paths_base;
                }
            }
        }
        let options = value.get("compilerOptions");
        if let Some(base_url) = options
            .and_then(|options| options.get("baseUrl"))
            .and_then(|base| base.as_str())
        {
            config.base_url = normalize(&join(&dir, base_url));
        }
        if let Some(paths) = options
            .and_then(|options| options.get("paths"))
            .and_then(|paths| paths.as_object())
        {
            config.paths = paths
                .iter()
                .map(|(pattern, targets)| {
                    let mut list = Vec::new();
                    collect_strings(targets, &mut list);
                    (pattern.clone(), list)
                })
                .collect();
            config.paths_base = config.base_url.clone().unwrap_or_else(|| dir.clone());
        }
        Some(config)
    }
}
