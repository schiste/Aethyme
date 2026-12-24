//! Guidance about review file rules and boundaries.

use super::*;

/// What agents are told about `[review.file_rules]`, on by default in every
/// broker repository. The generated policy has a hard token budget, so this
/// is one short line with the repository's own function limit; the full rule
/// (what counts, the ratchet, the line warning, configuration) is in
/// `references/broker.md`. `None` when the function rule is off.
pub(in crate::agents) fn file_rule_guidance(repo: &Path) -> Option<String> {
    let config = repository_config(repo);
    let table = config
        .as_ref()
        .and_then(|config| config.get("review")?.get("file_rules"));
    let functions = table
        .and_then(|table| table.get("max_functions")?.as_integer())
        .filter(|value| *value > 0)
        .unwrap_or(4);
    match table.and_then(|table| table.get("functions_level")?.as_str()) {
        None | Some("error") => Some(format!("≤{functions} functions per code file (ratchet).")),
        Some("warning") => Some(format!("≤{functions} functions per code file (warns).")),
        _ => None,
    }
}

/// What agents are told about `[review.boundaries]`, stated only when the
/// repository wrote the table and did not turn it off. The wording follows the
/// level: error mode refuses a crossing, warning mode reports it.
pub(in crate::agents) fn boundary_guidance(repo: &Path) -> Option<String> {
    let config = repository_config(repo)?;
    let table = config.get("review")?.get("boundaries")?;
    let level = match table.get("level") {
        None => "warning",
        Some(value) => value.as_str()?,
    };
    let groups: Vec<String> = table.get("groups")?.as_table()?.keys().cloned().collect();
    if groups.is_empty() {
        return None;
    }
    let combinations: Vec<String> = table
        .get("allow")
        .and_then(toml::Value::as_array)
        .map(|sets| {
            sets.iter()
                .filter_map(|set| {
                    let names: Vec<&str> = set
                        .as_array()?
                        .iter()
                        .filter_map(toml::Value::as_str)
                        .collect();
                    Some(format!("[{}]", names.join(", ")))
                })
                .collect()
        })
        .unwrap_or_default();
    let together = if combinations.is_empty() {
        "no group combinations are allowed together".to_string()
    } else {
        format!("allowed together: {}", combinations.join(", "))
    };
    let groups = groups.join(", ");
    match level {
        "error" => Some(format!(
            "Keep each pull request to one `[review.boundaries]` group ({groups}; {together}). \
             `aethyme broker push --pr` refuses a pull request that crosses groups or whose \
             groups cannot be measured. Split the work into one session and pull request per \
             group, stacking the dependent one with `--stack-on`. A `Boundary-Exempt: <reason>` \
             commit trailer exempts a change; it is recorded and shown on the pull request."
        )),
        "warning" => Some(format!(
            "Keep each pull request to one `[review.boundaries]` group ({groups}; {together}). \
             `aethyme broker push --pr` warns after it succeeds when a pull request crosses \
             groups."
        )),
        _ => None,
    }
}
