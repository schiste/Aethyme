//! `aethyme plugin` — install the agent-surface plugin, and name the
//! version skew that makes an installed one do nothing.
//!
//! The plugin ships four hook registrations and a shim; the CLI ships
//! every rule those hooks apply. That split is deliberate — see
//! [`crate::agent_hook`] — and it has exactly one failure mode: a plugin
//! sitting next to a CLI that predates `aethyme hook`. The shim is
//! required to stay silent on stdout, because stdout is the envelope
//! slot, so the symptom of that skew is *nothing at all*: no error, no
//! context, no clue that anything is wrong. A user reads it as "the
//! plugin does not work" and has nowhere to look.
//!
//! Two commands answer that. `status` compares the CLI the shim will
//! actually reach — the one on `PATH`, which is not necessarily this
//! process — against the floor below, and says which side is behind.
//! `install` removes the step where a human wires two package managers
//! together by hand and then discovers the skew a day later.
//!
//! `install` plans before it runs, for the reason `broker ship` does:
//! the work is a handful of commands against tools this process does not
//! own, and showing them costs less than explaining afterwards what
//! happened to someone's global configuration.

use crate::install_health::{self, PairState, first_line_of, resolve_on_path};
use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

mod command;
mod discovery;
mod flags;
mod listing;
mod plan;
mod probe;
mod report;
mod step_run;
mod surface;
mod versions;

pub use command::run;
#[cfg(test)]
use discovery::find_plugin;
use discovery::resolved_cli;
use discovery::surface_status;
use flags::flag_value;
use flags::has_flag;
use flags::selected_surfaces;
use listing::LISTING_LIMIT;
use listing::read_listing;
pub use plan::plan_install;
pub use plan::plan_remove;
use probe::probe_hook;
use report::floor_verdict;
use report::print_status;
use report::status_json;
use step_run::STEP_LIMIT;
use step_run::run_step;
pub use versions::compare_versions;
pub use versions::parse_version;

/// Oldest CLI that answers `aethyme hook`.
///
/// Below this the shim's fallback path runs and the agent surface is
/// told nothing, so an installed plugin is inert rather than broken —
/// which is worse, because inert leaves no evidence. Bump this only when
/// the plugin starts requiring a subcommand a released CLI lacks; it is
/// a floor on the *contract*, not a mirror of the current version.
pub const MIN_HOOK_CLI_VERSION: &str = "0.7.17";

/// Where the marketplace lives when the caller does not say.
pub const DEFAULT_MARKETPLACE_SOURCE: &str = "schiste/Aethyme";

/// `<plugin>@<marketplace>`, the spelling both surfaces accept.
pub const PLUGIN_ID: &str = "aethyme@aethyme";

/// The `name` field of `.claude-plugin/marketplace.json`. Marketplace
/// subcommands address a configured marketplace by this, not by URL.
pub const MARKETPLACE_NAME: &str = "aethyme";

/// An agent surface that can install plugins in this format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    Codex,
    Claude,
}

impl Surface {
    pub const ALL: [Surface; 2] = [Surface::Codex, Surface::Claude];
}

/// One command in a plan, and whether the plan survives its failure.
///
/// `tolerate_failure` is not laziness. Adding a marketplace that is
/// already configured is an error on both surfaces and a no-op in
/// intent, and refusing to make `install` idempotent would mean the
/// second run of a setup script fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub surface: Surface,
    pub argv: Vec<String>,
    pub tolerate_failure: bool,
    pub purpose: &'static str,
}

/// What one surface currently has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceStatus {
    pub surface: Surface,
    pub cli_present: bool,
    pub plugin_version: Option<String>,
    pub enabled: Option<bool>,
    /// Why the program's plugins could not be read; the plugin may then be
    /// installed or not.
    pub problem: Option<String>,
}

