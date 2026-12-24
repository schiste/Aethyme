//! Checking and parsing the flags of the subcommands.

use super::*;

/// Refuse flags a subcommand does not take.
pub(super) fn check_flags(
    rest: &[String],
    allowed: &[&str],
    json: bool,
) -> Result<Vec<String>, u8> {
    let mut positional = Vec::new();
    for arg in rest {
        if arg.starts_with("--") {
            if !allowed.contains(&arg.as_str()) {
                return Err(report_error(
                    json,
                    "usage",
                    &format!("unknown flag {arg}; see `aethyme transcripts --help`"),
                    exit_status::USAGE,
                ));
            }
        } else {
            positional.push(arg.clone());
        }
    }
    Ok(positional)
}

pub(crate) fn parse_settings_flags(
    rest: &[String],
    enable: bool,
) -> Result<SettingsChange, String> {
    let mut change = SettingsChange {
        archive: enable,
        ..SettingsChange::default()
    };
    let mut iter = rest.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--json" => {}
            flag @ ("--after-inactive-days" | "--after-days") if enable => {
                let value = iter
                    .next()
                    .ok_or_else(|| format!("{flag} needs a number of days"))?;
                let days = value
                    .parse::<u32>()
                    .ok()
                    .filter(|days| *days >= 1)
                    .ok_or_else(|| format!("{flag} must be a whole number of at least 1"))?;
                change.archive_after_inactive_days = Some(days);
            }
            "--providers" if enable => {
                let value = iter
                    .next()
                    .ok_or("--providers needs codex, claude or both")?;
                let mut providers = Vec::new();
                for name in value
                    .split(',')
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                {
                    let provider = Provider::parse(name)
                        .ok_or_else(|| format!("unknown provider {name:?} (codex or claude)"))?;
                    if !providers.contains(&provider) {
                        providers.push(provider);
                    }
                }
                change.providers = Some(providers);
            }
            other => return Err(format!("unexpected argument {other}")),
        }
    }
    Ok(change)
}
