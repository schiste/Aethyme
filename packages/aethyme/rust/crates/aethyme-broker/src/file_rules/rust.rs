use super::FileMeasure;

/// `opted_in` is `[review.file_rules] rust`; K5 turns Rust on by itself.
pub(super) fn enabled(opted_in: bool) -> bool {
    opted_in || std::env::var("AETHYME_KNOWLEDGE_K5").as_deref() == Ok("1")
}

pub(super) fn supported(path: &str) -> bool {
    path.ends_with(".rs")
        && !path.ends_with("/tests.rs")
        && path != "tests.rs"
        && !path.ends_with("_test.rs")
        && !path.ends_with("_tests.rs")
        && !path.split('/').any(|p| p == "target")
}

pub(super) fn measure(source: &[u8]) -> FileMeasure {
    let _span = crate::phase_telemetry::span("file_rules_rust");
    match std::str::from_utf8(source) {
        Ok(source) => {
            let shape = aethyme_graph_indexer::rust_shape::measure(source);
            FileMeasure {
                functions: shape.functions,
                lines: shape.source_lines,
                partial: shape.partial,
            }
        }
        Err(_) => FileMeasure {
            functions: 0,
            lines: 0,
            partial: true,
        },
    }
}
#[cfg(test)]
mod tests;
