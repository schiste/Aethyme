//! Owner scopes and worker identity.

use super::*;

pub(super) fn gate_owner_scope(owner_paths: &[String]) -> Vec<String> {
    if owner_paths.is_empty() {
        return vec!["all".into()];
    }
    let mut scope = owner_paths.to_vec();
    scope.sort();
    scope.dedup();
    scope
}

pub(super) fn lock_segment(value: &str) -> String {
    let mut segment = String::new();
    let mut last_was_dash = false;
    for ch in value.chars() {
        let next = if ch.is_ascii_alphanumeric() {
            Some(ch.to_ascii_lowercase())
        } else if !last_was_dash {
            Some('-')
        } else {
            None
        };
        if let Some(ch) = next {
            segment.push(ch);
            last_was_dash = ch == '-';
        }
        if segment.len() >= 48 {
            break;
        }
    }
    let trimmed = segment.trim_matches('-');
    if trimmed.is_empty() {
        "scope".into()
    } else {
        trimmed.into()
    }
}

pub(super) fn stable_hash(gate_name: &str, scope: &str) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in gate_name
        .as_bytes()
        .iter()
        .copied()
        .chain([0])
        .chain(scope.as_bytes().iter().copied())
    {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

pub(super) fn gate_worker_id(session_id: Option<i64>, gate_name: &str) -> String {
    let owner = match session_id {
        Some(session_id) => format!("s{session_id}"),
        None => format!("p{}", std::process::id()),
    };
    format!("{}-{}", owner, lock_segment(gate_name))
}
