//! Reading the policy file.

use super::*;

impl Policy {
    pub fn from_file(file: ConfigFile) -> Result<Self, String> {
        let tier1_gb = file.tier1_below_gb.unwrap_or(25);
        let tier2_gb = file.tier2_below_gb.unwrap_or(10);
        if tier2_gb > tier1_gb {
            return Err(format!(
                "tier2_below_gb ({tier2_gb}) must not exceed tier1_below_gb ({tier1_gb})"
            ));
        }
        let routine_hours = file.routine_interval_hours.unwrap_or(24);
        if !(1..=24 * 30).contains(&routine_hours) {
            return Err("routine_interval_hours must be 1..=720".into());
        }
        let budget = file.pass_budget_seconds.unwrap_or(900);
        if !(10..=3600).contains(&budget) {
            return Err("pass_budget_seconds must be 10..=3600".into());
        }
        let notify_hours = file.notify_interval_hours.unwrap_or(6);
        if !(1..=24 * 7).contains(&notify_hours) {
            return Err("notify_interval_hours must be 1..=168".into());
        }
        let own0 = file.tier0;
        let tier0 = Ages {
            cache_days: own0.cache_days.unwrap_or(TIER0.cache_days),
            scratch_idle_hours: own0.scratch_idle_hours.unwrap_or(TIER0.scratch_idle_hours),
            task_output_days: own0.task_output_days.unwrap_or(TIER0.task_output_days),
            derived_data_days: own0.derived_data_days.unwrap_or(TIER0.derived_data_days),
            cargo_days: own0.cargo_days.unwrap_or(TIER0.cargo_days),
            toolchain_days: own0.toolchain_days.unwrap_or(TIER0.toolchain_days),
        };
        let tier1 = tighten(tier0, layer(tier1_defaults(), file.tier1));
        let tier2 = tighten(tier1, layer(tier2_defaults(), file.tier2));
        for ages in [tier0, tier1, tier2] {
            // A zero age would remove what is being written right now.
            if ages.cache_days == 0
                || ages.scratch_idle_hours == 0
                || ages.task_output_days == 0
                || ages.derived_data_days == 0
                || ages.cargo_days == 0
                || ages.toolchain_days == 0
            {
                return Err("every age and idle time must be at least 1".into());
            }
        }
        for (name, path) in [
            ("roots.home", &file.roots.home),
            ("roots.agent_temp", &file.roots.agent_temp),
            ("roots.volume", &file.roots.volume),
        ] {
            if path.as_ref().is_some_and(|path| !path.is_absolute()) {
                return Err(format!("{name} must be an absolute path"));
            }
        }
        Ok(Self {
            tier1_below_bytes: tier1_gb.saturating_mul(GIB),
            tier2_below_bytes: tier2_gb.saturating_mul(GIB),
            routine_interval_ms: routine_hours * HOUR_MS,
            pass_budget: Duration::from_secs(budget),
            notify: file.notify.unwrap_or(true),
            notify_interval_ms: notify_hours * HOUR_MS,
            tool_gc: file.tool_gc.unwrap_or(true),
            repositories: file.repositories.unwrap_or(true),
            tiers: [tier0, tier1, tier2],
            roots: file.roots,
        })
    }

    /// The policy from `<host state>/janitor.toml`, or the defaults when the
    /// file does not exist. `Err` says why an existing file was refused.
    pub fn load(host_state: &Path) -> Result<Self, String> {
        let path = host_state.join(CONFIG_FILE);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => return Err(format!("read {}: {error}", path.display())),
        };
        Self::parse(&text).map_err(|error| format!("{}: {error}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let file: ConfigFile = toml::from_str(text).map_err(|error| error.to_string())?;
        Self::from_file(file)
    }
}
