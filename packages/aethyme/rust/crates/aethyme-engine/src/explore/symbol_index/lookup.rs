//! Refreshing the last-use time of a cache file.

use super::*;

impl SymbolIndex {
    pub fn open(root: &Path, location: Option<PathBuf>) -> Self {
        let context = IndexerContext::new("explore", root, env!("CARGO_PKG_VERSION")).ok();
        let loaded = location.as_deref().map(load).unwrap_or_default();
        SymbolIndex {
            location,
            context,
            loaded,
            updates: Mutex::new(HashMap::new()),
            hits: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    /// Definitions for one file, from the cache when stamp and text match,
    /// otherwise parsed now and queued for persistence.
    pub fn definitions(&self, path: &str, stamp: Stamp, content: &str) -> Vec<Definition> {
        if !supports(path) {
            return Vec::new();
        }
        let content_hash: [u8; 32] = Sha256::digest(content.as_bytes()).into();
        if let Some(cached) = self.loaded.get(path)
            && cached.mtime_ns == stamp.mtime_ns
            && cached.size == stamp.size
            && cached.content_hash == content_hash
        {
            self.hits.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return cached.definitions.clone();
        }
        let mut definitions = match parser_language(path) {
            Some(language) if stamp.size <= MAX_PARSE_BYTES => self.parse(language, path, content),
            _ => Vec::new(),
        };
        for keyword in keyword_definitions(content) {
            if !definitions.iter().any(|parsed| {
                parsed.name == keyword.name
                    && parsed.start_line <= keyword.start_line
                    && keyword.start_line <= parsed.end_line
            }) {
                definitions.push(keyword);
            }
        }
        definitions.sort_by(|a, b| {
            a.start_line
                .cmp(&b.start_line)
                .then_with(|| a.name.cmp(&b.name))
        });
        if let Ok(mut updates) = self.updates.lock() {
            updates.insert(
                path.to_string(),
                CachedFile {
                    content_hash,
                    mtime_ns: stamp.mtime_ns,
                    size: stamp.size,
                    definitions: definitions.clone(),
                },
            );
        }
        definitions
    }

    fn parse(&self, language: &str, path: &str, content: &str) -> Vec<Definition> {
        let (Some(context), Some(indexer)) = (&self.context, registry().get(language)) else {
            return Vec::new();
        };
        let Ok(file) = File::new(
            context.repo_name(),
            path,
            language,
            content.len() as u64,
            "unhashed",
        ) else {
            return Vec::new();
        };
        let indexed = IndexedFile {
            source_path: path.into(),
            top_node: Node::File(file),
            language: language.into(),
        };
        // A parser bug on one odd file must not take Explore down with it.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            indexer.index_file(context, &indexed, content)
        }));
        let Ok(Ok(result)) = result else {
            return Vec::new();
        };
        let mut definitions = result
            .additional_nodes
            .iter()
            .filter_map(definition_of)
            .collect::<Vec<_>>();
        definitions.sort_by(|a, b| {
            a.start_line
                .cmp(&b.start_line)
                .then_with(|| a.name.cmp(&b.name))
        });
        definitions.dedup();
        definitions
    }

    /// Persist new entries. `seen` (when the scan was complete) prunes entries
    /// for files that no longer exist. Best effort: a read-only or missing
    /// cache directory only costs the next call a re-parse.
    pub fn finish(self, seen: Option<&std::collections::HashSet<String>>) -> IndexStats {
        let updates = self.updates.into_inner().unwrap_or_default();
        let hits = self.hits.into_inner();
        let mut files = self.loaded;
        let before = files.len();
        if let Some(seen) = seen {
            files.retain(|path, _| seen.contains(path));
        }
        let pruned = files.len() != before;
        let parsed = updates.len();
        files.extend(updates);
        let mut stats = IndexStats {
            cached_files: files.len(),
            hits,
            parsed,
            persisted: false,
        };
        if let Some(location) = self.location {
            if parsed > 0 || pruned {
                stats.persisted = store(&location, files).is_ok();
            } else if hits > 0 {
                refresh_use(&location);
            }
        }
        stats
    }
}
