//! The janitor's policy: `<host state>/janitor.toml`, its defaults, the tier
//! a free-space reading selects and whether a scheduled tick does any work.
//!
//! The file is the janitor's own rather than a table in `storage.toml`:
//! `storage.toml` is read with `deny_unknown_fields`, so every binary that
//! predates a new table would reject the whole file and fall back to default
//! storage budgets. A separate file is invisible to those binaries.
//!
//! An unreadable or invalid file stops the pass instead of falling back to
//! defaults: the defaults may be more aggressive than what the owner wrote.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// The janitor's configuration file in the host state directory.
pub const CONFIG_FILE: &str = "janitor.toml";

const GIB: u64 = 1024 * 1024 * 1024;
const HOUR_MS: u64 = 60 * 60 * 1000;

/// The tiers, mildest first. A tier's work includes every milder tier's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    /// Free space at or above the tier 1 threshold: the daily routine.
    Routine,
    /// Below the tier 1 threshold: shorter ages, tool caches purged.
    Low,
    /// Below the tier 2 threshold: shortest scratch idle time, notification.
    Critical,
}

impl Tier {
    pub fn number(self) -> u8 {
        match self {
            Self::Routine => 0,
            Self::Low => 1,
            Self::Critical => 2,
        }
    }
}

/// Ages and idle times one tier sets; unset values inherit the milder tier's.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TierAges {
    /// Files in `~/Library/Caches/*` unchanged this long go.
    pub cache_days: Option<u64>,
    /// A Claude Code scratchpad with no change for this long, and no process
    /// working inside it, goes whole.
    pub scratch_idle_hours: Option<u64>,
    /// Background-task output files older than this go.
    pub task_output_days: Option<u64>,
    /// An Xcode DerivedData project directory unchanged this long goes whole.
    pub derived_data_days: Option<u64>,
    /// Cargo downloads (`registry/cache` files) and extracted sources
    /// (`registry/src` crate directories, `git/checkouts` revisions) unchanged
    /// this long go; sources only ever as whole directories.
    pub cargo_days: Option<u64>,
    /// An exact-version Rust toolchain or Volta Node image nothing names or
    /// runs goes whole this long after it was installed.
    pub toolchain_days: Option<u64>,
}

/// Roots the janitor reads. Defaults derive from `HOME` and the user id;
/// tests (and unusual hosts) name them explicitly.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RootsConfig {
    /// The home directory whose caches are cleaned (default `HOME`).
    pub home: Option<PathBuf>,
    /// The agent temp root holding Claude Code scratchpads
    /// (default `/private/tmp/claude-<uid>`).
    pub agent_temp: Option<PathBuf>,
    /// The path whose volume's free space selects the tier (default `/`).
    pub volume: Option<PathBuf>,
}

/// `janitor.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigFile {
    pub tier1_below_gb: Option<u64>,
    pub tier2_below_gb: Option<u64>,
    pub routine_interval_hours: Option<u64>,
    pub pass_budget_seconds: Option<u64>,
    pub notify: Option<bool>,
    pub notify_interval_hours: Option<u64>,
    /// Whether package-manager GC commands (brew, npm, pip, go, xcrun) run.
    pub tool_gc: Option<bool>,
    /// Whether recorded repositories without a service of their own are swept.
    pub repositories: Option<bool>,
    #[serde(default)]
    pub tier0: TierAges,
    #[serde(default)]
    pub tier1: TierAges,
    #[serde(default)]
    pub tier2: TierAges,
    #[serde(default)]
    pub roots: RootsConfig,
}

/// Effective ages for one tier, every value resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Ages {
    pub cache_days: u64,
    pub scratch_idle_hours: u64,
    pub task_output_days: u64,
    pub derived_data_days: u64,
    pub cargo_days: u64,
    pub toolchain_days: u64,
}

/// The resolved policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Policy {
    pub tier1_below_bytes: u64,
    pub tier2_below_bytes: u64,
    pub routine_interval_ms: u64,
    pub pass_budget: Duration,
    pub notify: bool,
    pub notify_interval_ms: u64,
    pub tool_gc: bool,
    pub repositories: bool,
    tiers: [Ages; 3],
    pub roots: RootsConfig,
}

impl Default for Policy {
    fn default() -> Self {
        Self::from_file(ConfigFile::default()).expect("defaults are valid")
    }
}

