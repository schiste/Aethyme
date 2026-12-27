//! How relevant an entrypoint is to the repository's identity.

use super::*;

fn normalized_identity(value: &str) -> String {
    value
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

pub(in crate::onboarding) fn entrypoint_relevance(
    entrypoint: &Value,
    repo_name: &str,
) -> &'static str {
    let Some(executable_name) = entrypoint.get("executable_name").and_then(Value::as_str) else {
        return "supporting";
    };
    let executable = normalized_identity(executable_name);
    let repository = normalized_identity(repo_name);
    if !repository.is_empty() && executable == repository {
        "primary"
    } else if !repository.is_empty() && executable.starts_with(&repository) {
        "product"
    } else {
        "supporting"
    }
}

pub(in crate::onboarding) fn entrypoint_relevance_priority(relevance: &str) -> i32 {
    match relevance {
        "primary" => 0,
        "product" => 1,
        "supporting" => 2,
        _ => 3,
    }
}
