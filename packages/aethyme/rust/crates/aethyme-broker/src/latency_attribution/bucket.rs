#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Bucket {
    BrokerService,
    ChildProcessWait,
    Git,
    NetworkProviderWait,
    RepositorySetup,
    RepositoryDependency,
    HookExecution,
    RepositoryTest,
    CiQueueWait,
    CiExecution,
    LockWait,
    CapacityWait,
}

impl Bucket {
    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::BrokerService => "broker_service",
            Self::ChildProcessWait => "child_process_wait",
            Self::Git => "git",
            Self::NetworkProviderWait => "network_provider_wait",
            Self::RepositorySetup => "repository_setup",
            Self::RepositoryDependency => "repository_dependency",
            Self::HookExecution => "hook_execution",
            Self::RepositoryTest => "repository_test",
            Self::CiQueueWait => "ci_queue_wait",
            Self::CiExecution => "ci_execution",
            Self::LockWait => "lock_wait",
            Self::CapacityWait => "capacity_wait",
        }
    }

    pub(super) const fn priority(self) -> u8 {
        match self {
            Self::LockWait | Self::CapacityWait => 100,
            Self::CiQueueWait | Self::CiExecution | Self::NetworkProviderWait => 90,
            Self::Git
            | Self::ChildProcessWait
            | Self::RepositoryDependency
            | Self::HookExecution
            | Self::RepositoryTest => 80,
            Self::RepositorySetup => 70,
            Self::BrokerService => 10,
        }
    }

    pub(crate) fn for_operation(name: &'static str) -> Self {
        match name {
            "lifecycle_lock_wait"
            | "lifecycle_lock_promoted_wait"
            | "process_spawn_lock_wait"
            | "repository_write_lock_wait"
            | "operation_outcome_record_wait"
            | "gate_owner_lock_wait"
            | "broker_db_busy_wait" => Self::LockWait,
            "install_slot_wait"
            | "shared_cache_wait_exhausted"
            | "shared_cache_waited_for_fill"
            | "gate_admission_wait_outside_slot"
            | "gate_verdict_wait"
            | "gate_slot_reacquire"
            | "main_graph_build_capacity_wait" => Self::CapacityWait,
            "subprocess_git" => Self::Git,
            "subprocess_other" | "review_on_push_child_wait" => Self::ChildProcessWait,
            "ci_queue_wait" | "remote_ci_queue_wait" => Self::CiQueueWait,
            "ci_execution" | "remote_ci_execution" => Self::CiExecution,
            _ if name.starts_with("hook_") || name.starts_with("agent_hook") => Self::HookExecution,
            _ if name.starts_with("git_worktree_")
                || name.starts_with("worktree_")
                || name.starts_with("checkout_")
                || name.starts_with("session_start_checkout")
                || name.starts_with("submit_batch_checkout") =>
            {
                Self::RepositorySetup
            }
            _ if name.starts_with("prepare_")
                || name.starts_with("preparation_")
                || name.contains("dependency") =>
            {
                Self::RepositoryDependency
            }
            _ if name.starts_with("test_")
                || name.contains("_test_")
                || name.contains("vitest") =>
            {
                Self::RepositoryTest
            }
            _ if name.starts_with("git_") => Self::Git,
            _ if name.contains("provider")
                || name.contains("_remote_")
                || matches!(name, "default_branch_fetch" | "push_pr_lookup") =>
            {
                Self::NetworkProviderWait
            }
            _ => Self::BrokerService,
        }
    }
}

/// Assign a bounded category to a child process from its executable and
/// known command verb. Arguments are inspected but never retained.
pub(crate) fn child_process_bucket(
    program: &str,
    git_subcommand: Option<&str>,
    args: &[String],
) -> Bucket {
    let executable = program.rsplit('/').next().unwrap_or(program);
    if executable == "git" {
        return match git_subcommand.unwrap_or("") {
            "clone" | "fetch" | "pull" | "push" | "ls_remote" => Bucket::NetworkProviderWait,
            "worktree" | "checkout" | "switch" => Bucket::RepositorySetup,
            _ => Bucket::Git,
        };
    }
    if executable == "gh" || executable == "glab" {
        // A provider CLI reports remote calls; `gh run watch` combines queue
        // and execution time, so do not infer those two sub-buckets.
        return Bucket::NetworkProviderWait;
    }

    let verb = args.first().map(String::as_str).unwrap_or("");
    match (executable, verb) {
        ("cargo", "test" | "nextest")
        | ("pnpm", "test")
        | ("npm", "test")
        | ("yarn", "test")
        | ("pytest", _)
        | ("vitest", _)
        | ("jest", _) => Bucket::RepositoryTest,
        ("cargo", "build" | "check" | "fetch" | "install")
        | ("pnpm", "install" | "fetch")
        | ("npm", "install" | "ci")
        | ("yarn", "install")
        | ("uv", "sync" | "pip")
        | ("pip", "install") => Bucket::RepositoryDependency,
        ("pre-commit", _) | ("lefthook", _) | ("husky", _) => Bucket::HookExecution,
        _ => Bucket::ChildProcessWait,
    }
}
