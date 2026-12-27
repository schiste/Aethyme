//! Line references in results.

use super::*;

impl SourceFallback {
    pub fn observability(&self) -> serde_json::Value {
        serde_json::json!({
            "mode": "bounded_content_search",
            "listing": self.listing,
            "listed_files": self.listed_files,
            "scanned_files": self.scanned_files,
            "skipped_files": self.skipped_files,
            "max_bytes_per_file": MAX_FILE_BYTES,
            "budget_ms": self.budget_ms,
            "elapsed_ms": self.elapsed_ms,
            "complete": self.complete,
            "reason": self.incomplete_reason,
            "max_hits": self.max_hits,
            "terms": self.terms,
            "scoring": {
                "model": "bm25f",
                "k1": bm25f::K1,
                "fields": ["name", "dir", "symbol", "code", "comment"],
                "weights": bm25f::FIELDS.map(|field| field.weight),
                "b": bm25f::FIELDS.map(|field| field.b),
                "proximity_weight": PROXIMITY_WEIGHT,
                "proximity_window_lines": WINDOW_LINES,
            },
            "answer_safety": {
                "safe": self.answer_safety.safe,
                "rule": self.answer_safety.rule,
            },
            "symbol_index": {
                "cached_files": self.symbol_index.cached_files,
                "cache_hits": self.symbol_index.hits,
                "parsed_files": self.symbol_index.parsed,
                "persisted": self.symbol_index.persisted,
            },
        })
    }
}
