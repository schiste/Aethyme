//! `quality inspect` arguments.

use super::DEFAULT_FINDING_LIMIT;

#[derive(Debug)]
pub(super) struct Args {
    pub(super) repo: Option<String>,
    pub(super) format: String,
    pub(super) output: Option<String>,
    pub(super) detectors: Option<Vec<String>>,
    pub(super) limit: usize,
    pub(super) full: bool,
    pub(super) include_generated: bool,
}

pub(super) fn parse_args(args: &[String]) -> Result<Option<Args>, String> {
    let mut parsed = Args {
        repo: None,
        format: "md".to_string(),
        output: None,
        detectors: None,
        limit: DEFAULT_FINDING_LIMIT,
        full: false,
        include_generated: false,
    };
    let mut index = 0;
    while index < args.len() {
        let argument = args[index].as_str();
        let value = |name: &str| {
            args.get(index + 1)
                .cloned()
                .ok_or_else(|| format!("option '{name}' requires an argument"))
        };
        match argument {
            "--help" => return Ok(None),
            "--repo" => {
                parsed.repo = Some(value("--repo")?);
                index += 2;
            }
            "--format" | "-f" => {
                parsed.format = value(argument)?;
                index += 2;
            }
            "--output" | "-o" => {
                parsed.output = Some(value(argument)?);
                index += 2;
            }
            "--detectors" => {
                parsed.detectors = Some(split_detectors(&value("--detectors")?));
                index += 2;
            }
            "--limit" => {
                parsed.limit = parse_limit(&value("--limit")?)?;
                index += 2;
            }
            "--full" => {
                parsed.full = true;
                index += 1;
            }
            "--include-generated" => {
                parsed.include_generated = true;
                index += 1;
            }
            other => {
                if let Some(value) = other.strip_prefix("--repo=") {
                    parsed.repo = Some(value.to_string());
                } else if let Some(value) = other.strip_prefix("--format=") {
                    parsed.format = value.to_string();
                } else if let Some(value) = other.strip_prefix("--output=") {
                    parsed.output = Some(value.to_string());
                } else if let Some(value) = other.strip_prefix("--detectors=") {
                    parsed.detectors = Some(split_detectors(value));
                } else if let Some(value) = other.strip_prefix("--limit=") {
                    parsed.limit = parse_limit(value)?;
                } else {
                    return Err(format!("no such option '{other}'"));
                }
                index += 1;
            }
        }
    }
    if !["json", "md"].contains(&parsed.format.as_str()) {
        return Err("--format must be 'json' or 'md'".to_string());
    }
    if parsed.detectors.as_ref().is_some_and(Vec::is_empty) {
        return Err("--detectors requires at least one name".to_string());
    }
    Ok(Some(parsed))
}

pub(super) fn split_detectors(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect()
}

pub(super) fn parse_limit(value: &str) -> Result<usize, String> {
    let limit = value
        .parse::<usize>()
        .map_err(|_| "--limit must be a positive integer".to_string())?;
    if limit == 0 {
        return Err("--limit must be a positive integer".to_string());
    }
    Ok(limit)
}
