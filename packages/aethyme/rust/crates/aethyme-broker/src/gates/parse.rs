//! Parsing the gates configuration.

use super::*;

/// Parse and normalize gate configuration already read from an exact source
/// tree. This is shared by ordinary checkout loading and exact-ref evaluation.
pub fn parse_gates(text: &str) -> Result<Vec<Gate>, GateConfigError> {
    let value: toml::Value = text
        .parse()
        .map_err(|err: toml::de::Error| GateConfigError::Parse(err.to_string()))?;
    let entries = value
        .get("gate")
        .and_then(|gates| gates.as_array())
        .ok_or_else(|| GateConfigError::Parse("expected at least one [[gate]] table".into()))?;

    let mut gates = Vec::new();
    for entry in entries {
        let name = entry
            .get("name")
            .and_then(|v| v.as_str())
            .ok_or_else(|| GateConfigError::Parse("gate missing string field 'name'".into()))?
            .to_string();
        let kind = match entry.get("kind") {
            None => "command",
            Some(value) => value.as_str().ok_or_else(|| {
                GateConfigError::Parse(format!("gate {name:?} kind must be a string"))
            })?,
        };
        let content_gate_v1 = match kind {
            "command" => false,
            "content-gate-v1" => true,
            _ => {
                return Err(GateConfigError::Parse(format!(
                    "gate {name:?} has unsupported kind"
                )));
            }
        };
        let command = if content_gate_v1 {
            if entry.get("command").is_some() {
                return Err(GateConfigError::Parse(format!(
                    "gate {name:?}: native content gate must not specify command"
                )));
            }
            let manifest = entry
                .get("manifest")
                .and_then(toml::Value::as_str)
                .filter(|s| !s.is_empty() && !s.contains('\0'))
                .ok_or_else(|| {
                    GateConfigError::Parse(format!("gate {name:?} requires a manifest path"))
                })?;
            format!(
                "aethyme content-gate run '{}'",
                manifest.replace('\'', "'\\''")
            )
        } else {
            entry
                .get("command")
                .and_then(toml::Value::as_str)
                .ok_or_else(|| {
                    GateConfigError::Parse(format!("gate {name:?} missing string field 'command'"))
                })?
                .to_string()
        };
        let cost = entry.get("cost").and_then(|v| v.as_integer()).unwrap_or(0);
        let cache = match entry.get("cache") {
            Some(value) => value.as_bool().ok_or_else(|| {
                GateConfigError::Parse(format!("gate {name:?} cache must be boolean"))
            })?,
            None => !content_gate_v1,
        };
        if content_gate_v1 && cache {
            return Err(GateConfigError::Parse(format!(
                "gate {name:?}: content gate cannot use tree-only cache"
            )));
        }
        let timeout_seconds = match entry.get("timeout_seconds") {
            None => None,
            Some(value) => {
                let value = value
                    .as_integer()
                    .ok_or_else(|| GateConfigError::BadTimeout {
                        gate: name.clone(),
                        message: "must be a positive integer".into(),
                    })?;
                let value = u64::try_from(value).map_err(|_| GateConfigError::BadTimeout {
                    gate: name.clone(),
                    message: "must be a positive integer".into(),
                })?;
                if value == 0 {
                    return Err(GateConfigError::BadTimeout {
                        gate: name.clone(),
                        message: "must be greater than zero".into(),
                    });
                }
                Some(value)
            }
        };
        if content_gate_v1 && timeout_seconds.is_none() {
            return Err(GateConfigError::Parse(format!(
                "gate {name:?}: content gate requires timeout_seconds"
            )));
        }
        let explicit_only = match entry.get("explicit_only") {
            None => false,
            Some(value) => value.as_bool().ok_or_else(|| {
                GateConfigError::Parse(format!("gate {name:?}: explicit_only must be a boolean"))
            })?,
        };
        if content_gate_v1 && explicit_only {
            return Err(GateConfigError::Parse(format!(
                "gate {name:?}: content gate cannot be explicit-only"
            )));
        }
        let triggers: Vec<String> = entry
            .get("triggers")
            .and_then(|v| v.as_array())
            .map(|list| {
                list.iter()
                    .filter_map(|t| t.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        if content_gate_v1
            && entry
                .get("triggers")
                .is_some_and(|value| !value.as_array().is_some_and(Vec::is_empty))
        {
            return Err(GateConfigError::Parse(format!(
                "gate {name:?}: content gate must run for every change"
            )));
        }
        let resources: Vec<crate::HostResourceRequirement> = entry
            .get("resources")
            .cloned()
            .map(toml::Value::try_into)
            .transpose()
            .map_err(|error| GateConfigError::BadResources {
                gate: name.clone(),
                message: error.to_string(),
            })?
            .unwrap_or_default();
        let resource_ttl_seconds = entry
            .get("resource_ttl_seconds")
            .and_then(toml::Value::as_integer)
            .map(|value| {
                u64::try_from(value).map_err(|_| GateConfigError::BadResources {
                    gate: name.clone(),
                    message: "resource_ttl_seconds must be positive".into(),
                })
            })
            .transpose()?
            .unwrap_or(300);
        let resource_wait_seconds = entry
            .get("resource_wait_seconds")
            .and_then(toml::Value::as_integer)
            .map(|value| {
                u64::try_from(value).map_err(|_| GateConfigError::BadResources {
                    gate: name.clone(),
                    message: "resource_wait_seconds must be non-negative".into(),
                })
            })
            .transpose()?
            .unwrap_or(0);
        let max_load_per_cpu = crate::gate_admission::parse_max_load_per_cpu(entry, &name)?;
        let managed_cache: Option<ManagedGateCache> = entry
            .get("managed_cache")
            .cloned()
            .map(toml::Value::try_into)
            .transpose()
            .map_err(|error| GateConfigError::BadResources {
                gate: name.clone(),
                message: format!("invalid managed_cache: {error}"),
            })?;
        if content_gate_v1 && managed_cache.is_some() {
            return Err(GateConfigError::Parse(format!(
                "gate {name:?}: content gate cannot use a managed cache"
            )));
        }
        if let Some(cache) = &managed_cache {
            validate_managed_cache(cache).map_err(|message| GateConfigError::BadResources {
                gate: name.clone(),
                message,
            })?;
            if resources
                .iter()
                .any(|resource| resource.key == "managed_cache")
            {
                return Err(GateConfigError::BadResources {
                    gate: name.clone(),
                    message: "resource key 'managed_cache' is reserved by managed_cache".into(),
                });
            }
        }
        crate::validate_host_resource_requirements(&resources, resource_ttl_seconds).map_err(
            |error| GateConfigError::BadResources {
                gate: name.clone(),
                message: error.to_string(),
            },
        )?;
        let definition_hash = gate_definition_hash(
            &name,
            &command,
            cost,
            &triggers,
            cache,
            timeout_seconds,
            &resources,
            resource_ttl_seconds,
            resource_wait_seconds,
            max_load_per_cpu,
            managed_cache.as_ref(),
        );

        let matcher = if triggers.is_empty() {
            None
        } else {
            let mut builder = GlobSetBuilder::new();
            for glob in &triggers {
                builder.add(Glob::new(glob).map_err(|err| GateConfigError::BadGlob {
                    gate: name.clone(),
                    glob: glob.clone(),
                    message: err.to_string(),
                })?);
            }
            Some(builder.build().map_err(|err| GateConfigError::BadGlob {
                gate: name.clone(),
                glob: "<set>".into(),
                message: err.to_string(),
            })?)
        };
        gates.push(Gate {
            name,
            command,
            content_gate_v1,
            explicit_only,
            cost,
            triggers,
            cache,
            timeout_seconds,
            resources,
            resource_ttl_seconds,
            resource_wait_seconds,
            max_load_per_cpu,
            managed_cache,
            definition_hash,
            matcher,
        });
    }
    gates.sort_by(|a, b| a.cost.cmp(&b.cost).then(a.name.cmp(&b.name)));
    Ok(gates)
}