/// The CLI the shim will actually reach, which is a different question
/// from the version of the process asking.
///
/// `answers_hook` is the authority here and `version` is only the
/// explanation. A version string cannot answer the question we actually
/// care about: 0.7.16 built from a checkout that already contains `hook`
/// has it, and the release tagged 0.7.16 does not. Asking the binary is
/// exact where comparing is a proxy, and the proxy is wrong for precisely
/// the people most likely to run this -- anyone with a development build
/// on `PATH`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedCli {
    pub path: Option<PathBuf>,
    pub version: Option<String>,
    /// `None` when there is no CLI to ask.
    pub answers_hook: Option<bool>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_is_read_out_of_the_cli_banner_it_is_printed_in() {
        assert_eq!(
            parse_version("aethyme 0.7.16 (v0.7.16-6-g080d3c8a)"),
            Some(vec![0, 7, 16])
        );
        assert_eq!(parse_version("0.7.17"), Some(vec![0, 7, 17]));
        assert_eq!(parse_version("aethyme"), None);
    }

    /// A release candidate of the version that introduced a subcommand
    /// has the subcommand, so the floor must not reject it.
    #[test]
    fn a_prerelease_suffix_does_not_drop_below_its_own_version() {
        let floor = parse_version(MIN_HOOK_CLI_VERSION).unwrap();
        let candidate = parse_version("0.7.17-rc1").unwrap();
        assert_eq!(compare_versions(&candidate, &floor), Ordering::Equal);
    }

    #[test]
    fn a_missing_component_compares_as_zero() {
        assert_eq!(compare_versions(&[0, 8], &[0, 8, 0]), Ordering::Equal);
        assert_eq!(compare_versions(&[0, 7, 16], &[0, 7, 17]), Ordering::Less);
        assert_eq!(
            compare_versions(&[0, 10, 0], &[0, 9, 99]),
            Ordering::Greater
        );
    }

    /// Both surfaces publish the listing in their own shape, and the
    /// point of walking the tree is that neither shape is load-bearing.
    #[test]
    fn the_plugin_is_found_in_either_surfaces_listing_shape() {
        let codex = serde_json::json!({
            "installed": [
                {"pluginId": "browser@openai-bundled", "version": "26.0"},
                {"pluginId": "aethyme@aethyme", "version": "0.1.1", "enabled": true}
            ]
        });
        let claude = serde_json::json!([
            {"id": "code-review@claude-plugins-official", "version": "3b60"},
            {"id": "aethyme@aethyme", "version": "0.1.1", "enabled": false}
        ]);
        assert_eq!(
            find_plugin(&codex),
            Some((Some("0.1.1".into()), Some(true)))
        );
        assert_eq!(
            find_plugin(&claude),
            Some((Some("0.1.1".into()), Some(false)))
        );
        assert_eq!(find_plugin(&serde_json::json!([])), None);
    }

    /// Registering an already-registered marketplace is an error on both
    /// surfaces, so a second `install` must not fail on it.
    #[test]
    fn install_tolerates_the_marketplace_already_being_registered() {
        let steps = plan_install(Surface::Codex, "schiste/Aethyme");
        assert!(steps[0].rendered().contains("marketplace add"));
        assert!(steps[0].tolerate_failure);
        assert!(!steps.last().unwrap().tolerate_failure);
    }

    /// Without the refresh, a re-run installs whatever snapshot the
    /// first run cloned -- which is exactly the skew this module exists
    /// to prevent.
    #[test]
    fn install_refreshes_the_snapshot_before_installing() {
        for (surface, refresh) in [
            (Surface::Codex, "marketplace upgrade"),
            (Surface::Claude, "marketplace update"),
        ] {
            let steps = plan_install(surface, "schiste/Aethyme");
            assert!(
                steps[1].rendered().contains(refresh),
                "{}",
                steps[1].rendered()
            );
        }
    }

    #[test]
    fn claude_installs_for_every_project_rather_than_the_current_one() {
        let steps = plan_install(Surface::Claude, "schiste/Aethyme");
        assert!(steps.last().unwrap().rendered().contains("--scope user"));
    }

    fn cli(version: Option<&str>, answers_hook: Option<bool>) -> ResolvedCli {
        ResolvedCli {
            path: Some(PathBuf::from("/usr/local/bin/aethyme")),
            version: version.map(str::to_string),
            answers_hook,
        }
    }

    /// Inert, not broken -- and the warning has to carry a version, because
    /// "upgrade" with nothing to upgrade to is not an instruction.
    #[test]
    fn a_cli_without_hook_is_reported_as_inert_with_a_target_version() {
        let verdict =
            floor_verdict(&cli(Some("aethyme 0.7.15"), Some(false)), true).expect("a warning");
        assert!(verdict.contains("inert"), "{verdict}");
        assert!(verdict.contains("0.7.15"), "{verdict}");
        assert!(verdict.contains(MIN_HOOK_CLI_VERSION), "{verdict}");
        assert_eq!(
            floor_verdict(&cli(Some("aethyme 0.7.17"), Some(true)), true),
            None
        );
    }

    /// The whole reason the probe outranks the version: a development
    /// build carrying the tag of the release *before* the one that
    /// introduced `hook` still has `hook`, and must not be warned about.
    #[test]
    fn a_development_build_below_the_floor_passes_on_its_capability() {
        let dev = cli(Some("aethyme 0.7.16 (v0.7.16-8-gf74bf96b)"), Some(true));
        assert_eq!(dev.meets_floor(), Some(false), "version alone says no");
        assert_eq!(floor_verdict(&dev, true), None, "the probe says yes");
    }

    /// Conversely, a version at or above the floor does not excuse a
    /// binary that will not answer.
    #[test]
    fn a_new_looking_version_that_does_not_answer_still_warns() {
        assert!(floor_verdict(&cli(Some("aethyme 9.9.9"), Some(false)), true).is_some());
    }

    /// No CLI at all is its own diagnosis: the shim exits before the
    /// version question arises.
    #[test]
    fn a_missing_cli_is_named_rather_than_reported_as_old() {
        let verdict = floor_verdict(
            &ResolvedCli {
                path: None,
                version: None,
                answers_hook: None,
            },
            false,
        )
        .expect("a warning");
        assert!(verdict.contains("no `aethyme` on PATH"), "{verdict}");
    }

    /// An unreadable version must not cost the user the verdict: the
    /// probe still decides, and the warning names the binary generically.
    #[test]
    fn an_unreadable_version_does_not_block_the_verdict() {
        assert_eq!(floor_verdict(&cli(None, Some(true)), true), None);
        let verdict = floor_verdict(&cli(None, Some(false)), true).expect("a warning");
        assert!(verdict.contains("the `aethyme` on PATH"), "{verdict}");
    }

    /// A program that never answers is stopped at the limit, and the state
    /// is reported as unknown rather than as "not installed".
    #[cfg(unix)]
    #[test]
    fn a_program_that_never_answers_leaves_the_state_unknown() {
        let started = std::time::Instant::now();
        let problem = read_listing(
            Command::new("/bin/sh").args(["-c", "sleep 20 & wait"]),
            "codex plugin list",
            std::time::Duration::from_secs(1),
        )
        .unwrap_err();
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        assert_eq!(problem, "`codex plugin list` did not answer within 1 s");
        let status = SurfaceStatus {
            surface: Surface::Codex,
            cli_present: true,
            plugin_version: None,
            enabled: None,
            problem: Some(problem),
        };
        let detail = status.detail();
        assert!(detail.contains("could not check"), "{detail}");
        assert!(!detail.contains("not installed"), "{detail}");
    }

    #[cfg(unix)]
    #[test]
    fn a_listing_is_read_and_a_failed_one_is_named() {
        let read = |script: &str| {
            read_listing(
                Command::new("/bin/sh").args(["-c", script]),
                "claude plugin list",
                std::time::Duration::from_secs(30),
            )
        };
        assert_eq!(read("echo '[]'"), Ok(serde_json::json!([])));
        assert!(read("exit 2").unwrap_err().contains("failed"));
        assert!(read("echo hello").unwrap_err().contains("no readable list"));
    }

    /// A step that hangs is stopped and is an error; one that merely fails
    /// is left to the plan's tolerance.
    #[cfg(unix)]
    #[test]
    fn a_step_that_never_finishes_is_stopped() {
        let started = std::time::Instant::now();
        let limit = std::time::Duration::from_secs(1);
        let error = run_step(
            Command::new("/bin/sleep").arg("20"),
            "codex plugin add",
            limit,
        )
        .unwrap_err();
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        assert!(error.contains("did not finish within 1 s"), "{error}");
        let limit = std::time::Duration::from_secs(30);
        let run = |script: &str| run_step(Command::new("/bin/sh").args(["-c", script]), "x", limit);
        assert_eq!(run("exit 0"), Ok(true));
        assert_eq!(run("exit 3"), Ok(false));
    }

    #[test]
    fn an_unknown_surface_is_refused_by_name() {
        let args = vec!["--surface".to_string(), "emacs".to_string()];
        let error = selected_surfaces(&args).unwrap_err();
        assert!(error.contains("emacs"), "{error}");
    }

    #[test]
    fn no_surface_flag_means_every_surface() {
        assert_eq!(selected_surfaces(&[]).unwrap(), Surface::ALL.to_vec());
    }
}
