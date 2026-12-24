//! The host's install limit.

use super::*;

/// The host facts a default limit was derived from.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct HostFacts {
    pub(crate) cpus: usize,
    pub(crate) memory_bytes: Option<u64>,
}

impl HostFacts {
    pub(crate) fn observe() -> Self {
        Self {
            cpus: std::thread::available_parallelism().map_or(1, usize::from),
            memory_bytes: crate::environments::metrics::host_memory_bytes(),
        }
    }
}

/// A persisted default limit and the facts it came from.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct PersistedDefault {
    pub(crate) limit: u32,
    pub(crate) facts: HostFacts,
}

/// The limit one request uses, and what to persist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LimitChoice {
    pub(crate) limit: u32,
    pub(crate) source: InstallCapSource,
    pub(crate) warning: Option<String>,
    pub(crate) persist: Option<PersistedDefault>,
}

/// Choose the limit for one request. Active holders' limit always wins (a
/// differing configured value applies once they finish, and says so); with
/// none active a configured value wins; otherwise the persisted default is
/// reused unless the host facts changed and are fully known now.
pub(crate) fn choose_limit(
    configured: Option<u32>,
    active: Option<u32>,
    persisted: Option<PersistedDefault>,
    facts: HostFacts,
) -> LimitChoice {
    if let Some(active) = active {
        let warning = configured.filter(|configured| *configured != active).map(|configured| {
            format!(
                "[installs] max_concurrent = {configured} applies once the installs holding the pool under limit {active} finish; this preparation uses {active}"
            )
        });
        return LimitChoice {
            limit: active,
            source: InstallCapSource::ActivePool,
            warning,
            persist: None,
        };
    }
    if let Some(configured) = configured {
        return LimitChoice {
            limit: configured,
            source: InstallCapSource::Configured,
            warning: None,
            persist: None,
        };
    }
    let reuse = persisted.filter(|persisted| {
        // A sandboxed caller may see no memory size or fewer CPUs: never let
        // partial facts replace a default derived from complete ones.
        persisted.facts == facts || facts.memory_bytes.is_none()
    });
    match reuse {
        Some(persisted) => LimitChoice {
            limit: persisted.limit,
            source: InstallCapSource::Default,
            warning: None,
            persist: None,
        },
        None => {
            let limit = default_install_limit(facts.cpus, facts.memory_bytes);
            LimitChoice {
                limit,
                source: InstallCapSource::Default,
                warning: None,
                persist: Some(PersistedDefault { limit, facts }),
            }
        }
    }
}
