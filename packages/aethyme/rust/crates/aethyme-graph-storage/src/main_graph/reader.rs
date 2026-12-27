//! Readers: resolve `CURRENT`, load its map, record the use.

use std::fs;
use std::path::Path;
use std::time::SystemTime;

use super::generations::generation_schema;
use super::meta::io_error;
use super::{
    CURRENT_FILE, ImportMap, LAST_USED_FILE, LAST_USED_REFRESH, MAIN_GRAPH_SCHEMA_VERSION,
    MAP_FILE, MAX_MAP_BYTES, META_FILE, MainGraph, MainGraphError, MainGraphMeta,
};

impl MainGraph {
    /// The generation `CURRENT` names, or `None` when there is none, `CURRENT`
    /// is malformed, or the generation was written under another schema. A
    /// reader that loses the race with a swap retries `CURRENT` once.
    pub fn resolve_root(root: &Path) -> Result<Option<MainGraph>, MainGraphError> {
        for attempt in 0..2 {
            let current = match fs::read_to_string(root.join(CURRENT_FILE)) {
                Ok(text) => text,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(source) => return Err(io_error(&root.join(CURRENT_FILE))(source)),
            };
            let name = current.trim();
            if generation_schema(name) != Some(MAIN_GRAPH_SCHEMA_VERSION.to_string().as_str()) {
                return Ok(None);
            }
            let dir = root.join(name);
            match fs::read(dir.join(META_FILE)) {
                Ok(bytes) => {
                    let meta: MainGraphMeta = match serde_json::from_slice(&bytes) {
                        Ok(meta) => meta,
                        Err(_) => return Ok(None),
                    };
                    if meta.schema != MAIN_GRAPH_SCHEMA_VERSION {
                        return Ok(None);
                    }
                    return Ok(Some(MainGraph { dir, meta }));
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound && attempt == 0 => {
                    continue;
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(source) => return Err(io_error(&dir.join(META_FILE))(source)),
            }
        }
        Ok(None)
    }

    /// Read and decode this generation's map.
    pub fn import_map(&self) -> Result<ImportMap, MainGraphError> {
        let path = self.dir.join(MAP_FILE);
        let length = fs::metadata(&path).map_err(io_error(&path))?.len();
        if length > MAX_MAP_BYTES {
            return Err(MainGraphError::Format(format!(
                "import map is {length} bytes, above the {MAX_MAP_BYTES} limit"
            )));
        }
        ImportMap::decode(&fs::read(&path).map_err(io_error(&path))?)
    }

    /// Resolve `root` and read its map, retrying when a swap removed the
    /// generation between the two steps (a reader that lost that race sees the
    /// new `CURRENT` on the next attempt).
    pub fn load_current(root: &Path) -> Result<Option<(MainGraph, ImportMap)>, MainGraphError> {
        let mut last = None;
        for _ in 0..3 {
            let Some(graph) = MainGraph::resolve_root(root)? else {
                return Ok(None);
            };
            match graph.import_map() {
                Ok(map) => return Ok(Some((graph, map))),
                Err(MainGraphError::Io { source, .. })
                    if source.kind() == std::io::ErrorKind::NotFound =>
                {
                    last = Some(MainGraphError::Io {
                        path: graph.dir.clone(),
                        source,
                    });
                }
                Err(other) => return Err(other),
            }
        }
        match last {
            Some(error) => Err(error),
            None => Ok(None),
        }
    }

    /// Record that a reader used `root`, at most once a minute.
    pub fn touch_last_used(root: &Path) {
        let path = root.join(LAST_USED_FILE);
        let fresh = fs::metadata(&path)
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| SystemTime::now().duration_since(modified).ok())
            .is_some_and(|age| age < LAST_USED_REFRESH);
        if fresh {
            return;
        }
        // A reader on a read-only cache has nothing to record; the expiry
        // then falls back to CURRENT's mtime.
        if let Ok(file) = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&path)
        {
            file.set_modified(SystemTime::now()).ok();
        }
    }
}
