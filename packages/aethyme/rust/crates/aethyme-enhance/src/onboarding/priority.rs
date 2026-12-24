//! Sort priorities of commands and entrypoints.

use super::*;

pub(in crate::onboarding) fn kind_priority(kind: &str) -> i32 {
    match kind {
        "install" => 0,
        "dev" => 1,
        "fast_test" => 2,
        "full_test" => 3,
        "lint" => 4,
        "build" => 5,
        "primary-script" => 6,
        _ => 99,
    }
}

pub(in crate::onboarding) fn entrypoint_role_priority(role: &str) -> i32 {
    match role {
        "app" => 0,
        "cli" => 1,
        "worker" => 2,
        "test" => 3,
        _ => 99,
    }
}

pub(in crate::onboarding) fn confidence_rank(confidence: &str) -> i32 {
    match confidence {
        "high" => 3,
        "medium" => 2,
        "low" => 1,
        _ => 0,
    }
}

pub(in crate::onboarding) fn entrypoint_kind_priority(kind: &str) -> i32 {
    match kind {
        "file" => 0,
        "directory" => 1,
        "process" => 2,
        "service" => 3,
        "script" => 4,
        _ => 99,
    }
}
