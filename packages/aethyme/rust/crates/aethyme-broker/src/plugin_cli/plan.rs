//! The commands that install and remove the plugin.

use super::*;

impl Step {
    pub(super) fn new(
        surface: Surface,
        args: &[&str],
        tolerate_failure: bool,
        purpose: &'static str,
    ) -> Self {
        let mut argv = vec![surface.binary().to_string()];
        argv.extend(args.iter().map(|arg| (*arg).to_string()));
        Self {
            surface,
            argv,
            tolerate_failure,
            purpose,
        }
    }

    pub fn rendered(&self) -> String {
        self.argv.join(" ")
    }
}

/// Register the marketplace, refresh it, then install the plugin.
///
/// The refresh between the two is what makes a re-run pick up a new
/// plugin version: `add` fails when the marketplace is already
/// configured, so without it a second `install` would install whatever
/// snapshot was cloned the first time.
pub fn plan_install(surface: Surface, source: &str) -> Vec<Step> {
    let mut steps = vec![
        Step::new(
            surface,
            &["plugin", "marketplace", "add", source],
            true,
            "register the marketplace (already registered is not an error)",
        ),
        Step::new(
            surface,
            &[
                "plugin",
                "marketplace",
                match surface {
                    Surface::Codex => "upgrade",
                    Surface::Claude => "update",
                },
                MARKETPLACE_NAME,
            ],
            true,
            "refresh the snapshot so a re-run installs the current version",
        ),
    ];
    steps.push(match surface {
        Surface::Codex => Step::new(
            surface,
            &["plugin", "add", PLUGIN_ID],
            false,
            "install the plugin",
        ),
        Surface::Claude => Step::new(
            surface,
            &["plugin", "install", PLUGIN_ID, "--scope", "user"],
            false,
            "install the plugin for every project on this machine",
        ),
    });
    steps
}

/// Uninstall, then drop the marketplace. Both tolerate absence: removing
/// what is not there is the state the caller asked for.
pub fn plan_remove(surface: Surface) -> Vec<Step> {
    vec![
        match surface {
            Surface::Codex => Step::new(
                surface,
                &["plugin", "remove", MARKETPLACE_NAME],
                true,
                "uninstall the plugin",
            ),
            Surface::Claude => Step::new(
                surface,
                &["plugin", "uninstall", PLUGIN_ID],
                true,
                "uninstall the plugin",
            ),
        },
        Step::new(
            surface,
            &["plugin", "marketplace", "remove", MARKETPLACE_NAME],
            true,
            "forget the marketplace",
        ),
    ]
}
