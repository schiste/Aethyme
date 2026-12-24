//! Blast radius and activation.

use super::*;

pub fn search_hits(hits: &[SearchHit]) -> String {
    format!(
        "[{}]",
        hits.iter()
            .map(|hit| {
                format!(
                    "{{\"id\":{},\"name\":{},\"kind\":{},\"file\":{},\"line\":{},\"score\":{},\"reason\":{}}}",
                    string(&hit.id),
                    string(&hit.name),
                    string(&hit.kind),
                    string(&hit.file),
                    hit.line,
                    hit.score,
                    string(&hit.reason)
                )
            })
            .collect::<Vec<_>>()
            .join(",")
    )
}

pub fn search_hits_by_query(results: &[(String, Vec<SearchHit>)]) -> String {
    format!(
        "{{{}}}",
        results
            .iter()
            .map(|(query, hits)| format!("{}:{}", string(query), search_hits(hits)))
            .collect::<Vec<_>>()
            .join(",")
    )
}
