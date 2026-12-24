//! References in Python.

use super::*;

mod collectors;

pub(in crate::import_map) use collectors::PyCollector;
pub(in crate::import_map) use collectors::PyStrings;

pub(in crate::import_map) fn extract_python(text: &str) -> Vec<RawRef> {
    let imports = text.contains("import ");
    let data = mentions_data_extension(text);
    if !(imports || data) {
        return Vec::new();
    }
    let Ok(parsed) = parse_module(text) else {
        return Vec::new();
    };
    let mut collector = PyCollector {
        function_depth: 0,
        refs: Vec::new(),
    };
    if imports {
        StatementVisitor::visit_body(&mut collector, &parsed.syntax().body);
    }
    if data {
        let mut strings = PyStrings { refs: Vec::new() };
        ExprVisitor::visit_body(&mut strings, &parsed.syntax().body);
        for reference in strings.refs {
            push_ref(
                &mut collector.refs,
                EdgeKind::DataRef,
                &reference.spec,
                Vec::new(),
            );
        }
    }
    collector.refs
}