/// The legacy script's tier 0 values, unchanged.
const TIER0: Ages = Ages {
    cache_days: 30,
    scratch_idle_hours: 72,
    task_output_days: 7,
    derived_data_days: 14,
    cargo_days: 60,
    toolchain_days: 14,
};

fn tier1_defaults() -> TierAges {
    TierAges {
        cache_days: Some(3),
        scratch_idle_hours: Some(12),
        derived_data_days: Some(1),
        toolchain_days: Some(3),
        ..TierAges::default()
    }
}

fn tier2_defaults() -> TierAges {
    TierAges {
        scratch_idle_hours: Some(3),
        ..TierAges::default()
    }
}

/// `over` overrides `base` field by field.
fn layer(base: TierAges, over: TierAges) -> TierAges {
    TierAges {
        cache_days: over.cache_days.or(base.cache_days),
        scratch_idle_hours: over.scratch_idle_hours.or(base.scratch_idle_hours),
        task_output_days: over.task_output_days.or(base.task_output_days),
        derived_data_days: over.derived_data_days.or(base.derived_data_days),
        cargo_days: over.cargo_days.or(base.cargo_days),
        toolchain_days: over.toolchain_days.or(base.toolchain_days),
    }
}

/// A tier never keeps longer than a milder tier: each value is the minimum
/// of its own and the milder tier's.
fn tighten(milder: Ages, own: TierAges) -> Ages {
    let pick = |own: Option<u64>, milder: u64| own.map_or(milder, |value| value.min(milder));
    Ages {
        cache_days: pick(own.cache_days, milder.cache_days),
        scratch_idle_hours: pick(own.scratch_idle_hours, milder.scratch_idle_hours),
        task_output_days: pick(own.task_output_days, milder.task_output_days),
        derived_data_days: pick(own.derived_data_days, milder.derived_data_days),
        cargo_days: pick(own.cargo_days, milder.cargo_days),
        toolchain_days: pick(own.toolchain_days, milder.toolchain_days),
    }
}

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

    /// The tier a free-space reading selects. Unknown free space is no
    /// pressure: the routine still runs, nothing escalates.
    pub fn tier(&self, free_bytes: Option<u64>) -> Tier {
        match free_bytes {
            Some(free) if free < self.tier2_below_bytes => Tier::Critical,
            Some(free) if free < self.tier1_below_bytes => Tier::Low,
            _ => Tier::Routine,
        }
    }

    pub fn ages(&self, tier: Tier) -> Ages {
        self.tiers[usize::from(tier.number())]
    }
}

/// What a scheduled tick does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TickDecision {
    /// Nothing: free space is fine and the routine ran recently. The tick
    /// cost one `statvfs` and one small receipt read.
    Idle,
    /// The full tier 0 routine (and any escalation the tier asks for).
    Routine,
    /// Pressure: the tier's own rules, without the daily package-manager GC.
    Escalate,
}

