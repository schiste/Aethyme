//! Names of routes, callables, headers and workers.

use super::*;

pub(in crate::surface_flow) fn js_route_call(line: &str) -> Option<(String, String)> {
    let lower = line.to_ascii_lowercase();
    for method in ["get", "post", "put", "patch", "delete", "all", "use"] {
        let app = format!(".{method}(");
        if lower.contains(&app) {
            let route = first_quoted_value(line)?;
            if route.starts_with('/') {
                return Some((method.to_ascii_uppercase(), route));
            }
        }
    }
    None
}

pub(in crate::surface_flow) fn callable_name(line: &str) -> Option<String> {
    line.split(['(', ',', ')'])
        .find(|part| {
            let trimmed = part.trim();
            !trimmed.is_empty()
                && trimmed
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '.')
        })
        .map(|part| compact_name(part.trim()))
}

pub(in crate::surface_flow) fn header_mutation_name(line: &str) -> &str {
    if line.to_ascii_lowercase().contains("authorization") {
        "header:authorization"
    } else if line.to_ascii_lowercase().contains("cookie") {
        "header:cookie"
    } else {
        "header:mutation"
    }
}

pub(in crate::surface_flow) fn worker_name_for_path(path: &str) -> &str {
    if path.contains("functions/_middleware.") {
        "functions/_middleware"
    } else {
        "fetch"
    }
}
