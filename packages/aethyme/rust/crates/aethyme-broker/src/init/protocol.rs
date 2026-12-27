//! Whether the repository's broker protocol is in place.

use super::*;

pub(super) fn protocol_status(main_root: &Path) -> CheckStatus {
    let has_protocol = ["AGENTS.md", "CLAUDE.md"].iter().any(|name| {
        std::fs::read_to_string(main_root.join(name))
            .map(|text| text.contains("Broker Coordination"))
            .unwrap_or(false)
    });
    let local_protocol = main_root.join(".aethyme/local/enabled").is_file()
        && std::fs::read_to_string(main_root.join(".aethyme/local/AGENTS.md"))
            .map(|text| text.contains("Broker Coordination"))
            .unwrap_or(false);
    if has_protocol || local_protocol {
        CheckStatus::Pass
    } else if broker_is_configured(main_root) {
        CheckStatus::Fail
    } else {
        CheckStatus::Skipped
    }
}

fn broker_is_configured(main_root: &Path) -> bool {
    let dir = main_root.join(aethyme_config::CONFIG_DIR);
    ["config", "gates"]
        .iter()
        .any(|stem| !matches!(aethyme_config::resolve_config_path(&dir, stem), Ok(None)))
}

pub(super) fn protocol_detail(main_root: &Path) -> String {
    if protocol_status(main_root) == CheckStatus::Pass {
        if main_root.join(".aethyme/local/enabled").is_file() {
            "local agent protocol active through .aethyme/local/AGENTS.md".into()
        } else {
            "agent protocol present in AGENTS.md/CLAUDE.md".into()
        }
    } else if broker_is_configured(main_root) {
        "configured repository is missing the generated Broker Coordination policy — \
         run `aethyme deploy --repo .`; agents will not follow the loop without it"
            .into()
    } else {
        "repository is not deployed — run `aethyme deploy --repo .` to initialize \
         broker state and install mandatory agent policy"
            .into()
    }
}
