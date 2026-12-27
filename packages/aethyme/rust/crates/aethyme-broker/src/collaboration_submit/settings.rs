//! Reading the collaboration setting of a repository.

use super::*;

/// The setting and where the config came from (`None` without a config).
pub(crate) fn setting(main_root: &Path) -> (Setting, Option<&'static str>) {
    match crate::merge::repository_config_checked(main_root) {
        Ok(Some((text, source))) => (setting_from_text(Some(&text)), Some(source)),
        Ok(None) => (Setting::Off, None),
        // An ambiguous or invalid configuration cannot say capture is off.
        Err(error) => (
            Setting::Unsupported {
                code: "config_unresolved",
                detail: error.to_string(),
            },
            None,
        ),
    }
}

/// Whether the raw text visibly opts in, read without parsing it: a
/// `[collaboration...]` header or a `collaboration` key.
pub(crate) fn mentions_collaboration(text: &str) -> bool {
    text.lines().map(str::trim_start).any(|line| {
        line.strip_prefix('[')
            .map(|rest| rest.trim_start().starts_with("collaboration"))
            .unwrap_or(false)
            || line.strip_prefix("collaboration").is_some_and(|rest| {
                let rest = rest.trim_start();
                rest.starts_with('=') || rest.starts_with('.')
            })
    })
}

/// Whether `setting` is an explicit `capture = "required"`, the only setting
/// that raises `broker.db`'s compatibility floor.
pub(crate) fn requires_capture(setting: &Setting) -> bool {
    matches!(
        setting,
        Setting::On {
            policy: CapturePolicy::Required,
            ..
        }
    )
}
