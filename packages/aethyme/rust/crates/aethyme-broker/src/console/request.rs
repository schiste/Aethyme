//! The resource request of a console.

use super::*;

/// What a console would reserve, or `None` under `unmanaged`.
///
/// `None` is the honest answer rather than an empty request: a request with no
/// requirements still creates a lease, and a lease that reserves nothing would
/// appear in the inventory as a console under coordination when the repository
/// has explicitly opted out of it.
pub fn console_request(
    config: &ConsoleConfig,
    repository: &str,
    worktree_root: &Path,
    run_id: &str,
    holder_pid: Option<u32>,
) -> Option<HostResourceRequest> {
    console_request_with_options(config, repository, worktree_root, run_id, holder_pid, false)
}

/// What a console would reserve with an explicit parallel-process escape
/// hatch. The hatch is intentionally narrow: it bypasses only the singular
/// repository key and allocates from the configured port range, so every
/// parallel process remains visible in the same registry and has a distinct
/// URL.
pub fn console_request_with_options(
    config: &ConsoleConfig,
    repository: &str,
    worktree_root: &Path,
    run_id: &str,
    holder_pid: Option<u32>,
    allow_parallel: bool,
) -> Option<HostResourceRequest> {
    let fingerprint = worktree_fingerprint(worktree_root);
    let (start, end) = if allow_parallel && config.mode == ConsoleMode::Singular {
        (config.port_start, config.port_end)
    } else {
        config.effective_port_range()
    };
    let resources = match config.mode {
        ConsoleMode::Unmanaged => return None,
        // The exclusive key is what makes a second launch fail instead of
        // succeeding onto another port. The port is pinned beside it so the
        // canonical URL never moves.
        ConsoleMode::Singular if allow_parallel => vec![HostResourceRequirement {
            key: CONSOLE_PORT_KEY.into(),
            resource: HostResourceKind::TcpPort { start, end },
        }],
        ConsoleMode::Singular => vec![
            HostResourceRequirement {
                key: CONSOLE_EXCLUSIVE_KEY.into(),
                resource: HostResourceKind::ExclusiveKey {
                    name: format!("console:{repository}"),
                },
            },
            HostResourceRequirement {
                key: CONSOLE_PORT_KEY.into(),
                resource: HostResourceKind::TcpPort { start, end },
            },
        ],
        // A port so the consoles do not collide, a namespace so their backing
        // state does not, and a pool slot so an abandoned fleet cannot exhaust
        // the machine. The heavy shared services stay singular under their own
        // long-lived lease; each console namespaces inside them.
        ConsoleMode::PerWorktree => vec![
            HostResourceRequirement {
                key: CONSOLE_PORT_KEY.into(),
                resource: HostResourceKind::TcpPort { start, end },
            },
            HostResourceRequirement {
                key: CONSOLE_NAMESPACE_KEY.into(),
                resource: HostResourceKind::Namespace {
                    prefix: format!("console-{}", short_fingerprint(&fingerprint)),
                },
            },
            HostResourceRequirement {
                key: CONSOLE_SLOT_KEY.into(),
                resource: HostResourceKind::Capacity {
                    pool: format!("console:{repository}"),
                    units: 1,
                    limit: config.pool_limit,
                    pressure: None,
                },
            },
        ],
    };
    Some(HostResourceRequest {
        schema_version: HOST_RESOURCE_REQUEST_SCHEMA_VERSION,
        request_id: format!("console-{}-{run_id}", short_fingerprint(&fingerprint)),
        repository: repository.to_string(),
        worktree_fingerprint: fingerprint,
        run_id: run_id.to_string(),
        ttl_seconds: config.ttl_seconds,
        holder_pid,
        resources,
    })
}

pub fn console_identity(
    config: &ConsoleConfig,
    repository: &str,
    main_root: &Path,
    worktree_root: &Path,
) -> ConsoleIdentity {
    // Compare resolved paths: a symlinked or `/private`-prefixed spelling of
    // the primary checkout is still the primary checkout, and reporting it as
    // an agent worktree would train the operator to ignore the warning.
    let resolve = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    ConsoleIdentity {
        repository: repository.to_string(),
        mode: config.mode,
        worktree_fingerprint: worktree_fingerprint(worktree_root),
        canonical: resolve(main_root) == resolve(worktree_root),
        branch: None,
        commit: None,
        dirty: None,
        integration_branch: None,
        integration_head: None,
        integration_relation: None,
        ahead_commits: None,
        behind_commits: None,
    }
}
