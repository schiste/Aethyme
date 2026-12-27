//! `transcripts settings`, and loading the configuration.

use super::*;

pub(super) fn load_config(environment: &Environment, json: bool) -> Result<TranscriptsConfig, u8> {
    TranscriptsConfig::load(&environment.host_dir)
        .map_err(|error| report_error(json, "settings_invalid", &error, exit_status::REFUSED))
}

pub(super) fn run_settings(
    environment: &Environment,
    rest: &[String],
    json: bool,
    enable: bool,
) -> u8 {
    let change = match parse_settings_flags(rest, enable) {
        Ok(change) => change,
        Err(error) => return report_error(json, "usage", &error, exit_status::USAGE),
    };
    let config = match config::write_settings(&environment.host_dir, &change) {
        Ok(config) => config,
        Err(error) => {
            return report_error(
                json,
                "settings_write_failed",
                &error,
                exit_status::ENVIRONMENT,
            );
        }
    };
    let settings_file = environment.host_dir.join(config::SETTINGS_FILE);
    if json {
        let value: Value = json!({
            "schema": SETTINGS_SCHEMA,
            "settings_file": settings_file,
            "config": config,
        });
        print_json(&value);
    } else {
        println!(
            "transcript archiving {} ({})",
            if config.archive {
                "enabled"
            } else {
                "disabled"
            },
            settings_file.display()
        );
    }
    exit_status::SUCCESS
}
