//! Names of blocker kinds and references.

use super::*;

impl BlockerKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Operation => "operation",
            Self::HostOperation => "host_operation",
            Self::ResourceLease => "resource_lease",
            Self::PathLease => "path_lease",
            Self::GateCache => "gate_cache",
            Self::Pidfile => "pidfile",
            Self::ActionRequired => "action_required",
        }
    }
}

impl BlockerRef {
    pub fn parse(id: &str) -> Result<Self, String> {
        let (prefix, rest) = id.split_once(':').ok_or_else(|| {
            format!("blocker id {id:?} must be <kind>:<key>; run `aethyme broker unblock`")
        })?;
        let positive = |value: &str| {
            value
                .parse::<i64>()
                .ok()
                .filter(|value| *value > 0)
                .ok_or_else(|| {
                    format!("blocker id {id:?} needs a positive integer after {prefix}:")
                })
        };
        match prefix {
            "op" => positive(rest).map(Self::Operation),
            "hostop" => {
                if rest.len() == 32 && rest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                    Ok(Self::HostOperation(rest.to_ascii_lowercase()))
                } else {
                    Err(format!(
                        "blocker id {id:?}: a host operation id is 32 hexadecimal characters"
                    ))
                }
            }
            "resource" if !rest.is_empty() => Ok(Self::ResourceLease(rest.into())),
            "lease" => positive(rest).map(Self::PathLease),
            "gatecache" => {
                let (gate, tree) = rest
                    .rsplit_once('@')
                    .filter(|(gate, tree)| !gate.is_empty() && !tree.is_empty())
                    .ok_or_else(|| format!("blocker id {id:?} must be gatecache:<gate>@<tree>"))?;
                Ok(Self::GateCache {
                    gate: gate.into(),
                    tree: tree.into(),
                })
            }
            "pidfile" => {
                let (session, gate) = rest
                    .split_once('-')
                    .filter(|(_, gate)| !gate.is_empty())
                    .ok_or_else(|| format!("blocker id {id:?} must be pidfile:<session>-<gate>"))?;
                Ok(Self::Pidfile {
                    session_id: positive(session)?,
                    gate: gate.into(),
                })
            }
            "action" => positive(rest).map(Self::ActionRequired),
            _ => Err(format!(
                "unknown blocker kind {prefix:?}; expected op, hostop, resource, lease, gatecache, pidfile, or action"
            )),
        }
    }

    pub fn kind(&self) -> BlockerKind {
        match self {
            Self::Operation(_) => BlockerKind::Operation,
            Self::HostOperation(_) => BlockerKind::HostOperation,
            Self::ResourceLease(_) => BlockerKind::ResourceLease,
            Self::PathLease(_) => BlockerKind::PathLease,
            Self::GateCache { .. } => BlockerKind::GateCache,
            Self::Pidfile { .. } => BlockerKind::Pidfile,
            Self::ActionRequired(_) => BlockerKind::ActionRequired,
        }
    }
}
