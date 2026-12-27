//! Reading input and options.

use super::*;

pub(super) fn verification_terms(candidate: &CandidateTarget) -> Vec<String> {
    let mut terms = Vec::new();
    push_terms_from_text(&mut terms, &candidate.target);
    push_terms_from_text(&mut terms, &candidate.reason);
    for part in candidate.target.split("::").skip(1) {
        for cleaned in [
            part,
            part.strip_prefix("def ").unwrap_or(part),
            part.strip_prefix("class ").unwrap_or(part),
        ] {
            push_term(&mut terms, cleaned);
        }
        if let Some(name) = symbol_name_from_declaration(part) {
            push_term(&mut terms, &name);
        }
        if let Some(route) = part.strip_prefix("route:") {
            push_term(&mut terms, route);
        }
    }
    terms
}

pub(super) fn request_text(explore: &serde_json::Value) -> &str {
    explore
        .get("request")
        .and_then(|request| request.get("raw"))
        .and_then(|raw| raw.as_str())
        .unwrap_or("")
}

pub(super) fn request_terms(request: &str) -> Vec<String> {
    request
        .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'))
        .filter(|part| part.len() >= 3)
        .map(|part| part.to_ascii_lowercase())
        .collect()
}

fn push_terms_from_text(terms: &mut Vec<String>, text: &str) {
    for raw in text
        .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '/'))
        .filter(|part| part.len() >= 3)
    {
        push_term(terms, raw);
    }
}
