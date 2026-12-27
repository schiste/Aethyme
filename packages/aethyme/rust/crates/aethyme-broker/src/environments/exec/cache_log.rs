//! Cache-GC logs as hook logs.

use super::HookLog;

impl HookLog for crate::resources::cache_gc_fs::CachePruneLog {
    fn append(&mut self, text: &str) -> std::io::Result<()> {
        crate::resources::cache_gc_fs::CachePruneLog::append(self, text)
    }

    fn tail(&mut self, lines: usize) -> std::io::Result<Vec<String>> {
        crate::resources::cache_gc_fs::CachePruneLog::tail(self, lines)
    }
}
