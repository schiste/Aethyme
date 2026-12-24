//! The policy stamp on a generated agents document.

use super::*;

mod read;

pub use read::generated_policy_receipt;
pub use read::is_unedited_generated_policy;

pub fn policy_sha256(content: &str) -> String {
    format!("{:x}", Sha256::digest(content.as_bytes()))
}

pub(in crate::agents) fn normalized_policy_body(content: &str) -> String {
    format!("{}\n", content.trim_end())
}

pub fn stamp_generated_policy(content: &str, generator_version: &str) -> String {
    let body = normalized_policy_body(content);
    let (first_line, remainder) = body.split_once('\n').unwrap_or((&body, ""));
    format!(
        "{first_line}\n{GENERATED_POLICY_PREFIX} version={generator_version}; policy-sha256={}{GENERATED_POLICY_SUFFIX}\n{remainder}",
        policy_sha256(&body),
    )
}
