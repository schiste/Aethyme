//! Which paths deploy generates, and their contents.

use super::*;

/// Every byte-exact content an Aethyme writer (`deploy`, `upgrade` and the
/// local-only lane) produces at `relative` without reading the checkout it
/// writes into, or an empty list when the path is not such a file.
///
/// Cleanup uses this to prove an ignored file is Aethyme's own unmodified
/// output and so holds no user data. Only checkout-independent bytes qualify:
/// [`TARGETS`] other than `CLAUDE.md`, and [`SETTINGS_FILE`] as created fresh.
/// A settings file deploy merged into, one a harness later added permissions
/// to, or any file a person edited differs from every entry and is not proven.
/// Content rendered from the repository (root policy, onboarding skills, the
/// local policy and marker) is deliberately absent: proving it would mean
/// re-running repository analysis inside cleanup.
pub fn generated_artifact_contents(relative: &str) -> Vec<String> {
    if relative == SETTINGS_FILE {
        return vec![generated_settings_text()];
    }
    let mut contents = Vec::new();
    for (path, template) in TARGETS {
        if *path != relative || *path == "CLAUDE.md" {
            continue;
        }
        // The canonical lane renders; the local-only lane writes the raw
        // template (they differ only for the broker reference). Only
        // `CLAUDE.md` reads the repository, and it is excluded above.
        if let Ok(rendered) = render_target(Path::new(""), path, template) {
            contents.push(rendered);
        }
        if !contents.iter().any(|content| content == template) {
            contents.push(template.to_string());
        }
    }
    contents
}

/// Whether `relative` is a file a canonical deploy writes from its own
/// templates or from repository analysis: the root policy documents, every
/// [`TARGETS`] entry, and the generated onboarding artifacts. A path alone
/// proves nothing about a file's content; callers must still prove the
/// bytes are generator output before treating them as replaceable.
/// Overrides (`.aethyme/overrides/`) are owner input and never listed.
pub fn is_generated_artifact_path(relative: &str) -> bool {
    relative == "AGENTS.md"
        || TARGETS.iter().any(|(path, _)| *path == relative)
        || [
            ONBOARDING_JSON_PATH,
            ACT_STARTER_JSON_PATH,
            crate::onboarding::ONBOARDING_CLAUDE_PATH,
            crate::onboarding::ONBOARDING_CODEX_PATH,
            crate::onboarding::ACT_CLAUDE_PATH,
            crate::onboarding::ACT_CODEX_PATH,
        ]
        .contains(&relative)
}

/// Whether `relative_dir` (no trailing slash) is an ancestor directory of a
/// path [`generated_artifact_contents`] knows, so cleanup inspects only
/// directories Aethyme itself may have created.
pub fn may_hold_generated_artifacts(relative_dir: &str) -> bool {
    let relative_dir = relative_dir.trim_end_matches('/');
    !relative_dir.is_empty()
        && std::iter::once(SETTINGS_FILE)
            .chain(
                TARGETS
                    .iter()
                    .map(|(path, _)| *path)
                    .filter(|path| *path != "CLAUDE.md"),
            )
            .any(|path| {
                path.strip_prefix(relative_dir)
                    .is_some_and(|rest| rest.starts_with('/'))
            })
}
