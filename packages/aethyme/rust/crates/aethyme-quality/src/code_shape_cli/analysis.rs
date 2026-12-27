//! Argument and configuration handling, and the analysis itself.

use super::{behavior, excluded, supported};
use crate::code_shape::{self, Level, Metrics, Policy, Violation};
use crate::snapshot::TrackedSnapshot;
use crate::{code_shape_graph, code_shape_scan};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Config {
    policy: Policy,
    /// Exact dependency names known to refer to packages outside the repository.
    external_imports: Vec<String>,
    /// Import-prefix to repository-relative directory mappings.
    aliases: BTreeMap<String, String>,
    /// Additional paths or directory prefixes excluded from behavior findings.
    exclude: Vec<String>,
}

#[derive(Serialize)]
pub(super) struct Finding {
    pub(super) file: String,
    #[serde(flatten)]
    pub(super) violation: Violation,
}

#[derive(Serialize)]
pub(super) struct Report {
    pub(super) schema_version: u32,
    pub(super) kind: &'static str,
    pub(super) level: Level,
    pub(super) complete: bool,
    pub(super) files_analyzed: usize,
    pub(super) behavior_files: usize,
    pub(super) policy: Policy,
    pub(super) incomplete: Vec<String>,
    pub(super) findings: Vec<Finding>,
}

pub(super) fn execute(args: &[String]) -> Result<(Report, bool), String> {
    let mut repo = std::env::current_dir().map_err(|e| e.to_string())?;
    let mut config_path = None::<PathBuf>;
    let mut level = None;
    let mut json = false;
    let mut i = 0;
    while i < args.len() {
        let value = || {
            args.get(i + 1)
                .ok_or_else(|| format!("{} requires a value", args[i]))
        };
        match args[i].as_str() {
            "--repo" => {
                repo = PathBuf::from(value()?);
                i += 2;
            }
            "--config" => {
                config_path = Some(PathBuf::from(value()?));
                i += 2;
            }
            "--format" | "-f" => {
                json = match value()?.as_str() {
                    "json" => true,
                    "md" => false,
                    _ => return Err("--format must be json or md".into()),
                };
                i += 2;
            }
            "--level" => {
                level = Some(match value()?.as_str() {
                    "warning" => Level::Warning,
                    "error" => Level::Error,
                    "off" => Level::Off,
                    _ => return Err("--level must be warning, error or off".into()),
                });
                i += 2;
            }
            s => return Err(format!("unknown option {s}")),
        }
    }
    let snapshot = TrackedSnapshot::materialize(&repo)?;
    let explicit_config = config_path.is_some();
    let config_path =
        config_path.unwrap_or_else(|| snapshot.source_root().join(".aethyme/code-shape.toml"));
    let mut config: Config = match std::fs::read_to_string(&config_path) {
        Ok(raw) => {
            toml::from_str(&raw).map_err(|e| format!("invalid {}: {e}", config_path.display()))?
        }
        Err(e) if !explicit_config && e.kind() == std::io::ErrorKind::NotFound => Config::default(),
        Err(e) => return Err(format!("cannot read {}: {e}", config_path.display())),
    };
    if let Some(level) = level {
        config.policy.level = level;
    }
    config.policy.validate()?;
    for (prefix, target) in &config.aliases {
        if !prefix.ends_with('/')
            || prefix.starts_with('.')
            || Path::new(target).components().any(|c| {
                !matches!(
                    c,
                    std::path::Component::Normal(_) | std::path::Component::CurDir
                )
            })
        {
            return Err(format!(
                "invalid alias {prefix:?}: prefixes must end in / and targets must stay within the repository"
            ));
        }
    }
    if config.policy.level == Level::Off {
        return Ok((
            Report {
                schema_version: 1,
                kind: "code_shape",
                level: Level::Off,
                complete: true,
                files_analyzed: 0,
                behavior_files: 0,
                policy: config.policy,
                incomplete: vec![],
                findings: vec![],
            },
            json,
        ));
    }
    let mut sources = BTreeMap::new();
    for path in snapshot.relative_paths() {
        if supported(path) && !excluded(path) {
            let content = std::fs::read_to_string(snapshot.root().join(path))
                .map_err(|e| format!("{}: {e}", path.display()))?;
            sources.insert(path.clone(), content);
        }
    }
    if sources.is_empty() && config.policy.level != Level::Off {
        return Err("no eligible JavaScript, TypeScript or Python files found".into());
    }
    let graph = code_shape_graph::build(&sources, &config.external_imports, &config.aliases)?;
    let complete = graph.incomplete.is_empty();
    let mut findings = Vec::new();
    let mut count = 0;
    for (file, source) in &sources {
        if !behavior(file, &config.exclude) {
            continue;
        }
        count += 1;
        let m = code_shape_scan::measure(file, source)?;
        let metrics = Metrics {
            source_lines: m.source_lines,
            callables: m.callables,
            exports: m.exports,
            internal_callables: m.internal_callables,
            runtime_fan_out: graph.edges.get(file).map_or(0, |e| e.len()),
            runtime_fan_in: graph.fan_in(file),
            max_callable_lines: m.max_callable_lines,
            max_cyclomatic_complexity: m.max_cyclomatic_complexity,
            runtime_cycle: graph.in_cycle(file),
        };
        for violation in code_shape::violations(&config.policy, &metrics)? {
            if !complete
                && matches!(
                    violation.metric,
                    "runtime_fan_out" | "runtime_fan_in" | "runtime_cycle"
                )
            {
                continue;
            }
            findings.push(Finding {
                file: file.display().to_string(),
                violation,
            });
        }
    }
    Ok((
        Report {
            schema_version: 1,
            kind: "code_shape",
            level: config.policy.level,
            complete,
            files_analyzed: sources.len(),
            behavior_files: count,
            policy: config.policy,
            incomplete: graph.incomplete,
            findings,
        },
        json,
    ))
}