/// The cheap-tick decision: escalate whenever free space is under a
/// threshold, run the routine when it is due, otherwise do nothing. A clock
/// that went backwards makes the routine due.
pub fn decide_tick(
    policy: &Policy,
    tier: Tier,
    last_routine_ms: Option<u64>,
    now_ms: u64,
) -> TickDecision {
    let due = last_routine_ms.is_none_or(|last| {
        now_ms < last || now_ms.saturating_sub(last) >= policy.routine_interval_ms
    });
    match (due, tier) {
        (true, _) => TickDecision::Routine,
        (false, Tier::Routine) => TickDecision::Idle,
        (false, _) => TickDecision::Escalate,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_validated_legacy_policy() {
        let policy = Policy::default();
        assert_eq!(policy.tier1_below_bytes, 25 * GIB);
        assert_eq!(policy.tier2_below_bytes, 10 * GIB);
        assert_eq!(policy.ages(Tier::Routine), TIER0);
        let low = policy.ages(Tier::Low);
        assert_eq!(
            (
                low.cache_days,
                low.scratch_idle_hours,
                low.derived_data_days
            ),
            (3, 12, 1)
        );
        assert_eq!(low.cargo_days, 60);
        let critical = policy.ages(Tier::Critical);
        assert_eq!(critical.scratch_idle_hours, 3);
        assert_eq!(critical.cache_days, 3);
        assert_eq!(policy.routine_interval_ms, 24 * HOUR_MS);
        assert!(policy.tool_gc && policy.notify);
    }

    #[test]
    fn tier_selection_follows_the_thresholds() {
        let policy = Policy::default();
        assert_eq!(policy.tier(Some(40 * GIB)), Tier::Routine);
        assert_eq!(policy.tier(Some(25 * GIB)), Tier::Routine);
        assert_eq!(policy.tier(Some(25 * GIB - 1)), Tier::Low);
        assert_eq!(policy.tier(Some(10 * GIB)), Tier::Low);
        assert_eq!(policy.tier(Some(10 * GIB - 1)), Tier::Critical);
        assert_eq!(policy.tier(Some(0)), Tier::Critical);
        assert_eq!(policy.tier(None), Tier::Routine, "unknown is no pressure");
    }

    #[test]
    fn cheap_tick_runs_the_routine_once_per_interval_and_escalates_under_pressure() {
        let policy = Policy::default();
        let day = 24 * HOUR_MS;
        let now = 100 * day;
        assert_eq!(
            decide_tick(&policy, Tier::Routine, None, now),
            TickDecision::Routine
        );
        assert_eq!(
            decide_tick(&policy, Tier::Routine, Some(now - HOUR_MS), now),
            TickDecision::Idle
        );
        assert_eq!(
            decide_tick(&policy, Tier::Routine, Some(now - day), now),
            TickDecision::Routine
        );
        assert_eq!(
            decide_tick(&policy, Tier::Low, Some(now - HOUR_MS), now),
            TickDecision::Escalate
        );
        assert_eq!(
            decide_tick(&policy, Tier::Critical, Some(now - HOUR_MS), now),
            TickDecision::Escalate
        );
        assert_eq!(
            decide_tick(&policy, Tier::Routine, Some(now + HOUR_MS), now),
            TickDecision::Routine,
            "a clock that went backwards makes the routine due"
        );
    }

    #[test]
    fn config_overrides_inherit_and_never_loosen_a_harsher_tier() {
        let policy = Policy::parse(
            "tier1_below_gb = 50\ntier2_below_gb = 20\nroutine_interval_hours = 12\n\
             [tier0]\ncache_days = 90\nscratch_idle_hours = 48\n\
             [tier1]\ncache_days = 120\n\
             [tier2]\nscratch_idle_hours = 1\n",
        )
        .unwrap();
        assert_eq!(policy.tier1_below_bytes, 50 * GIB);
        assert_eq!(policy.routine_interval_ms, 12 * HOUR_MS);
        assert_eq!(policy.ages(Tier::Routine).cache_days, 90);
        assert_eq!(
            policy.ages(Tier::Low).cache_days,
            90,
            "tier 1 never keeps longer than tier 0"
        );
        assert_eq!(policy.ages(Tier::Low).scratch_idle_hours, 12);
        assert_eq!(policy.ages(Tier::Critical).scratch_idle_hours, 1);
        assert_eq!(policy.ages(Tier::Critical).cache_days, 90);
    }

    #[test]
    fn invalid_configs_are_refused_with_a_reason() {
        for (text, expected) in [
            (
                "tier1_below_gb = 5\ntier2_below_gb = 10\n",
                "must not exceed",
            ),
            ("unknown_key = 1\n", "unknown field"),
            ("[tier1]\ncache_dayz = 3\n", "unknown field"),
            ("[tier2]\nscratch_idle_hours = 0\n", "at least 1"),
            ("pass_budget_seconds = 5\n", "pass_budget_seconds"),
            ("routine_interval_hours = 0\n", "routine_interval_hours"),
            ("[roots]\nhome = \"relative/home\"\n", "absolute"),
            ("tier1_below_gb = \"many\"\n", "invalid type"),
        ] {
            let error = Policy::parse(text).unwrap_err();
            assert!(error.contains(expected), "{text:?}: {error}");
        }
    }

    #[test]
    fn a_missing_file_is_the_defaults_and_an_unreadable_one_is_an_error() {
        let host = tempfile::tempdir().unwrap();
        assert_eq!(Policy::load(host.path()).unwrap(), Policy::default());
        std::fs::write(host.path().join(CONFIG_FILE), "tier1_below_gb = [").unwrap();
        let error = Policy::load(host.path()).unwrap_err();
        assert!(error.contains(CONFIG_FILE), "{error}");
        std::fs::write(host.path().join(CONFIG_FILE), "tool_gc = false\n").unwrap();
        assert!(!Policy::load(host.path()).unwrap().tool_gc);
    }
}
